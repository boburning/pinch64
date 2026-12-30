// SPDX-License-Identifier: GPL-3.0-or-later

//! Learn native code during a run. The guest never waits for the compiler:
//! other threads compile what the sample showed, and their code goes in
//! between two fields. When that happens depends on the host. What the guest
//! does must not, so a report still has to equal the interpreted one.

use super::{Error, compile::Prepared, private_file};
use pinch64_hybrid::learn::{Learner, Lesson};
use pinch64_hybrid_machine::{CartridgeCpu, FallbackSampler, GUEST_TICKS_PER_SECOND};
use serde_json::{Value, json};
use std::fs::File;
use std::io::{self, Write};
use std::path::Path;
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Sample one slice in this many. Counting an interpreted instruction costs
/// several times what running it does.
const SAMPLE: u64 = 8;
/// Fields between two looks at the sample.
const LOOK: u64 = 15;
/// Words for one compiler at a time. Clang takes about 4 ms a word, and
/// starting it takes about 0.1 s.
const LESSON_WORDS: usize = 500;

struct Compiling {
    lesson: Lesson,
    chosen_at: u64,
    thread: Option<JoinHandle<(io::Result<Prepared>, Duration)>>,
}

// The compiler's processes and private directory must not outlive the run,
// also when the guest stops with an error.
impl Drop for Compiling {
    fn drop(&mut self) {
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub(super) struct Lessons {
    plan: File,
    learner: Learner,
    sampler: Option<FallbackSampler>,
    slices: u64,
    compiling: Vec<Compiling>,
    /// Compilers at the same time. One processor stays with the guest.
    compilers: usize,
    code: Option<Arc<Prepared>>,
    /// Host and guest time at takeover.
    began: Option<(Instant, u64)>,
    late: Duration,
    /// Host time of choosing, which the guest does wait for.
    looking: Duration,
    log: Vec<Value>,
}

impl Lessons {
    pub(super) fn start(plan: &Path) -> Result<Self, Error> {
        Ok(Self {
            plan: private_file(plan)?,
            learner: Learner::default(),
            sampler: Some(CartridgeCpu::new_sampler()),
            slices: 0,
            compiling: Vec::new(),
            compilers: thread::available_parallelism()
                .map_or(1, |n| n.get() - 1)
                .max(1),
            code: None,
            began: None,
            late: Duration::ZERO,
            looking: Duration::ZERO,
            log: Vec::new(),
        })
    }

    pub(super) fn before_slice(&mut self, cpu: &mut CartridgeCpu) {
        self.slices += 1;
        if self.slices.is_multiple_of(SAMPLE) {
            cpu.exchange_sampler(self.sampler.take());
        } else if self.sampler.is_none() {
            self.sampler = cpu.exchange_sampler(None);
        }
    }

    pub(super) fn after_field(&mut self, cpu: &mut CartridgeCpu, field: u64) -> Result<(), Error> {
        if let Some(sampler) = cpu.exchange_sampler(None) {
            self.sampler = Some(sampler);
        }
        if let Some(sampler) = &mut self.sampler {
            self.learner.sample(field, sampler.take());
        }
        for mut done in self.compiling.extract_if(.., |c| {
            c.thread.as_ref().is_some_and(JoinHandle::is_finished)
        }) {
            let thread = done.thread.take().expect("just checked");
            let (code, took) = thread.join().expect("the compiler thread panicked");
            let mut code = code?;
            if let Some(earlier) = &self.code {
                code = code.before(earlier);
            }
            let code = self.code.insert(Arc::new(code));
            cpu.replace_cpu_functions(code.clone());
            self.log.push(json!({
                "chosen_at": done.chosen_at,
                "installed_at": field,
                "functions": done.lesson.functions,
                "words": done.lesson.words,
                "compile_ns": took.as_nanos(),
                "host_ns": self.began.map(|(host, _)| host.elapsed().as_nanos()),
            }));
        }
        if field.is_multiple_of(LOOK) && self.compiling.len() < self.compilers {
            let start = Instant::now();
            self.look(cpu, field)?;
            self.looking += start.elapsed();
        }
        self.keep_time(cpu.observe_cpu().time.ticks());
        Ok(())
    }

    fn look(&mut self, cpu: &CartridgeCpu, field: u64) -> Result<(), Error> {
        let idle = self.compilers - self.compiling.len();
        let rdram = cpu.observe_rdram().ok_or("cannot read all of RDRAM")?;
        for lesson in self.learner.choose(rdram, idle, LESSON_WORDS) {
            self.plan.write_all(lesson.plan.as_bytes())?;
            let plan = lesson.plan.clone();
            self.compiling.push(Compiling {
                lesson,
                chosen_at: field,
                thread: Some(thread::spawn(move || {
                    let start = Instant::now();
                    (Prepared::compile(&plan), start.elapsed())
                })),
            });
        }
        Ok(())
    }

    /// Wait for the console, or note by how much the run is behind it.
    fn keep_time(&mut self, ticks: u64) {
        let (host, guest) = *self.began.get_or_insert_with(|| (Instant::now(), ticks));
        let due = Duration::from_secs_f64((ticks - guest) as f64 / GUEST_TICKS_PER_SECOND as f64);
        let now = host.elapsed();
        match due.checked_sub(now) {
            Some(early) => thread::sleep(early),
            None => self.late = self.late.max(now - due),
        }
    }

    pub(super) fn finish(self) -> Result<Value, Error> {
        self.plan.sync_all()?;
        Ok(json!({
            "lessons": self.log,
            "choosing_ns": self.looking.as_nanos(),
            "most_behind_ns": self.late.as_nanos(),
        }))
    }
}
