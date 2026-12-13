// SPDX-License-Identifier: GPL-3.0-or-later

//! A cached unsigned byte selects a signed word. Leave the store in the
//! ordinary delay slot so each entry sees the effects of the last store.

use super::*;
use pinch64_native::LoopProgress;

pub(super) struct Indexed {
    source: usize,
    table: usize,
}

impl Indexed {
    pub(super) fn decode(
        ops: Vec<IntegerOp>,
        condition: Expression,
        take_when_true: bool,
    ) -> Option<DecodedLoop> {
        use Operand::{Constant, Register};
        let [byte, advance, scale, add, word, update, slot]: [IntegerOp; 7] =
            ops.try_into().ok()?;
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
        let Action::Write {
            output: address,
            expression: Expression::Binary(Binary::WordAdd, Register(table), Register(offset)),
        } = add.0
        else {
            return None;
        };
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
        let Action::Write {
            output: last,
            expression,
        } = update.0
        else {
            return None;
        };
        // Only the first pointer advance intervenes between the two reads.
        // It must neither observe nor clobber the temporary or table base.
        if temp == 0
            || [scaled, index, address, offset, output, base]
                .iter()
                .any(|&r| r != temp)
            || pointer != input
            || pointer == temp
            || table == temp
            || pointer == table
            || !matches!(slot.0, Action::Store { .. })
        {
            return None;
        }
        // The index, scaled offset and address are overwritten by LW.
        // Preflight both reads before the first register write and pass
        // the selected big-endian word through the existing line ABI.
        Some(DecodedLoop {
            operations: vec![
                Operation::Write {
                    output: pointer,
                    expression: lower_expression(step),
                },
                Operation::LoadWord { output, offset: 0 },
                Operation::Write {
                    output: last,
                    expression: lower_expression(expression),
                },
                // The real slot runs at its guest PC after the native exit.
                Operation::Write {
                    output: 0,
                    expression: lower_expression(Expression::Value(Constant(0))),
                },
            ],
            condition,
            take_when_true,
            annul_head_slot: false,
            data: RegionData::Indexed(Self { source, table }),
            side_exits: Vec::new(),
        })
    }

    pub(super) fn run(&self, machine: &mut Machine, code: &CompiledLoop) -> Option<LoopProgress> {
        let cop0 = machine.cop0.as_ref()?;
        if cop0.watch_lo & 3 != 0 || machine.mi_repeat_active() || machine.mi_upper_active() {
            return None;
        }
        let layout = machine.rdram_map();
        let cache = machine.dcache.as_ref()?;
        let src = VirtualAddress(machine.cpu.gpr[self.source]);
        let byte = Machine::cached_kernel_physical(cop0, src, Access::Load)?;
        layout.range(byte, 1)?;
        let [index] = cache.hit(src, byte)?.read::<1>(byte);
        // ADDU sign extends the wrapped low word even with a 64-bit base.
        let table = machine.cpu.gpr[self.table] as i32;
        let address = VirtualAddress(table.wrapping_add(i32::from(index) * 4) as u64);
        let word = Machine::cached_kernel_physical(cop0, address, Access::Load)?;
        if !word.0.is_multiple_of(4) {
            return None;
        }
        layout.range(word, 4)?;
        let mut data = [0; dcache::LINE_BYTES];
        data[..4].copy_from_slice(&cache.hit(address, word)?.read::<4>(word));
        Some(code.run(&mut machine.cpu.gpr, &mut data, 0, NonZeroU32::MIN))
    }
}
