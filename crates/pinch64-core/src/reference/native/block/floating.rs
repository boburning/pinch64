// SPDX-License-Identifier: GPL-3.0-or-later

//! Synchronous effects of the guest's already decoded COP1 operations.

use super::{Block, Machine, Memory, NativeCpuStats, Step};
use crate::{
    cop1::{Cop1Arithmetic, Cop1MemoryOp, Cop1Transfer, Cop1TransferKind},
    cpu_stall::CpuStall,
};
use pinch64_native::{
    Expression, Operand,
    block::{BlockLimit, BlockProgress},
};

// Tags after the integer transfers and the Status write refer to
// COP1 operations in this block, never to host addresses.
const FIRST: u32 = super::WRITE_STATUS + 1;

#[derive(Default)]
pub(super) struct Operations {
    calls: Vec<Call>,
    pub(super) max_wait: u32,
}

pub(super) fn is_call(step: Step) -> bool {
    matches!(step, Step::Effect { tag, .. } | Step::Load { tag, .. } if tag >= FIRST)
}

pub(super) enum Call {
    Condition,
    Memory(Cop1MemoryOp, usize),
    Transfer(Cop1Transfer),
    Arithmetic {
        // Exit position before this word, and the position reached by
        // the word it directly follows on its path.
        index: usize,
        follows: usize,
        word: u32,
        operation: Cop1Arithmetic,
    },
}

impl Operations {
    pub(super) fn required(&self) -> bool {
        !self.calls.is_empty()
    }

    fn tag(&mut self, call: Call) -> u32 {
        let tag = FIRST + self.calls.len() as u32;
        self.calls.push(call);
        tag
    }

    pub(super) fn push(&mut self, call: Call, argument: Expression) -> Step {
        Step::Effect {
            argument,
            tag: self.tag(call),
        }
    }

    pub(super) fn branch(&mut self, likely: Option<bool>) -> Step {
        Step::Test {
            tag: self.tag(Call::Condition),
            likely,
        }
    }

    pub(super) fn transfer(&mut self, transfer: Cop1Transfer) -> Step {
        // A move from COP1 publishes a GPR through the same synchronous
        // return as a load. Neither direction accesses the data cache.
        let reg = transfer.gpr;
        match transfer.kind {
            Cop1TransferKind::ReadWord
            | Cop1TransferKind::ReadDoubleword
            | Cop1TransferKind::ReadControl => Step::Load {
                output: reg,
                address: Expression::Value(Operand::Immediate(0)),
                tag: self.tag(Call::Transfer(transfer)),
            },
            _ => self.push(
                Call::Transfer(transfer),
                Expression::Value(Operand::Register(reg)),
            ),
        }
    }

    pub(super) fn arithmetic(
        &mut self,
        index: usize,
        follows: usize,
        word: u32,
        operation: Cop1Arithmetic,
    ) -> Step {
        // Reserve the longest execution minus the issue clock, plus
        // one possible interlock. Charge actual waits only at exit.
        self.max_wait += operation.max_clocks();
        self.push(
            Call::Arithmetic {
                index,
                follows,
                word,
                operation,
            },
            Expression::Value(Operand::Immediate(0)),
        )
    }
}

#[derive(Default)]
pub(super) struct Timing {
    pub(super) elapsed: u64,
    pub(super) last: Option<CpuStall>,
}

impl Block {
    pub(super) fn run(
        &self,
        machine: &mut Machine,
        stats: &mut NativeCpuStats,
        limit: BlockLimit,
        pass_ticks: u64,
    ) -> Option<(BlockProgress, Timing)> {
        // No device or timer deadline, external RSP effect or MMIO access
        // can change the interrupt lines within the admitted ticks. Sample
        // even when an initially clear IE masks an asserted line.
        let rcp_interrupt = self.writes_status && machine.cached_rcp_interrupt_requested();
        let cop0 = machine.cop0.as_mut()?;
        let mut memory = Memory {
            rcp_interrupt,
            cop0,
            time: machine.cpu.time,
            pass_ticks,
            cache: machine.dcache.as_mut()?,
            stats,
            ram: machine.ram.len(),
        };
        let gpr = &mut machine.cpu.gpr;
        let code = &self.code;
        let hi_lo = [&mut machine.hi_lo.hi, &mut machine.hi_lo.lo];
        if !self.cop1.required() {
            let progress = code.run(gpr, hi_lo, limit, |tag, address, value| {
                memory.access(tag, address, value)
            });
            return Some((progress, Timing::default()));
        }

        let full = memory.cop0.full_fpr_width();
        let cop1 = &mut machine.cop1;
        let mut stall = machine.cpu_stall.unwrap_or_default();
        let mut elapsed = 0;
        // Only the immediately following position consumes a result.
        // A repeated pass always crossed a branch and a non-COP1 slot.
        let mut through = 0;
        let progress = code.run(gpr, hi_lo, limit, |tag, address, value| {
            let Some(index) = tag.checked_sub(FIRST) else {
                return memory.access(tag, address, value);
            };
            match self.cop1.calls.get(index as usize)? {
                Call::Condition => return Some(u64::from(cop1.condition())),
                Call::Transfer(transfer) => return transfer.try_retire(cop1, full, address),
                // Resolve the transfer register using the live FR setting.
                // A refused load leaves even an aliased pair untouched.
                Call::Memory(operation, ft) => match operation {
                    Cop1MemoryOp::LoadWord => {
                        let word = memory.access(0x31, address, 0)?;
                        cop1.write_word(*ft, full, word as u32);
                    }
                    Cop1MemoryOp::LoadDoubleword => {
                        let value = memory.access(0x35, address, 0)?;
                        cop1.write_doubleword(*ft, full, value);
                    }
                    Cop1MemoryOp::StoreWord => {
                        let word = cop1.read_word(*ft, full);
                        memory.access(0x39, address, u64::from(word))?;
                    }
                    Cop1MemoryOp::StoreDoubleword => {
                        memory.access(0x3d, address, cop1.read_doubleword(*ft, full))?;
                    }
                },
                Call::Arithmetic {
                    index,
                    follows,
                    word,
                    operation,
                } => {
                    let clocks = operation.try_retire(cop1, full)?;
                    if through != *follows {
                        stall.cop1_result = None;
                    }
                    stall.retire(*word, clocks - 1);
                    elapsed += u64::from(stall.pending);
                    through = *index + 1;
                }
            }
            Some(0)
        });

        // Even if the next transfer refused, a computation ending
        // the retired prefix still owes its clocks to the next issue.
        // An exit before an alternate's first word ends its guard's slot.
        let end = self
            .alternates
            .iter()
            .enumerate()
            .find(|&(n, span)| span.start + n + 1 == progress.retired)
            .map_or(progress.retired, |(_, span)| span.guard + 2);
        let last = (through != 0 && through == end).then_some(stall);
        elapsed -= last.map_or(0, |s| u64::from(s.pending));
        Some((progress, Timing { elapsed, last }))
    }
}
