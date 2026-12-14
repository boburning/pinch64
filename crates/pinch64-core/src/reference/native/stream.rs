// SPDX-License-Identifier: GPL-3.0-or-later

//! Ordered stores, copies and scans within live cache lines.

use super::*;
use pinch64_native::LoopProgress;

pub(super) struct Stream {
    source: Option<Expression>,
    destination: Expression,
    width: Width,
}

#[derive(Clone, Copy)]
enum Width {
    Byte = 1,
    Halfword = 2,
}

fn increment(op: &IntegerOp, pointer: usize, stride: u64) -> Option<Operation> {
    let Action::Write {
        output,
        expression:
            expr @ Expression::Binary(Binary::WordAdd, Operand::Register(base), Operand::Constant(step)),
    } = op.0
    else {
        return None;
    };
    (output == pointer && base == pointer && step == stride).then(|| Operation::Write {
        output,
        expression: lower_expression(expr),
    })
}

impl Stream {
    // Exactly one store and one subsequent pointer increment. Keep all
    // other register writes in order, including changes to the stored value.
    pub(super) fn store(
        operations: Vec<IntegerOp>,
        destination: usize,
        condition: Expression,
        take_when_true: bool,
    ) -> Option<DecodedLoop> {
        let mut stored = false;
        let mut advanced = false;
        let mut lowered = Vec::with_capacity(operations.len());
        for op in operations {
            lowered.push(match op.0 {
                Action::Store {
                    source,
                    base: Operand::Register(base),
                    displacement: 0,
                    width: DataWidth::Byte,
                } if !stored && base == destination => {
                    stored = true;
                    Operation::StoreByte {
                        source: lower_operand(source),
                        index: destination,
                    }
                }
                Action::Write { output, expression } if output != destination => Operation::Write {
                    output,
                    expression: lower_expression(expression),
                },
                Action::Write { .. } if stored && !advanced => {
                    advanced = true;
                    increment(&op, destination, 1)?
                }
                _ => return None,
            });
        }
        advanced.then_some(DecodedLoop {
            annul_head_slot: false,
            operations: lowered,
            condition,
            take_when_true,
            data: RegionData::Stream(Self {
                width: Width::Byte,
                source: None,
                destination: Expression::Value(Operand::Register(destination)),
            }),
            side_exits: Vec::new(),
        })
    }

    /// Form a fresh address before each in-place byte update. The cursor
    /// advances before the branch, but its slot still stores via the old sum.
    pub(super) fn update(
        ops: &[IntegerOp],
        condition: Expression,
        take_when_true: bool,
    ) -> Option<DecodedLoop> {
        use Operand::Register;
        let [address, load, advance, change, slot] = ops else {
            return None;
        };
        let Action::Write {
            output: temp,
            expression: sum @ Expression::Binary(Binary::WordAdd, Register(base), Register(index)),
        } = address.0
        else {
            return None;
        };
        let Action::Load {
            output: value,
            base: Register(input),
            displacement: 0,
            width: DataWidth::Byte,
            unsigned: true,
        } = load.0
        else {
            return None;
        };
        let Action::Store {
            source: Register(stored),
            base: Register(output),
            displacement: 0,
            width: DataWidth::Byte,
        } = slot.0
        else {
            return None;
        };
        // Only the cursor can change the sum on the next iteration. ADDU
        // wraps by a byte at a time, so the live-line bound also covers wrap.
        if input != temp
            || output != temp
            || stored != value
            || base == index
            || temp == value
            || [base, index].contains(&temp)
            || [base, index].contains(&value)
        {
            return None;
        }
        Some(DecodedLoop {
            annul_head_slot: false,
            operations: vec![
                Operation::Write {
                    output: temp,
                    expression: lower_expression(sum),
                },
                Operation::LoadByte {
                    output: value,
                    index: temp,
                },
                increment(advance, index, 1)?,
                increment(change, value, 1)?,
                Operation::StoreByte {
                    source: lower_operand(Register(value)),
                    index: temp,
                },
            ],
            condition,
            take_when_true,
            data: RegionData::Stream(Self {
                width: Width::Byte,
                source: Some(sum),
                destination: sum,
            }),
            side_exits: Vec::new(),
        })
    }

    /// Both pointers advance once after their respective memory access.
    /// No other operation can change either pointer before the next iteration.
    pub(super) fn decode(
        operations: Vec<IntegerOp>,
        condition: Expression,
        take_when_true: bool,
    ) -> Option<DecodedLoop> {
        let [load, advance, first, second, slot]: [IntegerOp; 5] = operations.try_into().ok()?;
        // A scalar operation can transform the loaded value before the
        // store or update a register afterwards. Never commute the two.
        let update_first = matches!(first.0, Action::Write { .. });
        let (store, update) = if update_first {
            (second, first)
        } else {
            (first, second)
        };
        let Action::Load {
            output,
            base: Operand::Register(source),
            displacement: 0,
            width: DataWidth::Byte,
            unsigned: true,
        } = load.0
        else {
            return None;
        };
        let Action::Store {
            source: Operand::Register(value),
            base: Operand::Register(destination),
            displacement: 0,
            width: DataWidth::Byte,
        } = store.0
        else {
            return None;
        };
        let Action::Write {
            output: updated,
            expression,
        } = update.0
        else {
            return None;
        };
        if value != output
            || source == destination
            || [source, destination]
                .iter()
                .any(|&pointer| pointer == output || pointer == updated)
        {
            return None;
        }
        let write = Operation::Write {
            output: updated,
            expression: lower_expression(expression),
        };
        let store = Operation::StoreByte {
            source: lower_operand(Operand::Register(value)),
            index: destination,
        };
        let (first, second) = if update_first {
            (write, store)
        } else {
            (store, write)
        };
        Some(DecodedLoop {
            annul_head_slot: false,
            operations: vec![
                Operation::LoadByte {
                    output,
                    index: source,
                },
                increment(&advance, source, 1)?,
                first,
                second,
                increment(&slot, destination, 1)?,
            ],
            condition,
            take_when_true,
            data: RegionData::Stream(Self {
                width: Width::Byte,
                source: Some(Expression::Value(Operand::Register(source))),
                destination: Expression::Value(Operand::Register(destination)),
            }),
            side_exits: Vec::new(),
        })
    }

    /// LH, two scalar updates, ADDIU destination and source, ordinary
    /// branch, SH -2(destination). The slot uses the updated pointer.
    pub(super) fn halfword_copy(
        operations: Vec<IntegerOp>,
        condition: Expression,
        take_when_true: bool,
    ) -> Option<DecodedLoop> {
        let [load, first, second, dst, src, slot]: [IntegerOp; 6] = operations.try_into().ok()?;
        let Action::Load {
            output,
            base: Operand::Register(source),
            displacement: 0,
            width: DataWidth::Halfword,
            unsigned: false,
        } = load.0
        else {
            return None;
        };
        let Action::Store {
            source: Operand::Register(value),
            base: Operand::Register(destination),
            displacement: -2,
            width: DataWidth::Halfword,
        } = slot.0
        else {
            return None;
        };
        if value != output || source == destination || [source, destination].contains(&output) {
            return None;
        }
        let scalar = |op: IntegerOp| match op.0 {
            Action::Write {
                output: reg,
                expression,
            } if ![output, source, destination].contains(&reg) => Some(Operation::Write {
                output: reg,
                expression: lower_expression(expression),
            }),
            _ => None,
        };
        Some(DecodedLoop {
            annul_head_slot: false,
            operations: vec![
                Operation::LoadSignedHalfword {
                    output,
                    index: source,
                },
                scalar(first)?,
                scalar(second)?,
                increment(&dst, destination, 2)?,
                increment(&src, source, 2)?,
                Operation::StorePreviousHalfword {
                    source: lower_operand(Operand::Register(value)),
                    index: destination,
                },
            ],
            condition,
            take_when_true,
            data: RegionData::Stream(Self {
                source: Some(Expression::Value(Operand::Register(source))),
                destination: Expression::Value(Operand::Register(destination)),
                width: Width::Halfword,
            }),
            side_exits: Vec::new(),
        })
    }

    pub(super) fn record(&self, stats: &mut NativeCpuStats, count: u64) {
        match self.width {
            Width::Byte => {
                if self.source.is_some() {
                    stats.byte_reads += count;
                }
                stats.byte_writes += count;
            }
            Width::Halfword => {
                stats.halfword_reads += count;
                stats.halfword_writes += count;
            }
        }
    }

    pub(super) fn run(
        &self,
        machine: &mut Machine,
        code: &CompiledLoop,
        limit: NonZeroU32,
    ) -> Option<LoopProgress> {
        let cop0 = machine.cop0.as_ref()?;
        if cop0.watch_lo & 3 != 0 || machine.mi_repeat_active() || machine.mi_upper_active() {
            return None;
        }
        let layout = machine.rdram_map();
        let span = |start: Expression, access| {
            let address = VirtualAddress(start.evaluate(&machine.cpu.gpr));
            // KSEG0 keeps ADDIU +2 followed by SH -2 linear even at the
            // last halfword. A mapped address could cross the signed word boundary.
            if matches!(self.width, Width::Halfword)
                && (!address.is_kseg0() || !address.0.is_multiple_of(2))
            {
                return None;
            }
            let physical = Machine::cached_kernel_physical(cop0, address, access)?;
            let left = dcache::LINE_BYTES - (physical.0 as usize % dcache::LINE_BYTES);
            layout.range(physical, left)?;
            Some((address, physical, left / self.width as usize))
        };
        let (dst, write, room) = span(self.destination, Access::Store)?;
        let Some(source) = self.source else {
            let limit = limit.min(NonZeroU32::new(room as u32)?);
            let output = machine
                .dcache
                .as_mut()?
                .hit_mut(dst, write)?
                .native_bytes(true);
            return Some(code.run(&mut machine.cpu.gpr, output, 0, limit));
        };
        let (src, read, available) = span(source, Access::Load)?;
        // The final pointer updates may leave these lines. Revalidate both
        // translations and hits before allowing any further guest accesses.
        let count = limit.get().min(available.min(room) as u32);
        let limit = NonZeroU32::new(count).expect("aligned access fits");
        let cache = machine.dcache.as_mut()?;
        let input = cache.hit_mut(src, read)?;
        // Distinct slots cannot affect each other during this window. If
        // both hit the same slot, later loads must see earlier stores.
        let separate = !dcache::DataCache::same_index(src, dst);
        let snapshot = separate.then(|| *input.native_bytes(false));
        let output = cache.hit_mut(dst, write)?.native_bytes(true);
        Some(match snapshot {
            Some(bytes) => code.run_with_source_line(&mut machine.cpu.gpr, output, &bytes, limit),
            None => code.run(&mut machine.cpu.gpr, output, 0, limit),
        })
    }
}

/// One read per completed iteration, bounded to a single live line.
pub(super) enum Scan {
    PreIncrementHalfword(usize),
    PostIncrementWord(usize),
}

impl Scan {
    // LW first, then register operations and an unconditional ADDIU in
    // the backedge slot. The branch sees the pre-increment cursor.
    pub(super) fn word(
        operations: &[IntegerOp],
        condition: Expression,
        take_when_true: bool,
    ) -> Option<DecodedLoop> {
        let [
            IntegerOp(Action::Load {
                output,
                base: Operand::Register(source),
                displacement: 0,
                width: DataWidth::Word,
                unsigned: false,
            }),
            body @ ..,
            slot,
        ] = operations
        else {
            return None;
        };
        if output == source {
            return None;
        }
        let mut lowered = Vec::with_capacity(operations.len());
        lowered.push(Operation::LoadIndexedWord {
            output: *output,
            index: *source,
        });
        for op in body {
            let Action::Write { output, expression } = op.0 else {
                return None;
            };
            if output == *source {
                return None;
            }
            lowered.push(Operation::Write {
                output,
                expression: lower_expression(expression),
            });
        }
        lowered.push(increment(slot, *source, 4)?);
        Some(DecodedLoop {
            annul_head_slot: false,
            operations: lowered,
            condition,
            take_when_true,
            data: RegionData::Scan(Self::PostIncrementWord(*source)),
            side_exits: Vec::new(),
        })
    }

    // A taken leading branch replays from its own PC, including the original delay slot.
    pub(super) fn decode(
        operations: Vec<IntegerOp>,
        condition: Expression,
        take_when_true: bool,
        side_exits: Vec<(SideExit, PrefixExit)>,
    ) -> Option<DecodedLoop> {
        let load = operations
            .iter()
            .position(|op| matches!(op.0, Action::Load { .. }))?;
        // No register slot on the taken head, no load on either exit
        // and no load in the backedge slot.
        if side_exits.first()?.1.retired != 0
            || load <= side_exits.last()?.0.operation
            || load + 1 == operations.len()
        {
            return None;
        }
        let Action::Load {
            base: Operand::Register(source),
            ..
        } = operations[load].0
        else {
            return None;
        };
        let mut advanced = false;
        let mut lowered = Vec::with_capacity(operations.len());
        for (i, op) in operations.into_iter().enumerate() {
            lowered.push(match op.0 {
                Action::Write { output, expression } if output != source => Operation::Write {
                    output,
                    expression: lower_expression(expression),
                },
                Action::Write { .. } if !advanced && i < load => {
                    advanced = true;
                    increment(&op, source, 2)?
                }
                Action::Load {
                    output,
                    displacement: 0,
                    width: DataWidth::Halfword,
                    unsigned: true,
                    ..
                } if advanced && i == load && output != source => Operation::LoadUnsignedHalfword {
                    output,
                    index: source,
                },
                _ => return None,
            });
        }
        Some(DecodedLoop {
            annul_head_slot: true,
            operations: lowered,
            condition,
            take_when_true,
            data: RegionData::Scan(Self::PreIncrementHalfword(source)),
            side_exits,
        })
    }

    pub(super) fn run(
        &self,
        machine: &mut Machine,
        code: &CompiledLoop,
        limit: NonZeroU32,
    ) -> Option<LoopProgress> {
        let cop0 = machine.cop0.as_ref()?;
        if cop0.watch_lo & 3 != 0 || machine.mi_repeat_active() || machine.mi_upper_active() {
            return None;
        }
        let (address, stride) = match *self {
            Self::PreIncrementHalfword(source) => {
                // ADDIU sign-extends its word result before the first LHU.
                let first = (machine.cpu.gpr[source] as u32).wrapping_add(2);
                (VirtualAddress(super::super::sign_extend_word(first)), 2)
            }
            Self::PostIncrementWord(source) => (VirtualAddress(machine.cpu.gpr[source]), 4),
        };
        if !address.is_kseg0() || !address.0.is_multiple_of(stride) {
            return None;
        }
        let physical = Machine::cached_kernel_physical(cop0, address, Access::Load)?;
        let room = dcache::LINE_BYTES - physical.0 as usize % dcache::LINE_BYTES;
        machine.rdram_range(physical, room)?;
        let limit = limit.min(NonZeroU32::new((room / stride as usize) as u32)?);
        let line = machine.dcache.as_mut()?.hit_mut(address, physical)?;
        Some(code.run(&mut machine.cpu.gpr, line.native_bytes(false), 0, limit))
    }
}
