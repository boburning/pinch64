// SPDX-License-Identifier: GPL-3.0-or-later

use super::{Action, Binary, DataWidth, Expression, IntegerOp, Machine, Operand, VirtualAddress};

/// One invariant doubleword stored before a pointer increment in the slot.
/// Generated code computes the exact iteration count and all register effects.
/// The caller commits just that prefix of the destination before returning.
pub(super) struct Fill {
    base: usize,
    source: Operand,
}

impl Fill {
    pub(super) fn extract(ops: &mut Vec<IntegerOp>) -> Option<Self> {
        let (slot, body) = ops.split_last()?;
        let Action::Write {
            output: base,
            expression:
                Expression::Binary(Binary::WordAdd, Operand::Register(input), Operand::Constant(8)),
        } = slot.0
        else {
            return None;
        };
        if base != input {
            return None;
        }
        let mut store = None;
        let mut written = 1u32 << base;
        for (i, op) in body.iter().enumerate() {
            match op.0 {
                Action::Write { output, .. } if output != base => written |= 1 << output,
                Action::Store {
                    base: Operand::Register(pointer),
                    displacement: 0,
                    width: DataWidth::Doubleword,
                    source,
                } if pointer == base && store.is_none() => store = Some((i, source)),
                _ => return None,
            }
        }
        let (index, source) = store?;
        if let Operand::Register(r) = source
            && written & (1 << r) != 0
        {
            return None;
        }
        ops.remove(index);
        Some(Self { base, source })
    }

    pub(super) fn destination(&self, machine: &Machine, limit: u32) -> Option<(usize, u32)> {
        let address = VirtualAddress(machine.cpu.gpr[self.base]);
        let physical = address.kseg1_physical()?;
        if !physical.0.is_multiple_of(8)
            || machine.cop0.as_ref()?.watch_lo & 3 != 0
            || machine.mi_repeat_active()
            || machine.mi_upper_active()
        {
            return None;
        }
        // Stay in a single 4 KiB page. KSEG1 bypasses both caches and
        // translation, and ADDIU preserves its sign extension throughout.
        let count = limit.min((4096 - (physical.0 & 4095)) / 8);
        let range = machine.rdram_range(physical, count as usize * 8)?;
        Some((range.start, count))
    }

    pub(super) fn commit(&self, machine: &mut Machine, start: usize, iterations: u32) {
        // Native execution publishes pending RDP output before entry.
        // No other CPU access or device can observe an intermediate store.
        let range = start..start + iterations as usize * 8;
        let bytes = self.source.evaluate(&machine.cpu.gpr).to_be_bytes();
        for dest in machine.ram[range.clone()].chunks_exact_mut(8) {
            dest.copy_from_slice(&bytes);
        }
        crate::hidden_rdram::transfer(machine.hidden_rdram.as_mut(), &machine.ram, range);
    }
}
