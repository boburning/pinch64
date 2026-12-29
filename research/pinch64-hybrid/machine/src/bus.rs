// SPDX-License-Identifier: GPL-3.0-or-later

//! Outside inputs of the research cartridge CPU. Adapted from draft B's
//! reference/flat/bus.rs at 35781b48. Position precedes a CPU operation.
//! DMA and other writes appear before the CPU next sees the affected RAM.

mod stream;

pub use stream::BusIdentity;
pub(crate) use stream::Recorder;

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
    /// The operand to check, before lane selection. Narrow scalar stores
    /// drive the entire low word. Repeat can write a different range.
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
    /// A postponed watch delivered between instructions.
    Watch,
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

    pub(crate) fn bus_step_finished(&mut self, before: Position) {
        if let Some(log) = &mut self.bus_log {
            log.finish_step(before, self.fast.as_ref().unwrap().position);
        }
    }
}
