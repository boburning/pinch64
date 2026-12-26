// SPDX-License-Identifier: GPL-3.0-or-later

//! What the in-process compiler makes of an RSP word.

use pinch64_native::rsp::region::Action;
use pinch64_native::rsp::{Control, Operation};

/// Whether the C semantics accept this word and change no scalar register,
/// flag or system register, as a helper call requires.
fn helped(word: u32) -> bool {
    let (rs, kind) = (word >> 21 & 31, word >> 11 & 31);
    match word >> 26 {
        0x12 => rs & 16 != 0 && !matches!(word & 63, 0x10 | 0x11 | 0x14 | 0x15 | 0x20..=0x27),
        0x32 | 0x3a => kind <= 11,
        _ => false,
    }
}

/// The effect of `word` at `pc`, except the transfer of control itself.
/// `None` leaves it to the core.
pub(crate) fn actions(word: u32, pc: u16) -> Option<Vec<Action>> {
    let field = |at: u32| (word >> at & 31) as u8;
    let (rs, rt, rd) = (field(21), field(16), field(11));
    match word >> 26 {
        0x10 if rs == 0 && rd < 8 && word & 0x7ff == 0 => {
            return Some(vec![Action::ReadSystem {
                output: rt,
                index: rd,
            }]);
        }
        0x12 if rs == 6 && word & 0x7f == 0 => {
            return Some(vec![Action::WriteControl {
                input: rt,
                destination: match rd & 3 {
                    0 => Control::Vco,
                    1 => Control::Vcc,
                    _ => Control::Vce,
                },
            }]);
        }
        // VNOP and VNULL.
        0x12 if rs & 16 != 0 && matches!(word & 63, 0x37 | 0x3f) => return Some(Vec::new()),
        _ => {}
    }
    let mut operations: Vec<Operation> = Vec::new();
    match pinch64_core::rsp_word_operations(word, pc, &mut operations) {
        Some(true) => Some(operations.into_iter().map(Action::Operation).collect()),
        Some(false) if helped(word) => Some(vec![Action::Helper {
            word,
            base: if word >> 26 == 0x12 { 0 } else { rs },
        }]),
        _ => None,
    }
}
