// SPDX-License-Identifier: GPL-3.0-or-later

//! Outside inputs of the research cartridge CPU. Adapted from draft B's
//! reference/flat/bus.rs at 35781b48. Position precedes a CPU operation.
//! DMA and other writes appear before the CPU next sees the affected RAM.

mod replay;
mod stream;
mod timing;

pub(crate) use replay::Inputs;
pub use replay::{ReplayCounts, ReplayDivergence, ReplayFailure};
pub use stream::BusIdentity;
pub(crate) use stream::{CpuState, Recorder};
pub use timing::BusTiming;

use crate::{Machine, Position, checkpoint::INPUT_LINES};
use serde::{Deserialize, Serialize};
use std::ops::Range;

/// Interactions that a CPU with only an ordinary byte array for RDRAM
/// cannot reproduce alone. Addresses of CPU operations are on the bus.
/// `Write` offsets are in installed memory, even after a remap.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum BusEvent {
    Fetch {
        pc: u64,
        physical: u32,
        word: u32,
    },
    Load {
        pc: u64,
        physical: u32,
        bytes: Vec<u8>,
    },
    /// Narrow scalars drive the entire low word. Merged stores supply
    /// the selected lanes, not the rest of a word that a device takes, except under Repeat which can use the entire
    /// source to write a different range.
    Store {
        pc: u64,
        physical: u32,
        width: u8,
        bytes: Vec<u8>,
    },
    /// Lines are Cause.IP2 through IP7. A write also checks its source.
    Cop0 {
        pc: u64,
        time: u64,
        lines: u32,
        random: u8,
        value: Option<u64>,
    },
    Write {
        offset: u32,
        bytes: Vec<u8>,
    },
    Interrupt {
        lines: u32,
    },
    /// Either MI mode keeps execution on the reference path. A branch
    /// and empty slot which would otherwise idle can both retire.
    MiMode {
        repeat: bool,
        upper: bool,
    },
    /// A postponed watch delivered between instructions.
    Watch,
    /// The step stopped after setting COP0's first pending watch at
    /// EXL. Check the effective address and direction without completing
    /// the memory transfer. A later retry can fetch a different word.
    WatchLatched {
        pc: u64,
        address: u64,
        store: bool,
    },
    /// The fetch or operand translation found multiple matches and
    /// set Status.TS. Like a latched watch, neither counter advances.
    TlbShutdown {
        pc: u64,
    },
}

impl crate::hidden_rdram::HiddenRdram {
    pub(crate) fn bus_write(&mut self, range: Range<usize>) {
        if !range.is_empty()
            && let Some(writes) = &mut self.bus_writes
        {
            writes.push(range);
        }
    }
}

impl Machine {
    pub(crate) fn begin_bus_segment(&mut self) {
        let Some(fast) = &self.fast else { return };
        let Some(mut log) = self.bus_log.take() else {
            return;
        };
        self.hidden_rdram.as_mut().expect("cartridge").bus_writes = Some(Vec::new());
        log.start(fast.position, self);
        self.bus_log = Some(log);
    }

    pub(crate) fn checkpoint_bus(&mut self) -> bool {
        self.flush_bus_writes();
        let Some(fast) = &self.fast else { return false };
        let Some(mut log) = self.bus_log.take() else {
            return false;
        };
        log.checkpoint(fast.position, self);
        self.bus_log = Some(log);
        true
    }

    // Take the host attachment across a validated restore or reset. Never
    // rewind the writer itself, or include it in guest snapshots/digests.
    pub(crate) fn take_bus_log(&mut self) -> Option<Box<Recorder>> {
        if self.checkpoint_bus() {
            self.hidden_rdram.as_mut().expect("cartridge").bus_writes = None;
            self.bus_log.as_mut().unwrap().end_segment();
        }
        self.bus_log.take()
    }

    // Within a gap between CPU observations only the final visible bytes
    // matter. Combine adjacent and overlapping backing ranges, never holes.
    pub(crate) fn flush_bus_writes(&mut self) {
        let (Some(fast), Some(log)) = (&self.fast, &mut self.bus_log) else {
            return;
        };
        if let Some(mi) = &self.mi {
            log.mi_mode(fast.position, mi.repeating(), mi.upper());
        }
        let writes = self
            .hidden_rdram
            .as_mut()
            .unwrap()
            .bus_writes
            .as_mut()
            .unwrap();
        writes.sort_unstable_by_key(|r| r.start);
        let mut pending = writes.drain(..).peekable();
        while let Some(mut range) = pending.next() {
            while let Some(more) = pending.next_if(|r| r.start <= range.end) {
                range.end = range.end.max(more.end);
            }
            log.event(
                fast.position,
                BusEvent::Write {
                    offset: range.start as u32,
                    bytes: self.ram[range].to_vec(),
                },
            );
        }
    }

    pub(crate) fn bus_interrupt(&mut self, requested: bool) {
        if self.bus_log.is_some() {
            let lines = self.cop0.as_ref().unwrap().cause(requested) & INPUT_LINES;
            self.bus_between_steps(BusEvent::Interrupt { lines });
        }
    }

    pub(crate) fn bus_between_steps(&mut self, event: BusEvent) {
        self.flush_bus_writes();
        if let (Some(fast), Some(log)) = (&self.fast, &mut self.bus_log) {
            log.event(fast.position, event);
        }
    }

    pub(crate) fn begin_bus_step(&mut self) -> Option<StepStart> {
        self.bus_log.as_ref()?;
        self.flush_bus_writes();
        let cpu = self.cop0.as_ref().expect("cartridge");
        Some(StepStart {
            position: self.fast.as_ref().unwrap().position,
            watched: cpu.watch_pending.is_some(),
            shutdown: cpu.tlb_shut_down(),
        })
    }

    pub(crate) fn bus_step_finished(&mut self, start: Option<StepStart>) {
        let Some(start) = start else { return };
        let log = self.bus_log.as_mut().unwrap();
        if self.fast.as_ref().unwrap().position == start.position {
            // An access can stop after changing COP0 but before transferring
            // any data. Preserve the first transition even if the host ends
            // the segment here. A second pause cannot latch it again.
            let cpu = self.cop0.as_ref().unwrap();
            let pc = self.cpu.pc.0;
            let effect = if !start.shutdown && cpu.tlb_shut_down() {
                Some(BusEvent::TlbShutdown { pc })
            } else if !start.watched
                && let Some(watch) = cpu.watch_pending
            {
                Some(BusEvent::WatchLatched {
                    pc,
                    address: watch.address.0,
                    store: watch.store,
                })
            } else {
                None
            };
            log.stop_step(effect);
        }
        log.commit_step(start.position);
    }
}

pub(crate) struct StepStart {
    position: Position,
    watched: bool,
    shutdown: bool,
}
