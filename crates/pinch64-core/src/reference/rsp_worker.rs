// SPDX-License-Identifier: GPL-3.0-or-later

//! A host thread that clocks RSP leads while the CPU runs.
//!
//! A lead touches only the RSP's own state, so a copy of the RSP can clock
//! it on another thread. The worker publishes how far it has clocked; the
//! CPU waits only when it reaches a tick the worker has not clocked yet, or
//! when it must observe the RSP, where it first lowers the lead's end to its
//! own time. The worker's result then replaces the machine's RSP exactly as
//! a lead clocked on the CPU's thread would, so guest results do not depend
//! on thread timing.

use std::{
    any::Any,
    panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use crate::{GuestTime, rsp::Rsp};

/// CPU ticks the worker clocks before it publishes progress for the first
/// time, doubling up to `CHUNK_TICKS`, so the CPU soon has ticks to pass.
const FIRST_CHUNK_TICKS: u64 = 16;
/// CPU ticks the worker clocks before it publishes progress again.
const CHUNK_TICKS: u64 = 128;
/// How long an idle worker spins for the next lead before it parks. A
/// longest lead takes the CPU about this long on a fast host; waking a
/// parked worker costs more than the overlap, so the worker stays awake
/// (and busy) while the RSP runs.
const SPIN_TIME: Duration = Duration::from_micros(200);

/// Spins before a waiting CPU thread starts checking the clock.
const WAIT_SPINS: u32 = 1 << 8;
/// A running worker that publishes no progress for this long is likely
/// descheduled on an oversubscribed host; the CPU then takes the lead back.
const STALL_TIME: Duration = Duration::from_micros(250);
/// The same for a worker that has not started the lead, which includes
/// waking a parked thread.
const START_TIME: Duration = Duration::from_millis(2);

const IDLE: u8 = 0;
const POSTED: u8 = 1;
const DONE: u8 = 2;
const QUIT: u8 = 3;
/// The worker took the posted lead.
const RUNNING: u8 = 4;

#[derive(Default)]
struct Job {
    rsp: Option<Box<Rsp>>,
    /// The tick before the lead's first tick.
    origin: u64,
    /// CPU ticks after `origin` that `rsp` has clocked.
    ticks: u64,
    /// Whether the tick after `ticks` faulted, leaving `rsp` unusable.
    fault: bool,
    panic: Option<Box<dyn Any + Send>>,
}

#[derive(Default)]
struct Shared {
    state: AtomicU8,
    /// CPU ticks the posted job has clocked so far.
    progress: AtomicU64,
    /// The posted job clocks no further than this many CPU ticks.
    stop: AtomicU64,
    parked: AtomicBool,
    job: Mutex<Job>,
    /// Tests: sleep before each chunk, as a descheduled worker would.
    #[cfg(test)]
    slow: AtomicBool,
}

/// The finished lead, back on the CPU's thread.
pub(super) struct Finished {
    pub(super) rsp: Box<Rsp>,
    pub(super) ticks: u64,
    pub(super) fault: bool,
}

pub(super) struct RspWorker {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
    posted: bool,
    /// An abandoned lead is still running or unclaimed.
    orphan: bool,
}

/// The CPU thread's wait for the worker's progress.
#[derive(Default)]
pub(super) struct Wait {
    spins: u32,
    progress: u64,
    since: Option<Instant>,
}

impl RspWorker {
    pub(super) fn spawn(#[cfg(test)] slow: bool) -> Option<Self> {
        let shared = Arc::<Shared>::default();
        #[cfg(test)]
        shared.slow.store(slow, Ordering::Relaxed);
        let worker = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("pinch64-rsp".into())
            .spawn(move || run(&worker))
            .ok()?;
        Some(Self {
            shared,
            thread: Some(thread),
            posted: false,
            orphan: false,
        })
    }

    #[inline]
    pub(super) fn posted(&self) -> bool {
        self.posted
    }

    /// Continue the lead of `rsp`, which has clocked `ticks` CPU ticks after
    /// `origin`, up to `window` ticks in all.
    pub(super) fn post(&mut self, rsp: Box<Rsp>, origin: u64, ticks: u64, window: u64) {
        debug_assert!(!self.posted && !self.orphan && ticks <= window);
        let shared = &self.shared;
        *shared.job.lock().expect("worker job") = Job {
            rsp: Some(rsp),
            origin,
            ticks,
            fault: false,
            panic: None,
        };
        shared.progress.store(ticks, Ordering::Relaxed);
        shared.stop.store(window, Ordering::Relaxed);
        shared.state.store(POSTED, Ordering::SeqCst);
        if shared.parked.load(Ordering::SeqCst) {
            self.handle().thread().unpark();
        }
        self.posted = true;
    }

    fn handle(&self) -> &JoinHandle<()> {
        self.thread.as_ref().expect("a running worker")
    }

    /// CPU ticks the posted lead has clocked so far.
    #[inline]
    pub(super) fn progress(&self) -> u64 {
        self.shared.progress.load(Ordering::Acquire)
    }

    pub(super) fn done(&self) -> bool {
        self.shared.state.load(Ordering::Acquire) == DONE
    }

    /// End the posted lead after no more than `ticks` CPU ticks, if it has
    /// not passed them already.
    pub(super) fn stop_at(&self, ticks: u64) {
        self.shared.stop.fetch_min(ticks, Ordering::AcqRel);
    }

    /// One step of the CPU thread's wait for the worker. Returns true when
    /// the worker has published no progress for [`STALL_TIME`].
    pub(super) fn stalled(&self, wait: &mut Wait) -> bool {
        let progress = self.progress();
        if progress != wait.progress {
            *wait = Wait {
                progress,
                ..Wait::default()
            };
        }
        wait.spins += 1;
        if wait.spins >= WAIT_SPINS {
            assert!(!self.handle().is_finished(), "the RSP worker stopped");
            let limit = if self.shared.state.load(Ordering::Acquire) == POSTED {
                START_TIME
            } else {
                STALL_TIME
            };
            if wait.since.get_or_insert_with(Instant::now).elapsed() >= limit {
                return true;
            }
        }
        std::hint::spin_loop();
        false
    }

    /// Give up the posted lead: the worker stops after its current chunk
    /// and its result is discarded by [`Self::reclaim`].
    pub(super) fn abandon(&mut self) {
        debug_assert!(self.posted);
        self.stop_at(0);
        self.posted = false;
        self.orphan = true;
    }

    /// Whether the worker can take a lead, discarding an abandoned one that
    /// has finished.
    pub(super) fn reclaim(&mut self) -> bool {
        if !self.orphan {
            return true;
        }
        if !self.done() {
            return false;
        }
        self.orphan = false;
        let mut job = std::mem::take(&mut *self.shared.job.lock().expect("worker job"));
        self.shared.state.store(IDLE, Ordering::Release);
        if let Some(payload) = job.panic.take() {
            resume_unwind(payload);
        }
        true
    }

    /// Wait for the posted lead to end and take it back.
    pub(super) fn finish(&mut self) -> Finished {
        debug_assert!(self.posted && self.done(), "callers wait for the worker");
        self.posted = false;
        let mut job = std::mem::take(&mut *self.shared.job.lock().expect("worker job"));
        self.shared.state.store(IDLE, Ordering::Release);
        if let Some(payload) = job.panic.take() {
            resume_unwind(payload);
        }
        Finished {
            rsp: job.rsp.expect("a finished lead returns its RSP"),
            ticks: job.ticks,
            fault: job.fault,
        }
    }
}

impl Drop for RspWorker {
    /// Stop a posted or abandoned lead after its current chunk, then end and
    /// join the thread. A panic in a lead not taken back is discarded.
    fn drop(&mut self) {
        let Some(thread) = self.thread.take() else {
            return;
        };
        if self.posted || self.orphan {
            self.stop_at(0);
            while !self.done() && !thread.is_finished() {
                std::thread::yield_now();
            }
        }
        self.shared.state.store(QUIT, Ordering::SeqCst);
        thread.thread().unpark();
        let _ = thread.join();
    }
}

fn run(shared: &Shared) {
    loop {
        let mut idle_since = None;
        loop {
            match shared.state.load(Ordering::Acquire) {
                POSTED => {
                    shared.state.store(RUNNING, Ordering::Release);
                    break;
                }
                QUIT => return,
                _ => {}
            }
            let since = *idle_since.get_or_insert_with(Instant::now);
            if since.elapsed() < SPIN_TIME {
                std::hint::spin_loop();
                continue;
            }
            shared.parked.store(true, Ordering::SeqCst);
            if !matches!(shared.state.load(Ordering::SeqCst), POSTED | QUIT) {
                std::thread::park();
            }
            shared.parked.store(false, Ordering::SeqCst);
            idle_since = None;
        }
        let mut guard = shared.job.lock().expect("worker job");
        let job = &mut *guard;
        let rsp = job.rsp.as_mut().expect("a posted lead carries its RSP");
        let origin = job.origin;
        let mut ticks = job.ticks;
        let mut fault = false;
        let mut chunk = FIRST_CHUNK_TICKS;
        let result = catch_unwind(AssertUnwindSafe(|| {
            loop {
                let stop = shared.stop.load(Ordering::Acquire);
                if ticks >= stop {
                    break;
                }
                #[cfg(test)]
                if shared.slow.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                let limit = (stop - ticks).min(chunk);
                chunk = (2 * chunk).min(CHUNK_TICKS);
                let (clocked, exit) =
                    rsp.run_local_clocks(GuestTime::from_ticks(origin + ticks), limit);
                if exit.is_some() {
                    // The faulting tick is left to the CPU's ordinary path.
                    ticks += clocked - 1;
                    fault = true;
                    break;
                }
                ticks += clocked;
                shared.progress.store(ticks, Ordering::Release);
                if clocked < limit {
                    break;
                }
            }
        }));
        job.ticks = ticks;
        job.fault = fault;
        job.panic = result.err();
        drop(guard);
        shared.progress.store(ticks, Ordering::Release);
        shared.state.store(DONE, Ordering::Release);
    }
}
