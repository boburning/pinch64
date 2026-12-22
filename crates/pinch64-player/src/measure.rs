// SPDX-License-Identifier: GPL-3.0-or-later

//! Research only, with the `measure` feature: play a controller script and
//! write one line for each paced step. Not part of a released player.

use std::fs::File;
use std::io::{BufWriter, Write as _};
use std::path::PathBuf;
use std::time::Instant;

use pinch64_host::script::Script;
use pinch64_host::{CartridgeSession, PaceDecision};

use crate::audio::{AudioHealth, QueueHealth};

pub(crate) struct Measure {
    log: Option<BufWriter<File>>,
    route: Option<Script>,
    begin: Instant,
    step: u64,
}

/// What one paced step did.
pub(crate) struct Step {
    pub start: Instant,
    pub end: Instant,
    pub ticks: u64,
    pub decision: PaceDecision,
    pub picture: bool,
    /// The previous picture had not been taken for display yet.
    pub replaced: bool,
    pub audio: AudioHealth,
    pub queue: QueueHealth,
    pub engine: Engine,
}

/// The research runtime's counters so far, all 0 on the ordinary machine.
#[derive(Default)]
pub(crate) struct Engine {
    pub rsp_words: u64,
    pub rsp_prepared: u64,
    pub rsp_from_cache: u64,
}

impl Engine {
    pub(crate) fn of(session: &mut CartridgeSession) -> Self {
        #[cfg(feature = "hybrid")]
        if let Some(stats) = session.flat_stats()
            && let Some(engine) = session.flat_engine()
            && let Some(hybrid) = engine.as_any().downcast_ref::<pinch64_hybrid::Hybrid>()
        {
            let counters = hybrid.counters();
            return Self {
                rsp_words: stats.rsp_words,
                rsp_prepared: counters.rsp_native,
                rsp_from_cache: counters.rsp_from_cache,
            };
        }
        let _ = session;
        Self::default()
    }
}

impl Measure {
    /// `PINCH64_STEP_LOG=FILE` and `PINCH64_ROUTE=SCRIPT`.
    pub(crate) fn from_environment() -> Self {
        let path = |name| std::env::var_os(name).map(PathBuf::from);
        Self {
            log: path("PINCH64_STEP_LOG").map(|path| {
                let mut log = BufWriter::new(File::create(path).expect("a writable step log"));
                let _ = writeln!(
                    log,
                    "step start_us work_us cpu_us guest_ticks late_us rebased picture replaced \
                     short_pulls missing_frames trimmed_frames dry_restarts dropped_frames queued \
                     rsp_words rsp_prepared rsp_from_cache"
                );
                log
            }),
            route: path("PINCH64_ROUTE").map(|path| {
                let text = std::fs::read_to_string(path).expect("a readable route");
                Script::parse(&text).expect("a valid route")
            }),
            begin: Instant::now(),
            step: 0,
        }
    }

    pub(crate) fn ports(&mut self) -> Option<[Option<pinch64_core::ControllerState>; 4]> {
        let ports = self.route.as_ref().map(|route| route.ports_at(self.step));
        self.step += 1;
        ports
    }

    pub(crate) fn record(&mut self, step: &Step) {
        let Some(log) = &mut self.log else { return };
        let (audio, pulls) = (&step.audio, &step.queue.pulls);
        let _ = writeln!(
            log,
            "{} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {}",
            self.step - 1,
            step.start.duration_since(self.begin).as_micros(),
            step.end.duration_since(step.start).as_micros(),
            thread_cpu_us(),
            step.ticks,
            step.decision.late.as_micros(),
            u8::from(step.decision.rebased),
            u8::from(step.picture),
            u8::from(step.replaced),
            pulls.short_pulls,
            pulls.missing_frames,
            pulls.trimmed_frames,
            audio.dry_restarts,
            audio.dropped_frames,
            step.queue.queued_frames,
            step.engine.rsp_words,
            step.engine.rsp_prepared,
            step.engine.rsp_from_cache,
        );
        if self.step.is_multiple_of(600) {
            let _ = log.flush();
        }
    }
}

/// CPU time of this thread so far, from the scheduler. 0 where unavailable.
fn thread_cpu_us() -> u64 {
    std::fs::read_to_string("/proc/thread-self/schedstat")
        .ok()
        .and_then(|text| text.split(' ').next()?.parse::<u64>().ok())
        .map_or(0, |ns| ns / 1000)
}
