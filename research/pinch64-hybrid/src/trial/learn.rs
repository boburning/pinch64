// SPDX-License-Identifier: GPL-3.0-or-later

//! Learn native code during a run. The guest never waits for the compiler:
//! other threads compile what the sample showed, and their code goes in
//! between two fields. When that happens depends on the host. What the guest
//! does must not, so a report still has to equal the interpreted one.

mod store;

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
use store::Store;

/// Sample one request to the guest in this many. Counting an interpreted instruction costs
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

enum Output {
    File(File),
    Store(Option<Store>),
}

pub(super) struct Lessons {
    output: Output,
    loaded: usize,
    /// Every lesson in the order of choice.
    plans: Vec<String>,
    learner: Learner,
    sampler: Option<FallbackSampler>,
    requests: u64,
    compiling: Vec<Compiling>,
    /// Compilers at the same time. One processor stays with the guest.
    compilers: usize,
    code: Option<Arc<Prepared>>,
    /// Host and guest time at takeover.
    began: Option<(Instant, u64)>,
    late: Duration,
    /// Host time of choosing and installing, for which the guest does wait.
    waited: Duration,
    /// Why no more is compiled. The guest goes on with what it has.
    stopped: Option<String>,
    log: Vec<Value>,
}

impl Lessons {
    pub(super) fn start(plan: &Path) -> Result<Self, Error> {
        Ok(Self::new(Output::File(private_file(plan)?)))
    }

    pub(super) fn resume(root: &Path, digest: [u8; 32], cpu: &mut CartridgeCpu) -> Self {
        let mut lessons = Self::new(Output::Store(Store::open(root, digest).ok()));
        if let Output::Store(Some(store)) = &lessons.output
            && let Ok(Some((plan, learner))) = store.load()
            && let Ok(code) = Prepared::compile(&plan)
        {
            lessons.loaded = plan.lines().count();
            lessons.learner = learner;
            cpu.set_cpu_functions(Some(lessons.code.insert(Arc::new(code)).clone()));
        }
        lessons
    }

    fn new(output: Output) -> Self {
        Self {
            output,
            loaded: 0,
            plans: Vec::new(),
            learner: Learner::default(),
            sampler: Some(CartridgeCpu::new_sampler()),
            requests: 0,
            compiling: Vec::new(),
            compilers: thread::available_parallelism()
                .map_or(1, |n| n.get() - 1)
                .max(1),
            code: None,
            began: None,
            late: Duration::ZERO,
            waited: Duration::ZERO,
            stopped: None,
            log: Vec::new(),
        }
    }

    pub(super) fn before_request(&mut self, cpu: &mut CartridgeCpu) {
        self.requests += 1;
        if self.requests.is_multiple_of(SAMPLE) {
            cpu.exchange_sampler(self.sampler.take());
        } else if self.sampler.is_none() {
            self.sampler = cpu.exchange_sampler(None);
        }
    }

    pub(super) fn after_field(&mut self, cpu: &mut CartridgeCpu, field: u64) {
        let start = Instant::now();
        if let Some(sampler) = cpu.exchange_sampler(None) {
            self.sampler = Some(sampler);
        }
        if let Some(sampler) = &mut self.sampler {
            self.learner.sample(field, sampler.take());
        }
        self.install(cpu, field);
        if field.is_multiple_of(LOOK) && self.stopped.is_none() {
            self.look(cpu, field);
        }
        self.waited += start.elapsed();
        self.keep_time(cpu.observe_cpu().time.ticks());
    }

    fn install(&mut self, cpu: &mut CartridgeCpu, field: u64) {
        let finished = |c: &mut Compiling| c.thread.as_ref().is_some_and(JoinHandle::is_finished);
        let ready: Vec<_> = self.compiling.extract_if(.., finished).collect();
        let mut new = None;
        for mut done in ready {
            let thread = done.thread.take().expect("just checked");
            let Ok((code, took)) = thread.join() else {
                self.stop("a compiler thread panicked");
                continue;
            };
            let code = match code {
                Ok(code) => code,
                Err(error) => {
                    self.stop(&error.to_string());
                    continue;
                }
            };
            let earlier = new.as_ref().or(self.code.as_deref());
            new = Some(match earlier {
                Some(earlier) => code.before(earlier),
                None => code,
            });
            self.log.push(json!({
                "chosen_at": done.chosen_at,
                "installed_at": field,
                "functions": done.lesson.functions,
                "words": done.lesson.words,
                "compile_ns": took.as_nanos(),
                "host_ns": self.began.map(|(host, _)| host.elapsed().as_nanos()),
            }));
        }
        if let Some(code) = new {
            cpu.replace_cpu_functions(self.code.insert(Arc::new(code)).clone());
        }
    }

    fn stop(&mut self, reason: &str) {
        self.stopped.get_or_insert_with(|| reason.into());
        self.sampler = None;
        self.learner = Learner::default();
    }

    fn look(&mut self, cpu: &CartridgeCpu, field: u64) {
        let idle = self.compilers - self.compiling.len();
        // The guest can map its memory modules apart for a while.
        let Some(rdram) = cpu.observe_rdram().filter(|_| idle != 0) else {
            return;
        };
        for lesson in self.learner.choose(rdram, idle, LESSON_WORDS) {
            let plan = lesson.plan.clone();
            self.plans.push(plan.clone());
            let thread = thread::Builder::new().spawn(move || {
                let start = Instant::now();
                (Prepared::compile(&plan), start.elapsed())
            });
            match thread {
                Ok(thread) => self.compiling.push(Compiling {
                    lesson,
                    chosen_at: field,
                    thread: Some(thread),
                }),
                Err(error) => return self.stop(&error.to_string()),
            }
        }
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
        // The first match runs, so what was chosen last comes first. In the
        // run the order was that in which the compilers finished.
        let mut result = json!({
            "lessons": self.log,
            "stopped": self.stopped,
            "waited_ns": self.waited.as_nanos(),
            "most_behind_ns": self.late.as_nanos(),
        });
        match self.output {
            Output::File(mut file) => {
                for plan in self.plans.iter().rev() {
                    file.write_all(plan.as_bytes())?;
                }
                file.sync_all()?;
            }
            Output::Store(store) => {
                let saved = store.and_then(|s| s.publish(&self.plans).ok());
                result["store"] = json!({"loaded": self.loaded, "saved": saved});
            }
        }
        Ok(result)
    }
}

#[cfg(test)]
pub(crate) fn resume_test_plan(digest: [u8; 32], plan: String, cpu: &mut CartridgeCpu) {
    use std::os::unix::fs::DirBuilderExt;
    let root = std::env::current_exe()
        .unwrap()
        .with_extension(format!("learn-{}", std::process::id()));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&root)
        .unwrap();
    let store = Store::open(&root, digest).unwrap();
    assert_eq!(store.publish(&[plan]).unwrap(), 1);
    let lessons = Lessons::resume(&root, digest, cpu);
    std::fs::remove_dir_all(root).unwrap();
    assert_eq!(lessons.loaded, 1);
}
