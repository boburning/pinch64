// SPDX-License-Identifier: GPL-3.0-or-later

//! Decode with the ordinary compiler. No pipeline or promotion policy.
//! Handle live system inputs and C vector helpers as in the pinned trial.

use super::emit::{
    Alu, Comparison, Condition, Control, Logic, Operand, Operation, ProductKind, Transfer,
    TransferKind, Vector, VectorByte, VectorOp, Width,
};
use super::{Action, End};

struct Rsp;

impl Rsp {
    const PC_MASK: u16 = 0xffc;

    /// COP0 is decided below, before the ordinary decoder sees it.
    fn local_word(_: u32) -> bool {
        false
    }
}

include!(concat!(env!("OUT_DIR"), "/decoder.rs"));

pub(super) fn effects(word: u32, pc: u16) -> Option<(Vec<Action>, Option<End>)> {
    let (rs, rt, rd) = (
        (word >> 21 & 31) as u8,
        (word >> 16 & 31) as u8,
        (word >> 11 & 31) as u8,
    );
    let single = |action| Some((vec![action], None));
    match word >> 26 {
        // No semaphore, writes or malformed reads. The compiled block
        // checks the live known bit even when the destination is zero.
        0x10 if rs == 0 && rd < 7 && word & 0x7ff == 0 => {
            return single(Action::ReadSystem {
                output: rt,
                index: rd,
            });
        }
        0x10 => return None,
        0x12 if rs == 6 && word & 0x7f == 0 => {
            return single(Action::WriteControl {
                input: rt,
                destination: match rd & 3 {
                    0 => Control::Vco,
                    1 => Control::Vcc,
                    _ => Control::Vce,
                },
            });
        }
        _ => {}
    }
    let mut operations = Vec::new();
    let end = match decode(word, pc, &mut operations) {
        Word::Stop => return None,
        Word::Plain => None,
        Word::Control(Exit::Branch(taken)) => Some(End::Branch {
            taken,
            otherwise: sequential(sequential(pc)),
        }),
        Word::Control(Exit::Jump(target)) => Some(End::Jump(target)),
        Word::Control(Exit::Register) => Some(End::Register),
        Word::Interpreted => {
            let action = arithmetic(word)
                .map(Operation::Vector)
                .or_else(|| transfer(word).map(Operation::Transfer))
                .or_else(|| scalar_move(word));
            if let Some(op) = action {
                return single(Action::Operation(op));
            }
            // Only local vector operations and transfers may call C.
            // They never write a GPR, change PC or touch a device.
            return match word >> 26 {
                0x12 if vector_compute(word) => single(Action::Helper(word)),
                0x32 | 0x3a if rd <= 11 => single(Action::Helper(word)),
                _ => None,
            };
        }
    };
    Some((operations.into_iter().map(Action::Operation).collect(), end))
}
