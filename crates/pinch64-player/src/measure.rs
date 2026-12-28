// SPDX-License-Identifier: GPL-3.0-or-later

//! Research only, with the `measure` feature: play a controller script and
//! write one line for each paced step. Not part of a released player.

use std::fs::File;
use std::io::{BufWriter, Write as _};
use std::path::PathBuf;
use std::time::Instant;

use pinch64_host::script::Script;
use pinch64_host::{CartridgeSession, PaceDecision, PendingScanout};

use crate::audio::{AudioHealth, QueueHealth};

pub(crate) struct Measure {
    log: Option<BufWriter<File>>,
    route: Option<Script>,
    begin: Instant,
    step: u64,
    shots: Option<PathBuf>,
    picture_sum: u32,
    /// Steps between two digests of the machine, `PINCH64_STEP_STATE`.
    digests: Option<u64>,
    #[cfg(feature = "hybrid")]
    mover: Option<pinch64_flat::auto::Mover>,
    /// Whether the ordinary machine was to run the last step.
    ordinary: bool,
    last_frame: [i16; 2],
}

/// Where the script and the moves between machines were when a state was
/// taken, so that both go on from there after a load.
#[derive(Clone)]
pub(crate) struct Point {
    step: u64,
    last_frame: [i16; 2],
    #[cfg(feature = "hybrid")]
    mover: Option<pinch64_flat::auto::Mover>,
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
    pub sound: Sound,
    pub state: Option<[u8; 32]>,
}

/// The sound that the game played in a step.
#[derive(Default)]
pub(crate) struct Sound {
    frames: usize,
    sum: u32,
    /// The largest change from one sample to the next, where a click shows.
    jump: u16,
}

/// The research runtime's counters so far, all 0 on the ordinary machine.
#[derive(Default)]
pub(crate) struct Engine {
    pub rsp_words: u64,
    pub rsp_prepared: u64,
    pub rsp_from_cache: u64,
    /// Regions compiled in this run, and the worker's CPU time for all.
    pub rsp_modules: u64,
    pub rsp_compile_ns: u64,
    /// `pinch64_flat::rsp_held_ns`.
    pub rsp_held_ns: [u64; 3],
}

impl Engine {
    pub(crate) fn of(session: &mut CartridgeSession) -> Self {
        #[cfg(feature = "hybrid")]
        if let Some(stats) = session.flat_stats()
            && let Some(engine) = session.flat_engine()
            && let Some(hybrid) = engine.as_any().downcast_ref::<pinch64_flat::Hybrid>()
        {
            let counters = hybrid.counters();
            return Self {
                rsp_words: stats.rsp_words,
                rsp_prepared: counters.rsp_native,
                rsp_from_cache: counters.rsp_from_cache,
                rsp_modules: counters.rsp_modules,
                rsp_compile_ns: counters.rsp_compile_ns,
                rsp_held_ns: pinch64_flat::rsp_held_ns(),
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
                     rsp_words rsp_prepared rsp_from_cache pulls batches unavailable_batches \
                     picture_sum rsp_modules rsp_compile_us rsp_install_us rsp_install_cpu_us \
                     rsp_look_us ordinary sound_frames sound_sum sound_jump state"
                );
                log
            }),
            route: path("PINCH64_ROUTE").map(|path| {
                let text = std::fs::read_to_string(path).expect("a readable route");
                Script::parse(&text).expect("a valid route")
            }),
            begin: Instant::now(),
            step: 0,
            shots: path("PINCH64_STEP_SHOTS"),
            picture_sum: 0,
            digests: std::env::var("PINCH64_STEP_STATE")
                .ok()
                .map(|steps| steps.parse().expect("a number of steps")),
            #[cfg(feature = "hybrid")]
            mover: pinch64_flat::auto::Mover::from_environment(),
            ordinary: false,
            last_frame: [0; 2],
        }
    }

    /// Choose the machine that runs the next step, if they may change places.
    pub(crate) fn choose_machine(&mut self, session: &mut CartridgeSession) {
        #[cfg(feature = "hybrid")]
        if let Some(mover) = &mut self.mover {
            self.ordinary = mover.next_field();
            session.hold_flat(self.ordinary);
        }
        #[cfg(not(feature = "hybrid"))]
        let _ = session;
    }

    /// Whether the ordinary machine runs this step, as `barred` always has it.
    #[cfg(feature = "hybrid")]
    pub(crate) fn ordinary(&mut self, session: &mut CartridgeSession, barred: bool) -> bool {
        if barred {
            self.ordinary = true;
            session.hold_flat(true);
        }
        self.ordinary
    }

    pub(crate) fn point(&self) -> Point {
        Point {
            step: self.step,
            last_frame: self.last_frame,
            #[cfg(feature = "hybrid")]
            mover: self.mover.as_ref().map(pinch64_flat::auto::Mover::point),
        }
    }

    /// The game goes on from `point`, or from one that nothing is known
    /// about. The moves then begin as they do for a new game.
    pub(crate) fn go_back(&mut self, point: Option<&Point>) {
        if let Some(point) = point {
            (self.step, self.last_frame) = (point.step, point.last_frame);
        }
        #[cfg(feature = "hybrid")]
        if let Some(mover) = &mut self.mover {
            match point.and_then(|point| point.mover.as_ref()) {
                Some(point) => mover.go_back(point),
                None => self.mover = pinch64_flat::auto::Mover::from_environment(),
            }
        }
    }

    pub(crate) fn sound(&mut self, batches: &[pinch64_core::AudioBatch]) -> Sound {
        let mut sound = Sound::default();
        for frame in batches.iter().flat_map(|batch| &batch.samples) {
            for (sample, last) in frame.iter().zip(&mut self.last_frame) {
                sound.sum = sound.sum.rotate_left(5).wrapping_mul(3) ^ u32::from(*sample as u16);
                sound.jump = sound.jump.max(sample.abs_diff(*last));
                *last = *sample;
            }
            sound.frames += 1;
        }
        sound
    }

    pub(crate) fn state(&self, session: &CartridgeSession) -> Option<[u8; 32]> {
        self.digests
            .filter(|steps| self.step.is_multiple_of(*steps))
            .map(|_| session.machine().state_digest())
    }

    pub(crate) fn ports(&mut self) -> Option<[Option<pinch64_core::ControllerState>; 4]> {
        let ports = self.route.as_ref().map(|route| route.ports_at(self.step));
        self.step += 1;
        ports
    }

    /// With `PINCH64_STEP_STATE`, a cheap sum of every picture, to tell
    /// whether it changes. With `PINCH64_STEP_SHOTS=DIRECTORY`, one picture
    /// in every 1,800 steps. Both wait for the GPU, which play does not, so
    /// a log that is there to measure speed goes without the sum.
    pub(crate) fn picture(&mut self, frame: PendingScanout) -> Option<PendingScanout> {
        let shot = self
            .shots
            .as_ref()
            .filter(|_| self.step.is_multiple_of(1800));
        if self.log.is_none() || (shot.is_none() && self.digests.is_none()) {
            return Some(frame);
        }
        let frame = frame.finish().ok()?;
        self.picture_sum = frame.rgba.iter().step_by(61).fold(0, |sum: u32, pixel| {
            sum.rotate_left(5) ^ u32::from_le_bytes(*pixel)
        });
        if let Some(folder) = shot {
            let mut bytes = format!("P6 {} {} 255\n", frame.width, frame.height).into_bytes();
            bytes.extend(frame.rgba.iter().flat_map(|pixel| &pixel[..3]));
            let _ = std::fs::write(folder.join(format!("{:06}.ppm", self.step)), bytes);
        }
        Some(frame.into())
    }

    pub(crate) fn record(&mut self, step: &Step) {
        let Some(log) = &mut self.log else { return };
        let (audio, pulls) = (&step.audio, &step.queue.pulls);
        let _ = writeln!(
            log,
            "{} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {}",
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
            pulls.requests,
            audio.batches,
            audio.unavailable_batches,
            std::mem::take(&mut self.picture_sum),
            step.engine.rsp_modules,
            step.engine.rsp_compile_ns / 1000,
            step.engine.rsp_held_ns[0] / 1000,
            step.engine.rsp_held_ns[1] / 1000,
            step.engine.rsp_held_ns[2] / 1000,
            u8::from(self.ordinary),
            step.sound.frames,
            step.sound.sum,
            step.sound.jump,
            step.state.map_or("-".into(), |state| {
                state
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<String>()
            }),
        );
        if self.step.is_multiple_of(600) {
            let _ = log.flush();
        }
    }
}

/// CPU time of this thread so far, from the scheduler. 0 where unavailable.
#[cfg(not(all(windows, feature = "hybrid")))]
pub(crate) fn thread_cpu_us() -> u64 {
    std::fs::read_to_string("/proc/thread-self/schedstat")
        .ok()
        .and_then(|text| text.split(' ').next()?.parse::<u64>().ok())
        .map_or(0, |ns| ns / 1000)
}

/// CPU time of this thread so far, in whole timer ticks of about 16 ms: add up
/// many steps.
#[cfg(all(windows, feature = "hybrid"))]
pub(crate) fn thread_cpu_us() -> u64 {
    pinch64_flat::thread_cpu_ns() as u64 / 1000
}
