// SPDX-License-Identifier: GPL-3.0-or-later

//! Device-free replay of the research bus stream. Keep just the current
//! start, page hashes and at most one instruction's inputs. Follow draft
//! B's position-ordered protocol (35781b48, reference/flat/replay.rs).

use super::{BusEvent, BusIdentity, stream::Entry};
use crate::{
    Access, ExecutionExit, GuestTime, Machine, Position, ReplayCheckpoint, ReplayMismatch,
    VirtualAddress, checkpoint::INPUT_LINES,
};
use pinch64_hybrid::compile::Prepared;
use std::io::{self, Read};
use std::sync::Arc;

/// Work actually executed, summed across resets and rewinds. Stops that
/// deliver no synchronous exception and retire nothing add no work.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize)]
pub struct ReplayCounts {
    /// Words retired by prepared CPU functions during replay.
    pub compiled: u64,
    /// Other burst words, including single instructions at a boundary.
    pub interpreted: u64,
    /// Reference steps that retired, regardless of plan coverage.
    pub stepped: u64,
    pub faults: u64,
    pub checkpoints: u64,
}

/// First failure. The CPU location is the start of the failing operation,
/// or the reached boundary for a state comparison. The first start is 1.
/// Keep this diagnostic private alongside the recording.
#[derive(Debug)]
pub struct ReplayDivergence {
    pub segment: u64,
    pub at: Position,
    pub pc: Option<VirtualAddress>,
    pub matched_checkpoints: u64,
    pub failure: ReplayFailure,
}

#[derive(Debug)]
pub enum ReplayFailure {
    Recording(io::Error),
    Invalid(&'static str),
    Input {
        recorded: Option<Box<BusEvent>>,
        requested: String,
    },
    Stopped(ExecutionExit),
    Passed {
        target: Position,
        observed: Position,
    },
    State(Box<ReplayMismatch>),
}

impl From<io::Error> for ReplayFailure {
    fn from(error: io::Error) -> Self {
        Self::Recording(error)
    }
}

// Only present in a replay machine. An instruction can use an external
// fetch followed by one operand. Neither may be left unused or used twice.
#[derive(Default)]
pub(crate) struct Inputs {
    pub(crate) mi_repeat: bool,
    pub(crate) mi_upper: bool,
    pub(crate) fetch: Option<BusEvent>,
    pub(crate) operand: Option<BusEvent>,
    error: Option<ReplayFailure>,
}

impl Inputs {
    pub(crate) fn latching(&self) -> bool {
        matches!(self.operand, Some(BusEvent::WatchLatched { .. }))
    }

    pub(crate) fn has_operand(&self) -> bool {
        self.operand.is_some()
    }

    // Core hooks return ExecutionExit. Save the exact mismatch until
    // control returns to the replay loop, before reading another frame.
    fn refuse(&mut self, failure: ReplayFailure) -> ExecutionExit {
        self.error = Some(failure);
        ExecutionExit::RejectedAssumption
    }

    pub(crate) fn compare(&mut self, event: BusEvent) -> Result<(), ReplayFailure> {
        let recorded = self.operand.take();
        if recorded.as_ref() != Some(&event) {
            return Err(ReplayFailure::Input {
                recorded: recorded.map(Box::new),
                requested: format!("{event:?}"),
            });
        }
        Ok(())
    }

    pub(crate) fn check(&mut self, event: BusEvent) -> Result<(), ExecutionExit> {
        self.compare(event).map_err(|error| self.refuse(error))
    }

    pub(crate) fn read(
        &mut self,
        pc: u64,
        physical: u32,
        access: Access,
        bytes: &mut [u8],
        external: bool,
    ) -> Result<bool, ExecutionExit> {
        let recorded = if access == Access::Fetch {
            self.fetch.take()
        } else {
            self.operand.take()
        };
        match &recorded {
            None if !external => return Ok(false),
            Some(BusEvent::Fetch {
                pc: p,
                physical: a,
                word,
            }) if access == Access::Fetch && (*p, *a, bytes.len()) == (pc, physical, 4) => {
                bytes.copy_from_slice(&word.to_be_bytes());
            }
            Some(BusEvent::Load {
                pc: p,
                physical: a,
                bytes: data,
            }) if access == Access::Load && (*p, *a, data.len()) == (pc, physical, bytes.len()) => {
                bytes.copy_from_slice(data);
            }
            _ => {
                return Err(self.refuse(ReplayFailure::Input {
                    recorded: recorded.map(Box::new),
                    requested: format!("{access:?} {} bytes at {physical:#010x}", bytes.len()),
                }));
            }
        }
        Ok(true)
    }

    pub(crate) fn finish(&mut self) -> Result<(), ReplayFailure> {
        if let Some(error) = self.error.take() {
            return Err(error);
        }
        if let Some(recorded) = self.fetch.take().or_else(|| self.operand.take()) {
            return Err(ReplayFailure::Input {
                recorded: Some(Box::new(recorded)),
                requested: "no matching CPU access".into(),
            });
        }
        Ok(())
    }
}

struct Segment {
    cpu: Machine,
    expected: ReplayCheckpoint,
    fetch: Option<BusEvent>,
}

#[derive(Default)]
struct Player {
    code: Option<Arc<Prepared>>,
    active: Option<Box<Segment>>,
    segment: u64,
    at: Position,
    pc: Option<VirtualAddress>,
    counts: ReplayCounts,
}

impl BusIdentity {
    /// Run the private C interpreter and reference steps without an image,
    /// device scheduler or renderer. Use trusted local, same-build logs
    /// only. Success requires every checkpoint, the exact receipt and EOF.
    pub fn replay(&self, input: impl Read) -> Result<ReplayCounts, ReplayDivergence> {
        self.play(input, None)
    }

    /// As [`Self::replay`], with a fresh in-process build. Every recorded
    /// start gets its own translations and word guards over the new RAM.
    /// The build need not match the recording. Misses use live words.
    pub fn replay_with_functions(
        &self,
        input: impl Read,
        code: Arc<Prepared>,
    ) -> Result<ReplayCounts, ReplayDivergence> {
        self.play(input, Some(code))
    }

    fn play(
        &self,
        input: impl Read,
        code: Option<Arc<Prepared>>,
    ) -> Result<ReplayCounts, ReplayDivergence> {
        let mut player = Player {
            code,
            ..Player::default()
        };
        self.inspect(input, |segment, at, entry| {
            player.consume(segment, at, entry)
        })
        .map_err(|failure| ReplayDivergence {
            segment: player.segment,
            at: player.at,
            pc: player.pc,
            matched_checkpoints: player.counts.checkpoints,
            failure,
        })?;
        Ok(player.counts)
    }
}

impl Player {
    fn consume(&mut self, segment: u64, at: Position, entry: Entry) -> Result<(), ReplayFailure> {
        if let Entry::Start { state, ram, .. } = entry {
            self.segment = segment;
            self.at = at;
            self.pc = Some(state.cpu.pc);
            let cpu = Machine::replay_start(at, *state, ram, self.code.clone())?;
            self.active = Some(Box::new(Segment {
                expected: ReplayCheckpoint::capture(&cpu, at),
                cpu,
                fetch: None,
            }));
            return Ok(());
        }
        let Segment {
            cpu,
            expected,
            fetch,
        } = self.active.as_deref_mut().expect("verified start");
        // Look ahead one frame. A fetch at a boundary can itself be the
        // entire interaction, e.g. an arithmetic word fetched from SP.
        let operand = matches!(
            entry,
            Entry::Event(
                BusEvent::Load { .. }
                    | BusEvent::Store { .. }
                    | BusEvent::Cop0 { .. }
                    | BusEvent::WatchLatched { .. }
                    | BusEvent::TlbShutdown { .. }
            )
        );
        if fetch.is_some() && (!operand || self.at != at) {
            cpu.replay_step(fetch.take(), None, &mut self.counts)?;
        }
        loop {
            let observed = cpu.fast.as_ref().unwrap().position;
            if observed.retired > at.retired || observed.faults > at.faults {
                return Err(ReplayFailure::Passed {
                    target: at,
                    observed,
                });
            }
            self.at = observed;
            self.pc = Some(cpu.cpu.pc);
            if self.at == at {
                break;
            }
            cpu.replay_toward(at.retired - self.at.retired, &mut self.counts)?;
        }
        match entry {
            Entry::Start { .. } => unreachable!(),
            Entry::Event(event @ BusEvent::Fetch { .. }) => *fetch = Some(event),
            Entry::Event(BusEvent::Write { offset, bytes }) => {
                // The reader already checked the entire installed range.
                let start = offset as usize;
                cpu.ram[start..start + bytes.len()].copy_from_slice(&bytes);
            }
            Entry::Event(BusEvent::Interrupt { lines }) => {
                cpu.replay_lines(lines)?;
                cpu.replay_sample(true)?;
            }
            Entry::Event(BusEvent::Watch) => cpu.replay_sample(false)?,
            Entry::Event(BusEvent::MiMode { repeat, upper }) => {
                let inputs = cpu.replay.as_mut().unwrap();
                inputs.mi_repeat = repeat;
                inputs.mi_upper = upper;
            }
            Entry::Event(event) => {
                if let BusEvent::Cop0 { time, lines, .. } = event {
                    cpu.replay_lines(lines)?;
                    cpu.cpu.time = GuestTime::from_ticks(time);
                }
                cpu.replay_step(fetch.take(), Some(event), &mut self.counts)?;
            }
            Entry::Checkpoint { state, pages, .. } => {
                expected.advance(at, &state, pages);
                expected
                    .compare(&ReplayCheckpoint::capture(cpu, self.at))
                    .map_err(|diff| ReplayFailure::State(Box::new(diff)))?;
                self.counts.checkpoints += 1;
            }
            Entry::End { .. } => {}
        }
        Ok(())
    }
}

impl Machine {
    fn replay_lines(&mut self, lines: u32) -> Result<(), ReplayFailure> {
        if lines & !INPUT_LINES != 0 {
            return Err(ReplayFailure::Invalid("not an external interrupt line"));
        }
        let cause = &mut self.cop0.as_mut().unwrap().cause;
        *cause = (*cause & !INPUT_LINES) | lines;
        Ok(())
    }
}
