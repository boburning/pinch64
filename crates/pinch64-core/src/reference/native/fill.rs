// SPDX-License-Identifier: GPL-3.0-or-later

use super::{Action, Binary, DataWidth, Expression, IntegerOp, Machine, Operand, VirtualAddress};
use crate::integer_ir::CheckedArithmetic;

#[derive(Clone, Copy)]
enum Width {
    Word = 4,
    Doubleword = 8,
}

/// One invariant store before a pointer increment in the slot.
/// Generated code computes the exact iteration count and all register effects.
/// The caller commits just that prefix of the destination before returning.
pub(super) struct Fill {
    base: usize,
    source: Operand,
    width: Width,
}

impl Fill {
    pub(super) fn extract(ops: &mut Vec<IntegerOp>) -> Option<Self> {
        let (slot, body) = ops.split_last()?;
        let (base, step) = match slot.0 {
            Action::Write {
                output,
                expression:
                    Expression::Binary(
                        Binary::WordAdd,
                        Operand::Register(input),
                        Operand::Constant(step),
                    ),
            } if output == input && matches!(step, 4 | 8) => (output, step),
            Action::CheckedArithmetic {
                output,
                operation: CheckedArithmetic::WordAdd,
                left: Operand::Register(input),
                right: Operand::Constant(4),
            } if output == input => (output, 4),
            _ => return None,
        };
        let mut store = None;
        let mut written = 1u32 << base;
        for (i, op) in body.iter().enumerate() {
            match op.0 {
                Action::Write { output, .. } if output != base => written |= 1 << output,
                Action::Store {
                    base: Operand::Register(pointer),
                    displacement: 0,
                    ref width,
                    source,
                } if pointer == base && store.is_none() => {
                    let width = match (width, step) {
                        (DataWidth::Word, 4) => Width::Word,
                        (DataWidth::Doubleword, 8) => Width::Doubleword,
                        _ => return None,
                    };
                    store = Some((i, source, width));
                }
                _ => return None,
            }
        }
        let (index, source, width) = store?;
        if let Operand::Register(r) = source
            && written & (1 << r) != 0
        {
            return None;
        }
        // Only this guarded region can lower ADDI as ADDIU. Each pointer
        // is in KSEG1 RDRAM, so even the final increment past the page
        // cannot overflow a signed word.
        ops.last_mut()?.0 = Action::Write {
            output: base,
            expression: Expression::Binary(
                Binary::WordAdd,
                Operand::Register(base),
                Operand::Constant(step),
            ),
        };
        ops.remove(index);
        Some(Self {
            base,
            source,
            width,
        })
    }

    pub(super) fn count_writes(&self, stats: &mut super::NativeCpuStats, iterations: u32) {
        let counter = match self.width {
            Width::Word => &mut stats.writes,
            Width::Doubleword => &mut stats.doubleword_writes,
        };
        *counter += u64::from(iterations);
    }

    pub(super) fn destination(&self, machine: &Machine, limit: u32) -> Option<(usize, u32)> {
        let address = VirtualAddress(machine.cpu.gpr[self.base]);
        let physical = address.kseg1_physical()?;
        if !physical.0.is_multiple_of(self.width as u32)
            || machine.cop0.as_ref()?.watch_lo & 3 != 0
            || machine.mi_repeat_active()
            || machine.mi_upper_active()
        {
            return None;
        }
        // Stay in a single 4 KiB page. KSEG1 bypasses both caches and
        // translation, and ADDIU preserves its sign extension throughout.
        let count = limit.min((4096 - (physical.0 & 4095)) / self.width as u32);
        let range = machine.rdram_range(physical, count as usize * self.width as usize)?;
        Some((range.start, count))
    }

    pub(super) fn commit(&self, machine: &mut Machine, start: usize, iterations: u32) {
        // Native execution publishes pending RDP output before entry.
        // No other CPU access or device can observe an intermediate store.
        let range = start..start + iterations as usize * self.width as usize;
        let value = self.source.evaluate(&machine.cpu.gpr);
        let bytes = &mut machine.ram[range.clone()];
        match self.width {
            Width::Word => bytes
                .as_chunks_mut::<4>()
                .0
                .fill((value as u32).to_be_bytes()),
            Width::Doubleword => bytes.as_chunks_mut::<8>().0.fill(value.to_be_bytes()),
        }
        crate::hidden_rdram::transfer(machine.hidden_rdram.as_mut(), &machine.ram, range);
    }
}
