// SPDX-License-Identifier: GPL-3.0-or-later

//! Ordered byte stores and copies within live cache lines.

use super::*;
use pinch64_native::LoopProgress;

pub(super) struct ByteStream {
    pub(super) source: Option<usize>,
    destination: usize,
}

fn increment(op: IntegerOp, pointer: usize) -> Option<Operation> {
    let Action::Write {
        output,
        expression:
            expr @ Expression::Binary(Binary::WordAdd, Operand::Register(base), Operand::Constant(1)),
    } = op.0
    else {
        return None;
    };
    (output == pointer && base == pointer).then(|| Operation::Write {
        output,
        expression: lower_expression(expr),
    })
}

impl ByteStream {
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
                    increment(op, destination)?
                }
                _ => return None,
            });
        }
        advanced.then_some(DecodedLoop {
            annul_head_slot: false,
            operations: lowered,
            condition,
            take_when_true,
            data: RegionData::ByteStream(Self {
                source: None,
                destination,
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
        let [load, advance, store, update, slot]: [IntegerOp; 5] = operations.try_into().ok()?;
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
            output: counter,
            expression,
        } = update.0
        else {
            return None;
        };
        if value != output
            || source == destination
            || [source, destination]
                .iter()
                .any(|&pointer| pointer == output || pointer == counter)
        {
            return None;
        }
        Some(DecodedLoop {
            annul_head_slot: false,
            operations: vec![
                Operation::LoadByte {
                    output,
                    index: source,
                },
                increment(advance, source)?,
                Operation::StoreByte {
                    source: lower_operand(Operand::Register(value)),
                    index: destination,
                },
                Operation::Write {
                    output: counter,
                    expression: lower_expression(expression),
                },
                increment(slot, destination)?,
            ],
            condition,
            take_when_true,
            data: RegionData::ByteStream(Self {
                source: Some(source),
                destination,
            }),
            side_exits: Vec::new(),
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
        let layout = machine.rdram_map();
        let span = |reg: usize, access| {
            let address = VirtualAddress(machine.cpu.gpr[reg]);
            let physical = Machine::cached_kernel_physical(cop0, address, access)?;
            let left = dcache::LINE_BYTES - (physical.0 as usize % dcache::LINE_BYTES);
            layout.range(physical, left)?;
            Some((address, physical, left))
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
        let limit = NonZeroU32::new(count).expect("each line holds at least one byte");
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
