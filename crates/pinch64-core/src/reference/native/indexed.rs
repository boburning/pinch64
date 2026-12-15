// SPDX-License-Identifier: GPL-3.0-or-later

//! A cached unsigned byte selects a signed word. The byte can itself be
//! selected by another cached byte at a masked coordinate. Preflight the
//! entire chain on each iteration. Commit only guarded uncached halfwords.

use super::*;
use pinch64_native::LoopProgress;

pub(super) struct Indexed {
    pub(super) address: Option<Box<CompiledLoop>>,
    source: Source,
    table: usize,
    halfword: Option<(Operand, i16)>,
}

pub(super) struct Batch {
    pub progress: LoopProgress,
    pub end: BatchEnd,
    pub waits: u64,
}

pub(super) enum BatchEnd {
    Complete,
    LookupMiss,
    PendingSlot,
}

impl Indexed {
    pub(super) fn decode(
        mut ops: Vec<IntegerOp>,
        condition: Expression,
        take_when_true: bool,
    ) -> Option<DecodedLoop> {
        use Operand::{Constant, Register};
        let slot = ops.pop()?;
        let last_load = ops
            .iter()
            .rposition(|op| matches!(op.0, Action::Load { .. }))?;
        let updates = ops.split_off(last_load + 1);
        if !matches!(updates.len(), 1 | 2) {
            return None;
        }
        let [byte, advance, scale, add, word]: [IntegerOp; 5] =
            ops.split_off(ops.len().checked_sub(5)?).try_into().ok()?;
        let Action::Load {
            output: temp,
            base: Register(source),
            displacement: 0,
            width: DataWidth::Byte,
            unsigned: true,
        } = byte.0
        else {
            return None;
        };
        let Action::Write {
            output: pointer,
            expression: step @ Expression::Binary(Binary::WordAdd, Register(input), Constant(_)),
        } = advance.0
        else {
            return None;
        };
        let Action::Write {
            output: scaled,
            expression: Expression::Binary(Binary::WordShiftLeft, Register(index), Constant(2)),
        } = scale.0
        else {
            return None;
        };
        let table = address_base(add, temp)?;
        let Action::Load {
            output,
            base: Register(base),
            displacement: 0,
            width: DataWidth::Word,
            unsigned: false,
        } = word.0
        else {
            return None;
        };
        // The pointer update must not read the temporary or change
        // the word table base before the final lookup.
        if temp == 0
            || [scaled, index, output, base].iter().any(|&r| r != temp)
            || pointer != input
            || pointer == temp
            || table == temp
            || pointer == table
            || !matches!(slot.0, Action::Store { .. })
        {
            return None;
        }
        let mut operations = Vec::new();
        let source = if ops.is_empty() {
            Source::Direct(source)
        } else {
            if source != temp {
                return None;
            }
            Source::Mapped(Box::new(Mapping::decode(
                ops,
                temp,
                table,
                &mut operations,
            )?))
        };
        // All writes to the temporary are overwritten by LW. Keep every
        // other register write in order, including both coordinate updates.
        operations.push(Operation::Write {
            output: pointer,
            expression: lower_expression(step),
        });
        operations.push(Operation::LoadWord { output, offset: 0 });
        for op in updates {
            operations.push(register_write(op)?);
        }
        // Stage the low word after the branch decision. Only the low
        // halfword is published, and only after checking the live address.
        let halfword = if let Action::Store {
            source,
            base,
            displacement,
            width: DataWidth::Halfword,
        } = slot.0
        {
            operations.push(Operation::StoreWord {
                source: lower_operand(source),
                offset: 4,
            });
            Some((base, displacement))
        } else {
            operations.push(Operation::Write {
                output: 0,
                expression: lower_expression(Expression::Value(Constant(0))),
            });
            None
        };
        Some(DecodedLoop {
            operations,
            condition,
            take_when_true,
            annul_head_slot: false,
            data: RegionData::Indexed(Self {
                address: None,
                source,
                table,
                halfword,
            }),
            side_exits: Vec::new(),
        })
    }

    pub(super) fn byte_reads(&self) -> u64 {
        match self.source {
            Source::Direct(_) => 1,
            Source::Mapped(_) => 2,
        }
    }

    pub(super) fn run(
        &self,
        machine: &mut Machine,
        code: &CompiledLoop,
        limit: NonZeroU32,
        clocks: u64,
        mut ticks: u64,
    ) -> Option<Batch> {
        if machine.cop0.as_ref()?.watch_lo & 3 != 0
            || machine.mi_repeat_active()
            || machine.mi_upper_active()
        {
            return None;
        }
        let mut data = [0; dcache::LINE_BYTES];
        let mut progress = LoopProgress {
            iterations: 0,
            exit: LoopExit::BackEdge,
            extra_slots: 0,
        };
        let mut waits = 0;
        let mut pending = 0;
        let mut end = BatchEnd::Complete;
        while progress.iterations < limit.get() {
            // Reserve a full lap before even a partial lookup exit. Only
            // the preceding store's actual wait must fit here. The next
            // slot can leave its own wait outstanding at the boundary.
            let cost = clocks + u64::from(pending);
            if cost > ticks {
                break;
            }
            ticks -= cost;
            // KSEG1 writes bypass both caches. Even an alias cannot
            // change a guarded instruction or either cached input.
            let Some(word) = self.lookup(machine) else {
                // The bound reserves a full next iteration, including
                // the preceding store wait. Stop before the first byte,
                // even when the miss occurred later in the chain.
                if let Some(address) = &self.address {
                    waits += u64::from(pending);
                    pending = 0;
                    let step = address.run(&mut machine.cpu.gpr, &mut data, 0, NonZeroU32::MIN);
                    progress.exit = step.exit;
                }
                end = BatchEnd::LookupMiss;
                break;
            };
            waits += u64::from(pending);
            pending = 0;
            data[..4].copy_from_slice(&word);
            let step = code.run(&mut machine.cpu.gpr, &mut data, 0, NonZeroU32::MIN);
            progress.iterations += 1;
            progress.exit = step.exit;
            let Some(range) = self.destination(machine) else {
                end = BatchEnd::PendingSlot;
                break;
            };
            machine.ram[range.clone()].copy_from_slice(&data[6..8]);
            machine.finish_uncached_store(range);
            if machine.cpu_stall.is_some() {
                let at =
                    machine.cpu.time.ticks() + u64::from(progress.iterations) * clocks + waits - 1;
                pending = machine.store_buffer.post(at, 2);
            }
            if step.exit != LoopExit::BackEdge {
                break;
            }
        }
        if progress.iterations == 0 && !matches!(progress.exit, LoopExit::SideExit(_)) {
            return None;
        }
        // The final admission delay is still owed at the next boundary.
        if let Some(stall) = machine.cpu_stall.as_mut() {
            stall.pending = pending;
        }
        Some(Batch {
            progress,
            end,
            waits,
        })
    }

    fn destination(&self, machine: &Machine) -> Option<std::ops::Range<usize>> {
        let (base, displacement) = self.halfword?;
        let address = VirtualAddress(
            base.evaluate(&machine.cpu.gpr)
                .wrapping_add_signed(i64::from(displacement)),
        );
        let physical = address.kseg1_physical()?;
        if !physical.0.is_multiple_of(2) {
            return None;
        }
        machine.rdram_range(physical, 2)
    }

    fn lookup(&self, machine: &Machine) -> Option<[u8; 4]> {
        let cop0 = machine.cop0.as_ref()?;
        let layout = machine.rdram_map();
        let cache = machine.dcache.as_ref()?;
        let read = |src: VirtualAddress| {
            let byte = Machine::cached_kernel_physical(cop0, src, Access::Load)?;
            // A resident line keeps its physical tag when a chip moves.
            // Only the KSEG1 store needs the current chip selection.
            if !layout.contains_cached_address(byte, 1) {
                return None;
            }
            Some(cache.hit(src, byte)?.read::<1>(byte)[0])
        };
        let gpr = &machine.cpu.gpr;
        let src = match &self.source {
            Source::Direct(reg) => VirtualAddress(gpr[*reg]),
            Source::Mapped(mapping) => {
                let index = mapping.first.bits(gpr)
                    | mapping.second.as_ref().map_or(0, |part| part.bits(gpr));
                let byte = read(add(gpr[mapping.base], index))?;
                add(gpr[mapping.map], u64::from(byte))
            }
        };
        let index = read(src)?;
        // ADDU sign extends the wrapped low word even with a 64-bit base.
        let address = add(gpr[self.table], u64::from(index) * 4);
        let word = Machine::cached_kernel_physical(cop0, address, Access::Load)?;
        if !word.0.is_multiple_of(4) || !layout.contains_cached_address(word, 4) {
            return None;
        }
        Some(cache.hit(address, word)?.read::<4>(word))
    }
}

fn add(base: u64, offset: u64) -> VirtualAddress {
    VirtualAddress((base as i32).wrapping_add(offset as i32) as u64)
}

enum Source {
    Direct(usize),
    Mapped(Box<Mapping>),
}

struct Mapping {
    first: Coordinate,
    second: Option<Coordinate>,
    base: usize,
    map: usize,
}

struct Coordinate {
    input: usize,
    shift: u64,
    mask: u64,
}

impl Coordinate {
    fn decode(shift: &IntegerOp, mask: &IntegerOp) -> Option<(Self, usize)> {
        use Operand::{Constant, Register};
        let Action::Write {
            output,
            expression:
                Expression::Binary(Binary::WordShiftRightArithmetic, Register(input), Constant(shift)),
        } = shift.0
        else {
            return None;
        };
        let Action::Write {
            output: result,
            expression: Expression::Binary(Binary::And, Register(value), Constant(mask)),
        } = mask.0
        else {
            return None;
        };
        (output == value && output == result).then_some((Self { input, shift, mask }, output))
    }

    fn bits(&self, gpr: &[u64; 32]) -> u64 {
        ((gpr[self.input] as i64 >> (self.shift & 31)) as i32 as u64) & self.mask
    }
}

pub(super) fn starts_lookup(ops: &[IntegerOp]) -> bool {
    matches!(
        ops[0].0,
        Action::Write {
            expression: Expression::Binary(Binary::WordShiftRightArithmetic, _, _),
            ..
        }
    ) && ops.iter().any(|op| {
        matches!(
            op.0,
            Action::Load {
                width: DataWidth::Byte,
                ..
            }
        )
    })
}

fn register_write(op: IntegerOp) -> Option<Operation> {
    let Action::Write { output, expression } = op.0 else {
        return None;
    };
    Some(Operation::Write {
        output,
        expression: lower_expression(expression),
    })
}

impl Mapping {
    fn decode(
        mut ops: Vec<IntegerOp>,
        temp: usize,
        table: usize,
        writes: &mut Vec<Operation>,
    ) -> Option<Self> {
        use Operand::{Constant, Register};
        let [start, byte, advance, lookup]: [IntegerOp; 4] =
            ops.split_off(ops.len().checked_sub(4)?).try_into().ok()?;
        let base = address_base(start, temp)?;
        let map = address_base(lookup, temp)?;
        let Action::Load {
            output,
            base: Register(input),
            displacement: 0,
            width: DataWidth::Byte,
            unsigned: true,
        } = byte.0
        else {
            return None;
        };
        let Action::Write {
            output: pointer,
            expression: step @ Expression::Binary(Binary::WordAdd, Register(old), Constant(_)),
        } = advance.0
        else {
            return None;
        };
        // All reads use pre-entry bases. Neither an index nor an
        // intervening pointer update may change a still-needed base.
        if output != temp
            || input != temp
            || pointer != old
            || [map, table, temp].contains(&pointer)
            || [base, map, table].contains(&temp)
        {
            return None;
        }
        let (first, second) = if ops.len() == 2 {
            let [shift, mask]: [_; 2] = ops.try_into().ok()?;
            (Coordinate::decode(&shift, &mask)?, None)
        } else {
            let [shift, other, mask, bits, combine]: [_; 5] = ops.try_into().ok()?;
            let (second, reg) = Coordinate::decode(&other, &bits)?;
            let Action::Write {
                output,
                expression: Expression::Binary(Binary::Or, Register(left), Register(right)),
            } = combine.0
            else {
                return None;
            };
            if output != temp
                || left != temp
                || right != reg
                || second.input == temp
                || [base, map, table, temp].contains(&reg)
            {
                return None;
            }
            // Only the second coordinate survives the final LW.
            writes.push(register_write(other)?);
            writes.push(register_write(bits)?);
            (Coordinate::decode(&shift, &mask)?, Some(second))
        };
        let (first, reg) = first;
        if reg != temp {
            return None;
        }
        writes.push(Operation::Write {
            output: pointer,
            expression: lower_expression(step),
        });
        Some(Self {
            first,
            second,
            base,
            map,
        })
    }
}

fn address_base(op: IntegerOp, temp: usize) -> Option<usize> {
    let Action::Write {
        output,
        expression:
            Expression::Binary(Binary::WordAdd, Operand::Register(base), Operand::Register(index)),
    } = op.0
    else {
        return None;
    };
    (output == temp && index == temp).then_some(base)
}
