// SPDX-License-Identifier: GPL-3.0-or-later

use super::{Action, Binary, DataWidth, Expression, IntegerOp, Machine, Operand, VirtualAddress};
use crate::integer_ir::CheckedArithmetic;

#[derive(Clone, Copy)]
enum Width {
    Halfword = 2,
    Word = 4,
    Doubleword = 8,
}

/// Contiguous invariant stores with a fixed pointer increment.
/// Generated code computes the exact iteration count and all register effects.
/// The caller commits just that prefix of the destination before returning.
pub(super) struct Fill {
    base: usize,
    source: Operand,
    width: Width,
    pub(super) stores: u32,
    first_store: u64,
    store_in_slot: bool,
}

impl Fill {
    // ADDIU before the likely backedge, SH in its taken-only slot.
    // Leave the increment and branch in generated code. Its existing
    // fallthrough exit retires both without counting a store iteration.
    pub(super) fn likely_slot(ops: &mut [IntegerOp]) -> Option<Self> {
        let [increment, slot] = ops else {
            return None;
        };
        let Action::Write {
            output: base,
            expression:
                Expression::Binary(Binary::WordAdd, Operand::Register(input), Operand::Constant(2)),
        } = increment.0
        else {
            return None;
        };
        let Action::Store {
            base: Operand::Register(pointer),
            source,
            displacement: 0,
            width: DataWidth::Halfword,
        } = slot.0
        else {
            return None;
        };
        if base != input || base != pointer || source == Operand::Register(base) {
            return None;
        }
        slot.0 = Action::Write {
            output: 0,
            expression: Expression::Value(Operand::Constant(0)),
        };
        Some(Self {
            base,
            source,
            width: Width::Halfword,
            stores: 1,
            first_store: 2, // increment, then branch
            store_in_slot: true,
        })
    }

    // The ordinary side exit and its register slot precede SH. A partial
    // iteration never writes memory. The continuing path stores once, then
    // increments the pointer before testing the ordinary backedge.
    pub(super) fn after_exit(ops: &mut Vec<IntegerOp>, exit: usize) -> Option<Self> {
        let [prefix @ .., store, increment, slot] = ops.as_slice() else {
            return None;
        };
        let Action::Store {
            base: Operand::Register(base),
            source,
            displacement: 0,
            width: DataWidth::Halfword,
        } = store.0
        else {
            return None;
        };
        let Action::Write {
            output,
            expression:
                Expression::Binary(Binary::WordAdd, Operand::Register(input), Operand::Constant(2)),
        } = increment.0
        else {
            return None;
        };
        // The branch was removed, so exit indexes its always-executed slot.
        // Commit reads the source after all register effects, even on exit.
        if exit >= prefix.len()
            || input != base
            || output != base
            || source == Operand::Register(base)
        {
            return None;
        }
        for op in prefix.iter().chain([slot]) {
            let Action::Write { output, .. } = op.0 else {
                return None;
            };
            if output == base || source == Operand::Register(output) {
                return None;
            }
        }
        let index = prefix.len();
        ops.remove(index);
        Some(Self {
            base,
            source,
            width: Width::Halfword,
            stores: 1,
            first_store: index as u64 + 1, // include the removed branch
            store_in_slot: false,
        })
    }

    pub(super) fn extract(ops: &mut Vec<IntegerOp>) -> Option<Self> {
        let (slot, body) = ops.split_last()?;
        if matches!(slot.0, Action::Write { output: 0, .. }) {
            // Unrolled word fills advance before testing the backedge.
            // Keep the increment and the inert slot in generated code.
            let (increment, stores) = body.split_last()?;
            let Action::Write {
                output: base,
                expression:
                    Expression::Binary(
                        Binary::WordAdd,
                        Operand::Register(input),
                        Operand::Constant(step),
                    ),
            } = increment.0
            else {
                return None;
            };
            let count = stores.len() as u32;
            if base != input || step != u64::from(count) * 4 {
                return None;
            }
            let Action::Store { source, .. } = stores.first()?.0 else {
                return None;
            };
            // Commit reads the source after the final pointer update.
            if source == Operand::Register(base) {
                return None;
            }
            for (i, op) in stores.iter().enumerate() {
                let Action::Store {
                    base: Operand::Register(pointer),
                    source: value,
                    displacement,
                    width: DataWidth::Word,
                } = op.0
                else {
                    return None;
                };
                if pointer != base || value != source || displacement != i as i16 * 4 {
                    return None;
                }
            }
            ops.drain(..stores.len());
            return Some(Self {
                base,
                source,
                width: Width::Word,
                stores: count,
                first_store: 0,
                store_in_slot: false,
            });
        }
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
            stores: 1,
            first_store: index as u64,
            store_in_slot: false,
        })
    }

    // Each fill has a single store or one contiguous run of stores.
    // Its other instructions have no interlocks. Preserve the terminal
    // wait when the request stops exactly on a taken slot.
    pub(super) fn post_stores(
        &self,
        machine: &mut Machine,
        iterations: u32,
        length: u64,
        backedge: bool,
    ) -> u64 {
        let Some(stall) = &mut machine.cpu_stall else {
            return 0;
        };
        let start = machine.cpu.time.ticks();
        let mut elapsed = 0;
        let mut last = 0;
        for i in 0..u64::from(iterations) {
            let first = start + i * length + self.first_store;
            for j in 0..u64::from(self.stores) {
                last = machine
                    .store_buffer
                    .post(first + j + elapsed, self.width as usize);
                elapsed += u64::from(last);
            }
        }
        if self.store_in_slot && backedge {
            stall.pending = last;
            elapsed -= u64::from(last);
        }
        elapsed
    }

    pub(super) fn count_writes(&self, stats: &mut super::NativeCpuStats, iterations: u32) {
        let counter = match self.width {
            Width::Halfword => &mut stats.halfword_writes,
            Width::Word => &mut stats.writes,
            Width::Doubleword => &mut stats.doubleword_writes,
        };
        *counter += u64::from(iterations) * u64::from(self.stores);
    }

    pub(super) fn destination(&self, machine: &Machine, limit: u32) -> Option<(usize, u32)> {
        let base = machine.cpu.gpr[self.base];
        let address = VirtualAddress(if self.store_in_slot {
            // Guard the first address after ADDIU, including word sign extension.
            (base as i32).wrapping_add(2) as u64
        } else {
            base
        });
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
        let stride = self.width as u32 * self.stores;
        let count = limit.min((4096 - (physical.0 & 4095)) / stride);
        if count == 0 {
            return None;
        }
        let range = machine.rdram_range(physical, (count * stride) as usize)?;
        Some((range.start, count))
    }

    pub(super) fn commit(&self, machine: &mut Machine, start: usize, iterations: u32) {
        // Entry requires all earlier RDP output to be published.
        // No other CPU access or device can observe an intermediate store.
        let range = start..start + (iterations * self.stores) as usize * self.width as usize;
        let value = self.source.evaluate(&machine.cpu.gpr);
        let bytes = &mut machine.ram[range.clone()];
        match self.width {
            Width::Halfword => bytes
                .as_chunks_mut::<2>()
                .0
                .fill((value as u16).to_be_bytes()),
            Width::Word => bytes
                .as_chunks_mut::<4>()
                .0
                .fill((value as u32).to_be_bytes()),
            Width::Doubleword => bytes.as_chunks_mut::<8>().0.fill(value.to_be_bytes()),
        }
        machine.finish_uncached_store(range);
    }
}
