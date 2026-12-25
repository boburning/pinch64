// SPDX-License-Identifier: GPL-3.0-or-later

//! Run a [`BusLog`](super::BusLog) again on a machine that has a CPU and
//! RDRAM and no devices.
//!
//! The same engine and the same reference steps run as in a game. Between
//! two entries of the log the CPU depends on nothing outside it, so it runs
//! to the exact position of the next one. There, what the log holds is
//! applied, or handed to the instruction that asks for it.

use super::bus::{Entry, Feed};
use super::*;

/// The most instructions to give the engine at once.
const MOST: u64 = 1 << 20;

/// A log being replayed.
pub struct Replay {
    machine: Machine,
    /// Nothing ran since the last checkpoint.
    checked: bool,
    replayed: Replayed,
}

/// What a replay went through. A log is whole and consistent by itself even
/// if it is short or begins again where it should not. Compare these with what
/// the recording said, kept apart from the log.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Replayed {
    pub at: Position,
    /// Times that the log gave a new state, the first one included.
    pub starts: u64,
    pub checkpoints: u64,
    /// SHA-256 of the whole log, once its end is reached.
    pub sha256: Option<[u8; 32]>,
}

impl Replay {
    /// Read `log` and take its first state. `engine` runs the instructions.
    pub fn new(
        log: Box<dyn std::io::Read + Send>,
        engine: Box<dyn FlatEngine>,
    ) -> Result<Self, Divergence> {
        let refused = |why| Divergence {
            at: Position::default(),
            pc: 0,
            checkpoints: 0,
            why,
        };
        let feed = Feed::open(log).map_err(refused)?;
        let Some((_, Entry::Start { ram, .. })) = &feed.head else {
            return Err(refused(Mismatch::Damaged("no state at its start".into())));
        };
        let bytes = ram.len();
        if !matches!(bytes, 0x40_0000 | 0x80_0000) {
            return Err(refused(Mismatch::Damaged(format!("{bytes} bytes of RAM"))));
        }
        let mut machine = Machine::with_ram(VirtualAddress(0), bytes);
        machine.flat = Some(Box::new(Flat::new(engine, bytes)));
        machine.flat_mode = FlatMode {
            // A replay keeps no time, so an instruction costs only itself.
            contract: Contract {
                fill_instructions: 0,
                data_fill_instructions: 0,
                ..Contract::default()
            },
            engaged: true,
            fetched: vec![0; FETCH_LINES],
            data: vec![0; DATA_LINES],
            ..FlatMode::default()
        };
        machine.bus = bus::Bus::Replay(Box::new(feed));
        Ok(Self {
            machine,
            checked: true,
            replayed: Replayed::default(),
        })
    }

    pub fn position(&self) -> Position {
        self.machine.flat_position()
    }

    pub fn replayed(&self) -> Replayed {
        Replayed {
            at: self.position(),
            ..self.replayed
        }
    }

    /// The CPU as replayed. Its time means nothing.
    pub fn observe_cpu(&self) -> crate::CpuObservation {
        self.machine.cpu
    }

    pub fn engine(&mut self) -> &mut dyn FlatEngine {
        self.machine.flat_engine().expect("made with one").0
    }

    /// Change the state being replayed, to see that a checkpoint notices.
    pub fn flip_ram_bit(&mut self, physical: u32) {
        self.machine.ram[physical as usize] ^= 1;
    }

    /// Run to the next checkpoint and compare there. Returns its position, or
    /// `None` at the end of the log.
    pub fn next_checkpoint(&mut self) -> Result<Option<Position>, Divergence> {
        self.run().map_err(|why| Divergence {
            at: self.position(),
            pc: self.machine.cpu.pc.0,
            checkpoints: self.machine.feed().checkpoints,
            why,
        })
    }

    fn run(&mut self) -> Result<Option<Position>, Mismatch> {
        loop {
            let at = self.position();
            let machine = &mut self.machine;
            let Some((to, entry)) = &machine.feed().head else {
                return Err(Mismatch::Damaged("no entry".into()));
            };
            let (to, input) = (*to, entry.is_input());
            if let Entry::Start { .. } = entry {
                if !self.checked {
                    return Err(Mismatch::Damaged("a new state with no checkpoint".into()));
                }
                self.apply()?;
                self.replayed.starts += 1;
            } else if at < to && at.retired <= to.retired && at.faults <= to.faults {
                self.checked = false;
                self.run_toward(to)?;
            } else if at != to {
                return Err(Mismatch::Passed("an entry of the log"));
            } else if input {
                self.checked = false;
                self.step()?;
                if self.position() == to
                    && matches!(&self.machine.feed().head, Some((next, _)) if *next == to)
                {
                    return Err(Mismatch::Passed("an input that no instruction took"));
                }
            } else if let Entry::End { checkpoints, .. } = *entry {
                return if !self.checked {
                    Err(Mismatch::Damaged("an end with no checkpoint".into()))
                } else if checkpoints == machine.feed().checkpoints {
                    self.replayed.sha256 = Some(machine.feed().finish()?);
                    Ok(None)
                } else {
                    Err(Mismatch::Damaged(format!("{checkpoints} checkpoints said")))
                };
            } else {
                self.checked = self.apply()?;
                if self.checked {
                    self.replayed.checkpoints += 1;
                    return Ok(Some(at));
                }
            }
        }
    }

    /// Apply the entry at hand, which stands between instructions. Returns
    /// whether it was a checkpoint.
    fn apply(&mut self) -> Result<bool, Mismatch> {
        let machine = &mut self.machine;
        let (at, entry) = machine.feed().advance()?.expect("looked at before");
        match entry {
            Entry::Start { state, ram } => {
                if ram.len() != machine.ram.len() {
                    return Err(Mismatch::Damaged("another size of RAM".into()));
                }
                machine.replay_start(at, &state, ram);
                let bytes = machine.ram.len();
                machine.flat.as_mut().expect("made with one").reset(bytes);
            }
            Entry::Write { physical, bytes } => {
                let start = physical as usize;
                let range = start..start + bytes.len();
                let Some(place) = machine.ram.get_mut(range.clone()) else {
                    return Err(Mismatch::Damaged(format!("a write at {physical:#x}")));
                };
                place.copy_from_slice(&bytes);
                machine
                    .hidden_rdram
                    .as_mut()
                    .expect("made at the start")
                    .record_other(range);
            }
            Entry::Interrupt { lines } => {
                let displaced = machine.displaced_slot();
                let deferred = machine.cpu_stall.is_some_and(|stall| stall.interrupt_delay);
                let cop0 = machine.cop0.as_mut().expect("made at the start");
                cop0.cause = cop0.cause & !bus::LINES | lines & bus::LINES;
                if displaced || deferred || !cop0.interrupt_ready(false) {
                    return Err(Mismatch::Refused("an interrupt"));
                }
                machine.enter_flat_interrupt();
            }
            Entry::Watch => {
                let masked = machine.cop0.as_ref().is_some_and(Cop0::exception_level);
                if masked || machine.displaced_slot() || machine.enter_flat_watch().is_none() {
                    return Err(Mismatch::Refused("a watch exception"));
                }
            }
            Entry::Checkpoint(point) => {
                machine.replay_checkpoint(&point)?;
                return Ok(true);
            }
            Entry::Load { .. } | Entry::Store { .. } | Entry::Cop0 { .. } | Entry::End { .. } => {
                unreachable!("not between instructions")
            }
        }
        Ok(false)
    }

    /// Run toward a later position and never past it.
    fn run_toward(&mut self, to: Position) -> Result<(), Mismatch> {
        let left = to.retired - self.position().retired;
        if left == 0 {
            // Only a fault is missing, and an engine takes none.
            return self.step();
        }
        // Outside of a single instruction, a delay slot can run beyond the
        // budget.
        let budget = left.saturating_sub(1).clamp(1, MOST).cast_signed();
        match self.machine.enter_engine(budget, left == 1) {
            None => self.step(),
            Some(done) if done.count != 0 => Ok(()),
            Some(done) => match done.exit {
                FlatExit::Idle => Err(Mismatch::Waits),
                _ => self.step(),
            },
        }
    }

    fn step(&mut self) -> Result<(), Mismatch> {
        let stepped = self.machine.step_flat();
        if let Some(problem) = self.machine.take_input_problem() {
            return Err(problem);
        }
        if let Some(stall) = self.machine.cpu_stall.as_mut() {
            stall.pending = 0;
        }
        match stepped {
            Ok(Step::Retired { .. }) => Ok(()),
            Ok(Step::Waiting) => Err(Mismatch::Waits),
            Err(exit) if delivered(exit) => Ok(()),
            Err(exit) => Err(Mismatch::Stopped(exit)),
        }
    }
}
