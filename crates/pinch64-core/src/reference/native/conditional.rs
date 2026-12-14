// SPDX-License-Identifier: GPL-3.0-or-later

//! A signed halfword selects a row. Out-of-range rows use zero without
//! accessing the table. Stage the live results of the conditional path in
//! a private line and lower the common updates, store and backedge together.

use super::*;
use crate::integer_ir::HiLoOperation;
use pinch64_native::LoopProgress;

pub(super) const SKIPPED: u64 = 6;

pub(super) struct Lookup {
    source: usize,
    origin: usize,
    bound: usize,
    stride: usize,
    column: usize,
    table: usize,
    destination: usize,
    /// Retirements from SH through the end of either path, inclusive.
    pub(super) store_tail: u64,
}

impl Lookup {
    pub(super) fn decode(
        ops: Vec<IntegerOp>,
        condition: Expression,
        take_when_true: bool,
    ) -> Option<DecodedLoop> {
        use Action::{Branch, HiLo, Load, Store, Write};
        use Expression::{Binary as Bin, Value};
        use Operand::{Constant as C, Register as R};
        let mut ops = ops.into_iter().map(|op| op.0);
        let Load {
            output: tmp,
            base: R(source),
            displacement: 0,
            width: DataWidth::Halfword,
            unsigned: false,
        } = ops.next()?
        else {
            return None;
        };
        let Write {
            output: diff,
            expression: Bin(Binary::WordSubtract, R(origin), R(input)),
        } = ops.next()?
        else {
            return None;
        };
        let Write {
            output: flag,
            expression: check @ Bin(Binary::UnsignedLessThan, R(row), R(bound)),
        } = ops.next()?
        else {
            return None;
        };
        let Branch {
            condition: Bin(Binary::Equal, R(test), C(0)),
            take_when_true: true,
            likely: false,
            link: false,
            displacement: 7,
        } = ops.next()?
        else {
            return None;
        };
        let Write {
            output: value,
            expression: Value(C(0)),
        } = ops.next()?
        else {
            return None;
        };
        let HiLo {
            operation: HiLoOperation::MultiplyWord { signed: true },
            left: R(stride),
            right: R(factor),
            ..
        } = ops.next()?
        else {
            return None;
        };
        let HiLo {
            operation: HiLoOperation::ReadLo,
            destination: lo,
            ..
        } = ops.next()?
        else {
            return None;
        };
        let Write {
            output: sum,
            expression: Bin(Binary::WordAdd, R(product), R(column)),
        } = ops.next()?
        else {
            return None;
        };
        let Write {
            output: scaled,
            expression: Bin(Binary::WordShiftLeft, R(index), C(1)),
        } = ops.next()?
        else {
            return None;
        };
        let Write {
            output: address,
            expression: Bin(Binary::WordAdd, R(table), R(offset)),
        } = ops.next()?
        else {
            return None;
        };
        let Load {
            output: result,
            base: R(base),
            displacement: 0,
            width: DataWidth::Halfword,
            unsigned: true,
        } = ops.next()?
        else {
            return None;
        };

        // The guard reads pre-entry inputs. Only tmp, flag and value change
        // before the two paths meet. The table address survives in tmp.
        let written = [tmp, flag, value];
        if written.contains(&0)
            || tmp == flag
            || tmp == value
            || flag == value
            || flag != test
            || value != result
            || [
                diff, input, row, factor, lo, sum, product, scaled, index, address, offset, base,
            ]
            .iter()
            .any(|&r| r != tmp)
            || [origin, bound, stride, column, table]
                .iter()
                .any(|r| written.contains(r))
        {
            return None;
        }
        let mut operations = vec![
            Operation::LoadWord {
                output: tmp,
                offset: 0,
            },
            Operation::Write {
                output: flag,
                expression: lower_expression(check),
            },
            Operation::LoadWord {
                output: tmp,
                offset: 4,
            },
            Operation::LoadWord {
                output: value,
                offset: 8,
            },
        ];
        let mut destination = None;
        let mut changed = written.to_vec();
        let common = ops.len();
        for (index, op) in ops.enumerate() {
            operations.push(match op {
                Write { output, expression } => {
                    changed.push(output);
                    Operation::Write {
                        output,
                        expression: lower_expression(expression),
                    }
                }
                Store {
                    source,
                    base: R(dst),
                    displacement: 0,
                    width: DataWidth::Halfword,
                } if destination.is_none() && !changed.contains(&dst) => {
                    // The backedge is separate from ops, which includes its slot.
                    destination = Some((dst, (common - index + 1) as u64));
                    Operation::StoreWord {
                        source: lower_operand(source),
                        offset: 12,
                    }
                }
                _ => return None,
            });
        }
        // A slot store can leave an interlock pending at exit. Keep
        // that form on the ordinary path.
        if matches!(operations.last(), Some(Operation::StoreWord { .. })) {
            return None;
        }
        let (destination, store_tail) = destination?;
        Some(DecodedLoop {
            operations,
            condition,
            take_when_true,
            annul_head_slot: false,
            data: RegionData::Conditional(Self {
                source,
                origin,
                bound,
                stride,
                column,
                table,
                destination,
                store_tail,
            }),
            side_exits: Vec::new(),
        })
    }

    pub(super) fn buffered(&self, machine: &Machine) -> bool {
        let dst = VirtualAddress(machine.cpu.gpr[self.destination]);
        machine.cpu_stall.is_some() && dst.kseg1_physical().is_some()
    }

    pub(super) fn run(
        &self,
        machine: &mut Machine,
        code: &CompiledLoop,
    ) -> Option<(LoopProgress, bool)> {
        let cop0 = machine.cop0.as_ref()?;
        if cop0.watch_lo & 3 != 0 || machine.mi_repeat_active() || machine.mi_upper_active() {
            return None;
        }
        let layout = machine.rdram_map();
        let translate = |va, access| {
            let p = Machine::cached_kernel_physical(cop0, va, access)?;
            if !p.0.is_multiple_of(2) {
                return None;
            }
            layout.range(p, 2)?;
            Some(p)
        };
        let cache = machine.dcache.as_ref()?;
        let read = |va| {
            let p = translate(va, Access::Load)?;
            Some(u16::from_be_bytes(cache.hit(va, p)?.read::<2>(p)))
        };
        let r = &machine.cpu.gpr;
        let input = read(VirtualAddress(r[self.source]))? as i16;
        let row = (r[self.origin] as i32).wrapping_sub(i32::from(input));
        let mut data = [0; dcache::LINE_BYTES];
        data[..4].copy_from_slice(&row.to_be_bytes());
        let product = if (row as u64) < r[self.bound] {
            let pair = super::super::word_product(r[self.stride], row as u64, true);
            let index = (pair[1] as i32).wrapping_add(r[self.column] as i32);
            let address = (r[self.table] as i32).wrapping_add(index << 1);
            let value = read(VirtualAddress(address as u64))?;
            data[4..8].copy_from_slice(&address.to_be_bytes());
            data[10..12].copy_from_slice(&value.to_be_bytes());
            Some(pair)
        } else {
            data[4..8].copy_from_slice(&row.to_be_bytes());
            None
        };
        // Reads precede the one store even on a line alias. Revalidate
        // from scratch on the next iteration. KSEG1 bypasses dirty lines.
        enum Output<'a> {
            Cached(&'a mut dcache::DataLine, crate::PhysicalAddress),
            Direct(std::ops::Range<usize>),
        }
        let dst = VirtualAddress(r[self.destination]);
        let output = if let Some(p) = dst.kseg1_physical() {
            if !p.0.is_multiple_of(2) {
                return None;
            }
            Output::Direct(layout.range(p, 2)?)
        } else {
            let p = translate(dst, Access::Store)?;
            Output::Cached(machine.dcache.as_mut()?.hit_mut(dst, p)?, p)
        };
        // Every guest access has now been checked.
        if let Some(pair) = product {
            [machine.hi_lo.hi, machine.hi_lo.lo] = pair;
        }
        let progress = code.run(&mut machine.cpu.gpr, &mut data, 0, NonZeroU32::MIN);
        match output {
            Output::Cached(line, p) => line.write(p, &data[14..16]),
            Output::Direct(range) => {
                machine.ram[range.clone()].copy_from_slice(&data[14..16]);
                crate::hidden_rdram::transfer(machine.hidden_rdram.as_mut(), &machine.ram, range);
            }
        }
        Some((progress, product.is_some()))
    }
}
