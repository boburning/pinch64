// SPDX-License-Identifier: GPL-3.0-or-later

//! The thread that compiles CPU functions.

use super::super::burst::LAYOUT;
use pinch64_native::CompileError;
use pinch64_native::cpu::{Batch, Function, Layout, compile};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Instant;

/// About how many guest words are compiled before any of them can be used.
/// More would save some memory, and make code that is busier wait longer.
const BATCH_WORDS: usize = 400;

pub(super) struct Job {
    pub hash: u64,
    /// How often it was asked for.
    pub asks: u64,
    pub function: Function,
}

#[derive(Default)]
struct Queue {
    jobs: Vec<Job>,
    made: Vec<Batch>,
    /// The thread has jobs that are neither in `jobs` nor in `made`.
    compiling: bool,
    stop: bool,
    nanoseconds: u64,
    failure: Option<String>,
}

#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    /// Either side changed the queue.
    changed: Condvar,
    ready: AtomicBool,
}

impl Shared {
    /// No panic leaves the queue half changed.
    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait<'a>(&self, queue: MutexGuard<'a, Queue>) -> MutexGuard<'a, Queue> {
        self.changed
            .wait(queue)
            .unwrap_or_else(PoisonError::into_inner)
    }
}

pub(super) struct Worker {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    pub fn new(in_place: bool) -> Self {
        let shared = Arc::new(Shared::default());
        if in_place {
            return Self {
                shared,
                thread: None,
            };
        }
        let theirs = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("cpu-compiler".into())
            .spawn(move || work(&theirs, false));
        let thread = match thread {
            Ok(thread) => Some(thread),
            Err(error) => {
                shared.queue().failure = Some(error.to_string());
                None
            }
        };
        Self { shared, thread }
    }

    #[cfg(test)]
    pub fn threaded(&self) -> bool {
        self.thread.is_some()
    }

    #[inline(always)]
    pub fn ready(&self) -> bool {
        self.shared.ready.load(Ordering::Relaxed)
    }

    /// What was compiled since the last call. `wait`: until all is.
    pub fn take(&self, wait: bool) -> Vec<Batch> {
        // Drain a whole burst in one fixed order. Waiting for a worker alone
        // would still let scheduling decide which jobs form each batch.
        let mut queue = self.shared.queue();
        if self.thread.is_none() && !queue.jobs.is_empty() {
            drop(queue);
            work(&self.shared, true);
            queue = self.shared.queue();
        }
        while wait && queue.failure.is_none() && (queue.compiling || !queue.jobs.is_empty()) {
            queue = self.shared.wait(queue);
        }
        self.shared.ready.store(false, Ordering::Relaxed);
        std::mem::take(&mut queue.made)
    }

    pub fn ask(&self, job: Job) {
        let mut queue = self.shared.queue();
        if queue.failure.is_none() {
            queue.jobs.push(job);
            self.shared.changed.notify_all();
        }
    }

    /// Whether a job still waits, which then counts as busier.
    pub fn ask_again(&self, hash: u64) -> bool {
        let mut queue = self.shared.queue();
        let job = queue.jobs.iter_mut().find(|job| job.hash == hash);
        job.is_some_and(|job| {
            job.asks += 1;
            true
        })
    }

    /// Whether it can do no more.
    pub fn failed(&self) -> bool {
        self.shared.queue().failure.is_some()
    }

    /// The thread's busy time in nanoseconds, and why it can do no more.
    pub fn report(&self) -> (u64, Option<String>) {
        let queue = self.shared.queue();
        (queue.nanoseconds, queue.failure.clone())
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.shared.queue().stop = true;
        self.shared.changed.notify_all();
        if let Some(thread) = self.thread.take() {
            // It catches its own panics.
            let _ = thread.join();
        }
    }
}

fn work(shared: &Shared, in_place: bool) {
    let mut queue = shared.queue();
    loop {
        if in_place && queue.jobs.is_empty() {
            return;
        }
        while queue.jobs.is_empty() && !queue.stop {
            queue = shared.wait(queue);
        }
        if queue.stop {
            return;
        }
        let functions = next(&mut queue.jobs);
        queue.compiling = true;
        drop(queue);
        let began = (!in_place).then(Instant::now);
        // The guest goes on without compiled code whatever happens here.
        let result = std::panic::catch_unwind(|| batches(functions, &LAYOUT))
            .unwrap_or_else(|_| Err("the CPU compiler panicked".to_owned()));
        let elapsed = began.map(|start| start.elapsed());
        queue = shared.queue();
        queue.compiling = false;
        // Only report worker time. Formatting elapsed time would itself
        // introduce variable work into the training profile.
        if let Some(elapsed) = elapsed {
            let time = u64::try_from(elapsed.as_nanos()).unwrap_or(u64::MAX);
            queue.nanoseconds = queue.nanoseconds.saturating_add(time);
        }
        match result {
            Ok(made) => {
                queue.made.extend(made);
                shared.ready.store(true, Ordering::Relaxed);
            }
            Err(failure) => {
                queue.jobs.clear();
                queue.failure = Some(failure);
            }
        }
        shared.changed.notify_all();
        if queue.failure.is_some() {
            return;
        }
    }
}

/// Take the jobs asked for most for their length.
fn next(jobs: &mut Vec<Job>) -> Vec<Function> {
    let mut functions = Vec::new();
    let mut words = 0;
    while words < BATCH_WORDS {
        let busiest = (0..jobs.len()).max_by(|&a, &b| {
            let (a, b) = (&jobs[a], &jobs[b]);
            let worth = |job: &Job, other: &Job| job.asks * other.function.words.len() as u64;
            worth(a, b).cmp(&worth(b, a))
        });
        let Some(busiest) = busiest else { break };
        let job = jobs.swap_remove(busiest);
        words += job.function.words.len();
        functions.push(job.function);
    }
    functions
}

/// Compile together, or one by one if a function among them can't be. Fails
/// only if the host refuses executable memory.
fn batches(functions: Vec<Function>, layout: &'static Layout) -> Result<Vec<Batch>, String> {
    match compile(functions.clone(), layout) {
        Ok(batch) => return Ok(vec![batch]),
        Err(CompileError::Publication(reason)) => return Err(reason),
        Err(CompileError::Code(_)) => {}
    }
    let mut made = Vec::new();
    for function in functions {
        match compile(vec![function], layout) {
            Ok(batch) => made.push(batch),
            Err(CompileError::Publication(reason)) => return Err(reason),
            Err(CompileError::Code(_)) => {}
        }
    }
    Ok(made)
}
