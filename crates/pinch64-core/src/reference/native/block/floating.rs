// SPDX-License-Identifier: GPL-3.0-or-later

//! Synchronous effects of the guest's already decoded COP1 operations.

use super::{Block, Fill, Machine, Memory, NativeCpuStats, Step};
use crate::{
    cop1::{Cop1Arithmetic, Cop1MemoryOp, Cop1Transfer, Cop1TransferKind},
    cpu_stall::CpuStall,
    hidden_rdram::Rdram,
    reference::LineTiming,
};
use pinch64_native::{
    Expression, Operand,
    block::{BlockLimit, BlockProgress, Slack},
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
    // A fill on the last retired word, owed to the next issue.
    pub(super) owed: u32,
    // Fill clocks spent, plus the most a refused fill could have needed.
    pub(super) fill_demand: u64,
}

impl Block {
    /// `spare` is how many clocks the run may add to its reservation.
    pub(super) fn run(
        &self,
        machine: &mut Machine,
        stats: &mut NativeCpuStats,
        limit: BlockLimit,
        slack: Slack,
        pass_ticks: u64,
        spare: u64,
    ) -> Option<(BlockProgress, Timing)> {
        // No device or timer deadline, external RSP effect or MMIO access
        // can change the interrupt lines within the admitted ticks. Sample
        // even when an initially clear IE masks an asserted line.
        let rcp_interrupt = self.writes_status && machine.cached_rcp_interrupt_requested();
        // A resident fill's preconditions. MI Repeat refused entry, and
        // neither the RDP nor the RI can change them within the run. Each
        // fill checks its lines against deferred RDP output.
        let layout = machine.rdram_map();
        let ram = machine.ram.len();
        let fills = layout.is_identity(ram) && !super::fills_refused();
        let picture_line = machine.vi.as_ref().is_some_and(crate::vi::Vi::picture_line);
        let timed = machine.cpu_stall.is_some();
        let fill = fills.then(|| Fill {
            block: self,
            pc: machine.cpu.pc,
            ram: Rdram {
                data: &mut machine.ram,
                hidden: machine.hidden_rdram.as_mut(),
                repeat: None,
            },
            layout,
            rdp: machine.dp.as_ref(),
            timing: timed.then_some(LineTiming {
                ri: machine.ri.as_mut(),
                dirty_refill: &mut machine.dirty_refill,
                picture_line,
            }),
            entry: machine.cpu.time.ticks(),
            video_read: machine.device_deadlines.next,
            stride: (self.main + self.exits[self.main].clocks as usize) as u64
                + u64::from(self.backedge_wait),
            spare,
            used: 0,
            short: false,
            cop1_waits: 0,
            last: None,
        });
        let cop0 = machine.cop0.as_mut()?;
        let mut memory = Memory {
            rcp_interrupt,
            cop0,
            time: machine.cpu.time,
            pass_ticks,
            cache: machine.dcache.as_mut()?,
            stats,
            ram,
            fill,
        };
        let gpr = &mut machine.cpu.gpr;
        let code = &self.code;
        let hi_lo = [&mut machine.hi_lo.hi, &mut machine.hi_lo.lo];
        // Fill clocks before the last retirement pass now. Any later
        // ones stay owed to the next issue.
        let filled = |memory: &Memory, progress: &BlockProgress| {
            memory.fill.as_ref().map_or((0, 0, 0), |fill| {
                let owed = fill.owed(progress);
                let refused = if fill.short {
                    u64::from(crate::cpu_stall::MAX_DATA_LINE_STALL)
                } else {
                    0
                };
                (fill.used - u64::from(owed), owed, fill.used + refused)
            })
        };
        if !self.cop1.required() {
            let progress =
                code.run_with_slack(gpr, hi_lo, limit, slack, |tag, position, address, value| {
                    memory.access(tag, position, address, value)
                });
            let (elapsed, owed, fill_demand) = filled(&memory, &progress);
            let timing = Timing {
                elapsed,
                last: None,
                owed,
                fill_demand,
            };
            return Some((progress, timing));
        }

        let full = memory.cop0.full_fpr_width();
        let cop1 = &mut machine.cop1;
        let mut stall = machine.cpu_stall.unwrap_or_default();
        let mut elapsed = 0;
        // Only the immediately following position consumes a result.
        // A repeated pass always crossed a branch and a non-COP1 slot.
        let mut through = 0;
        // Blocks with COP1 operations have no rejoins.
        debug_assert_eq!(slack, Slack::default());
        let progress = code.run(gpr, hi_lo, limit, |tag, position, address, value| {
            if let Some(fill) = &mut memory.fill {
                fill.cop1_waits = elapsed;
            }
            let Some(index) = tag.checked_sub(FIRST) else {
                return memory.access(tag, position, address, value);
            };
            match self.cop1.calls.get(index as usize)? {
                Call::Condition => return Some(u64::from(cop1.condition())),
                Call::Transfer(transfer) => return transfer.try_retire(cop1, full, address),
                // Resolve the transfer register using the live FR setting.
                // A refused load leaves even an aliased pair untouched.
                Call::Memory(operation, ft) => match operation {
                    Cop1MemoryOp::LoadWord => {
                        let word = memory.access(0x31, position, address, 0)?;
                        cop1.write_word(*ft, full, word as u32);
                    }
                    Cop1MemoryOp::LoadDoubleword => {
                        let value = memory.access(0x35, position, address, 0)?;
                        cop1.write_doubleword(*ft, full, value);
                    }
                    Cop1MemoryOp::StoreWord => {
                        let word = cop1.read_word(*ft, full);
                        memory.access(0x39, position, address, u64::from(word))?;
                    }
                    Cop1MemoryOp::StoreDoubleword => {
                        memory.access(0x3d, position, address, cop1.read_doubleword(*ft, full))?;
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
        let end = self.path_end(progress.retired);
        let last = (through != 0 && through == end).then_some(stall);
        elapsed -= last.map_or(0, |s| u64::from(s.pending));
        let (fills, owed, fill_demand) = filled(&memory, &progress);
        let timing = Timing {
            elapsed: elapsed + fills,
            last,
            owed,
            fill_demand,
        };
        Some((progress, timing))
    }
}
