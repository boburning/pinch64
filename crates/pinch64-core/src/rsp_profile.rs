// SPDX-License-Identifier: GPL-3.0-or-later

//! Scratch profiling of actual clocked RSP work. The counters and sampling
//! schedule belong to the calling host thread and never enter guest snapshots.

use std::cell::RefCell;
use std::time::Instant;

#[derive(Clone, Copy)]
pub(crate) enum ClockSource {
    Ordinary,
    DrawWindow,
    Retry,
}

impl ClockSource {
    const NAMES: [&str; 3] = ["ordinary", "draw_window", "retry"];
}

#[derive(Clone, Copy)]
enum Phase {
    BusSetup,
    WaitReady,
    WaitStall,
    Decode,
    Scalar,
    Cop0,
    VectorMemory,
    VectorMultiplyAccumulator,
    VectorAlu,
    VectorDivider,
    PipelineIssue,
    Commit,
    Rejected,
    DmaCountdown,
    DmaReadBeat,
    DmaWriteBeat,
}

impl Phase {
    const NAMES: [&str; 16] = [
        "bus_setup",
        "wait_ready",
        "wait_stall",
        "decode",
        "scalar",
        "cop0",
        "vector_memory",
        "vector_multiply_accumulator",
        "vector_alu",
        "vector_divider",
        "pipeline_issue",
        "commit",
        "rejected",
        "dma_countdown",
        "dma_read_beat",
        "dma_write_beat",
    ];

    fn instruction(word: u32) -> Self {
        match word >> 26 {
            0x10 => Self::Cop0,
            0x32 | 0x3a => Self::VectorMemory, // Includes the no-effect LWV encoding.
            0x12 if word & (1 << 25) != 0 => match word & 63 {
                0x00..=0x0f => Self::VectorMultiplyAccumulator,
                0x30..=0x32 | 0x34..=0x36 => Self::VectorDivider,
                _ => Self::VectorAlu,
            },
            _ => Self::Scalar,
        }
    }
}

#[derive(Default)]
struct SampleCount {
    attempts: u64,
    samples: u64,
}

#[derive(Default)]
struct Time {
    samples: u64,
    nanos: u128,
}

struct Stream {
    mean: u32,
    rng: u64,
    left: u32,
}

impl Stream {
    fn new(mean: u32, seed: u64) -> Self {
        let mut stream = Self {
            mean,
            rng: seed.max(1),
            left: 0,
        };
        stream.refill();
        stream
    }

    fn refill(&mut self) {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        // Symmetric jitter with the stated mean. Avoid aliasing a periodic
        // guest loop or the ratio of the CPU and RSP clocks.
        self.left = self.mean - self.mean / 2 + (self.rng >> 32) as u32 % (self.mean | 1);
    }

    fn sample(&mut self, count: &mut SampleCount) -> bool {
        count.attempts += 1;
        self.left -= 1;
        if self.left != 0 {
            return false;
        }
        self.refill();
        count.samples += 1;
        true
    }
}

struct Profile {
    clocks: Stream,
    dma: Stream,
    clock_counts: [SampleCount; ClockSource::NAMES.len()],
    dma_count: SampleCount,
    times: [Time; Phase::NAMES.len()],
    multiply_by_element: [[Time; 16]; 16],
    seed: u64,
}

thread_local! {
    static PROFILE: RefCell<Option<Profile>> = const { RefCell::new(None) };
}

/// Enable sparse timing from a headless field boundary on this host thread.
pub fn start(mean_stride: u32, seed: u64) {
    assert!((8..=65_536).contains(&mean_stride));
    PROFILE.with_borrow_mut(|profile| {
        *profile = Some(Profile {
            clocks: Stream::new(mean_stride, seed),
            dma: Stream::new(mean_stride, seed ^ 0x9e37_79b9_7f4a_7c15),
            clock_counts: Default::default(),
            dma_count: SampleCount::default(),
            times: Default::default(),
            multiply_by_element: Default::default(),
            seed,
        });
    });
}

/// Emit only aggregate diagnostics to stderr, without changing the guest report.
pub fn report() {
    let Some(profile) = PROFILE.with_borrow_mut(Option::take) else {
        return;
    };
    let timer_samples = 512;
    let timer_nanos: u128 = (0..timer_samples)
        .map(|_| Instant::now().elapsed().as_nanos())
        .sum();
    eprintln!("rsp_probe,{},{}", profile.clocks.mean, profile.seed);
    eprintln!("rsp_timer_empty,{timer_samples},{timer_nanos}");
    for (name, count) in ClockSource::NAMES.iter().zip(profile.clock_counts) {
        eprintln!("rsp_clock,{name},{},{}", count.attempts, count.samples);
    }
    eprintln!(
        "rsp_dma,{},{}",
        profile.dma_count.attempts, profile.dma_count.samples
    );
    for (name, time) in Phase::NAMES.iter().zip(profile.times) {
        eprintln!("rsp_phase,{name},{},{}", time.samples, time.nanos);
    }
    for (function, by_element) in profile.multiply_by_element.iter().enumerate() {
        for (element, time) in by_element.iter().enumerate() {
            if time.samples != 0 {
                eprintln!(
                    "rsp_multiply,{function:02x},{element:02x},{},{}",
                    time.samples, time.nanos
                );
            }
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Mark {
    BusReady = 1,
    WaitDone,
    BeforeDispatch,
    DispatchDone,
    BeforeIssue,
    IssueDone,
}

pub(crate) struct ClockSample {
    stamps: [Instant; 7],
    word: u32,
}

pub(crate) enum ClockEnd {
    Stalled,
    Rejected,
    Retired,
}

pub(crate) fn clock_start(source: ClockSource) -> Option<ClockSample> {
    let sampled = PROFILE.with_borrow_mut(|profile| {
        profile
            .as_mut()
            .is_some_and(|p| p.clocks.sample(&mut p.clock_counts[source as usize]))
    });
    sampled.then(|| ClockSample {
        stamps: [Instant::now(); 7],
        word: 0,
    })
}

impl ClockSample {
    pub(crate) fn mark(&mut self, mark: Mark) {
        self.stamps[mark as usize] = Instant::now();
    }

    pub(crate) fn dispatched(&mut self, word: u32) {
        self.mark(Mark::DispatchDone);
        self.word = word;
    }

    pub(crate) fn finish(self, outcome: ClockEnd) {
        let end = Instant::now();
        let [start, bus, wait, dispatch, commit, issue, after_issue] = self.stamps;
        PROFILE.with_borrow_mut(|profile| {
            let profile = profile
                .as_mut()
                .expect("a clock sample has an active profile");
            profile.add(Phase::BusSetup, start, bus);
            if matches!(outcome, ClockEnd::Stalled) {
                profile.add(Phase::WaitStall, bus, wait);
                profile.add(Phase::Commit, wait, end);
            } else {
                profile.add(Phase::WaitReady, bus, wait);
                if matches!(outcome, ClockEnd::Rejected) {
                    profile.add(Phase::Rejected, wait, end);
                } else {
                    profile.add(Phase::Decode, wait, dispatch);
                    let instruction = Phase::instruction(self.word);
                    profile.add(instruction, dispatch, commit);
                    profile.add(Phase::PipelineIssue, issue, after_issue);
                    let time = &mut profile.times[Phase::Commit as usize];
                    time.samples += 1;
                    time.nanos += (issue - commit).as_nanos() + (end - after_issue).as_nanos();
                    if matches!(instruction, Phase::VectorMultiplyAccumulator) {
                        let function = (self.word & 15) as usize;
                        let element = ((self.word >> 21) & 15) as usize;
                        let time = &mut profile.multiply_by_element[function][element];
                        time.samples += 1;
                        time.nanos += (commit - dispatch).as_nanos();
                    }
                }
            }
        });
    }
}

impl Profile {
    fn add(&mut self, phase: Phase, start: Instant, end: Instant) {
        let time = &mut self.times[phase as usize];
        time.samples += 1;
        time.nanos += (end - start).as_nanos();
    }
}

pub(crate) struct DmaSample {
    start: Instant,
    phase: Phase,
}

pub(crate) fn dma_start(beat: bool, to_dram: bool) -> Option<DmaSample> {
    let sampled = PROFILE.with_borrow_mut(|profile| {
        profile
            .as_mut()
            .is_some_and(|p| p.dma.sample(&mut p.dma_count))
    });
    sampled.then(|| DmaSample {
        start: Instant::now(),
        phase: match (beat, to_dram) {
            (false, _) => Phase::DmaCountdown,
            (true, false) => Phase::DmaReadBeat,
            (true, true) => Phase::DmaWriteBeat,
        },
    })
}

impl Drop for DmaSample {
    fn drop(&mut self) {
        let end = Instant::now();
        PROFILE.with_borrow_mut(|profile| {
            profile
                .as_mut()
                .expect("a DMA sample has an active profile")
                .add(self.phase, self.start, end);
        });
    }
}
