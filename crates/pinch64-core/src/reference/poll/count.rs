// SPDX-License-Identifier: GPL-3.0-or-later

use crate::{
    Machine, VirtualAddress, cpu_stall,
    integer_ir::{Action, DataWidth, Expression, Operand},
};

pub(super) enum CountRead {
    Deadline(u64),
    Sample(Sample),
}

// A sampled register may cross independent operations and a return,
// feed one timestamp store and then die. Never follow the sample into
// an address, condition, arithmetic result or the next iteration.
#[derive(Clone, Copy)]
pub(super) struct Sample {
    reg: usize,
    offset: [u64; 3],
}

pub(super) enum SampleUse {
    Independent,
    Overwrite,
    Save([u64; 3]),
}

impl Sample {
    pub(super) fn classify(self, op: &Action) -> Option<SampleUse> {
        let source = Operand::Register(self.reg);
        let write = |reg| {
            if self.reg == reg {
                SampleUse::Overwrite
            } else {
                SampleUse::Independent
            }
        };
        match *op {
            Action::Write { output, expression } => {
                let reads = match expression {
                    Expression::Value(v) => v == source,
                    Expression::Binary(_, a, b) => a == source || b == source,
                };
                (!reads).then(|| write(output))
            }
            Action::Load { base, output, .. } if base != source => Some(write(output)),
            Action::Store {
                base,
                source: value,
                ref width,
                ..
            } if base != source => {
                if value == source {
                    matches!(width, DataWidth::Word).then_some(SampleUse::Save(self.offset))
                } else {
                    Some(SampleUse::Independent)
                }
            }
            Action::RegisterJump {
                source: target,
                link: None,
            } if target != source => Some(SampleUse::Independent),
            _ => None,
        }
    }
}

impl Machine {
    pub(super) fn poll_count_read(
        &self,
        pc: VirtualAddress,
        reg: usize,
        gpr: &mut [u64; 32],
        offset: [u64; 3],
    ) -> Option<CountRead> {
        // This is a placeholder for the varying sample. Only the sign of
        // the guarded difference or a projected final SW may observe it.
        let count = self.cop0.as_ref()?.read_word(9, self.cpu.time, false)?;
        gpr[reg] = super::super::sign_extend_word(count);
        let next = self.cached_kernel_instruction(VirtualAddress(pc.0 + 4))?;
        if cpu_stall::GprRead::Count.interlocks(next, reg) {
            // SUBU overwrites the same register. A surviving destination
            // could instead owe a phase-dependent Count writeback.
            let ticks = self.poll_deadline(pc, reg, gpr, count)?;
            Some(CountRead::Deadline(ticks))
        } else {
            Some(CountRead::Sample(Sample { reg, offset }))
        }
    }

    // SUBU r,deadline,r / BLEZ r,expired / ADDIU r,zero,imm.
    // The difference must stay strictly positive up to the last
    // possible issue. The slot then kills the varying result.
    fn poll_deadline(
        &self,
        pc: VirtualAddress,
        reg: usize,
        gpr: &[u64; 32],
        count: u32,
    ) -> Option<u64> {
        let word = |offset| self.cached_kernel_instruction(VirtualAddress(pc.0 + offset));
        let sub = word(4)?;
        let base = (sub >> 21) & 31;
        let r = reg as u32;
        if base == r
            || sub != (base << 21 | r << 16 | r << 11 | 0x23)
            || word(8)? & 0xffff_0000 != (0x1800_0000 | r << 21)
            || word(12)? & 0xffff_0000 != (0x2400_0000 | r << 16)
        {
            return None;
        }
        let remaining = (gpr[base as usize] as u32).wrapping_sub(count) as i32;
        let cop0 = self.cop0.as_ref()?;
        (remaining > 0).then(|| cop0.ticks_until_count(self.cpu.time, remaining as u64))
    }
}
