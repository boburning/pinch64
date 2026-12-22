// SPDX-License-Identifier: GPL-3.0-or-later

//! The scalar registers within one block of a region. More registers are live
//! between blocks than a host has, so there they stay in the register file.

use super::REGISTERS;
use cranelift_codegen::ir::{InstBuilder, MemFlagsData, Value, types};
use cranelift_frontend::FunctionBuilder;

#[derive(Clone)]
pub(super) struct File {
    address: Value,
    known: [Option<Value>; REGISTERS],
    written: [bool; REGISTERS],
}

impl File {
    pub(super) fn new(address: Value) -> Self {
        Self {
            address,
            known: [None; REGISTERS],
            written: [false; REGISTERS],
        }
    }

    pub(super) fn read(&mut self, b: &mut FunctionBuilder<'_>, register: u8) -> Value {
        *self.known[usize::from(register)].get_or_insert_with(|| {
            b.ins().load(
                types::I32,
                MemFlagsData::trusted(),
                self.address,
                4 * i32::from(register),
            )
        })
    }

    pub(super) fn write(&mut self, register: u8, value: Value) {
        self.known[usize::from(register)] = Some(value);
        self.written[usize::from(register)] = true;
    }

    /// Store what the block has written so far. Values stay known.
    pub(super) fn publish(&mut self, b: &mut FunctionBuilder<'_>) {
        for (index, written) in self.written.iter_mut().enumerate() {
            if std::mem::take(written) {
                b.ins().store(
                    MemFlagsData::trusted(),
                    self.known[index].expect("written"),
                    self.address,
                    4 * index as i32,
                );
            }
        }
    }

    /// Forget all values at the end of a block.
    pub(super) fn leave(&mut self, b: &mut FunctionBuilder<'_>) {
        self.publish(b);
        self.known = [None; REGISTERS];
    }
}
