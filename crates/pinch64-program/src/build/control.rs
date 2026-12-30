// SPDX-License-Identifier: GPL-3.0-or-later

//! Conservative flow classification for *offline* discovery. A retired
//! instruction is stronger evidence than these encoding heuristics.

use super::{Address, PADDING, Region};
use std::collections::{BTreeSet, HashSet};

pub(super) const FRAME: u32 = 0x27bd_8000 >> 15; // addiu sp, sp, -N
pub(super) const JR_RA: u32 = 0x03e0_0008;

#[derive(Debug, PartialEq)]
pub(super) enum Flow {
    Plain,
    Branch(Address),
    Jump(Address),
    Call(Address),
    CallRegister,
    Return,
    Register,
    Eret,
    Invalid,
}

pub(super) fn absolute(pc: Address, word: u32) -> u32 {
    ((pc + 4) as u32 & 0xf000_0000) | ((word & 0x03ff_ffff) << 2)
}

pub(super) fn classify(pc: Address, word: u32) -> Flow {
    use Flow::*;
    let (op, rs, rt, function) = (word >> 26, word >> 21 & 31, word >> 16 & 31, word & 63);
    let relative = (pc + 4 + Address::from(word as i16) * 4) & 0xffff_ffff;
    match op {
        0 => match function {
            8 if rs == 31 => Return,
            8 => Register,
            9 => CallRegister,
            0
            | 2..=4
            | 6
            | 7
            | 12
            | 13
            | 15..=20
            | 22..=39
            | 42..=52
            | 54
            | 56
            | 58..=60
            | 62
            | 63 => Plain,
            _ => Invalid,
        },
        1 => match rt {
            8..=12 | 14 => Plain,
            16..=19 => Call(relative),
            1 | 3 if rs == 0 => Jump(relative),
            0..=3 => Branch(relative),
            _ => Invalid,
        },
        2 => Jump(absolute(pc, word).into()),
        3 => Call(absolute(pc, word).into()),
        4 | 20 if rs == rt => Jump(relative),
        4..=7 | 20..=23 => Branch(relative),
        16 => match (rs, function) {
            (0 | 1 | 4 | 5, _) | (16.., 1 | 2 | 6 | 8) => Plain,
            (16.., 24) => Eret,
            _ => Invalid,
        },
        17 => match rs {
            8 if rt < 4 => Branch(relative),
            0..=2 | 4..=6 | 16 | 17 | 20 | 21 => Plain,
            _ => Invalid,
        },
        8..=15 | 24..=27 | 32..=49 | 52 | 53 | 55..=57 | 60 | 61 | 63 => Plain,
        _ => Invalid,
    }
}

#[derive(Default)]
pub(super) struct Body {
    pub end: Address,
    pub calls: BTreeSet<(Address, bool)>,
    pub indirect: bool,
    pub ended: bool,
    pub ragged: bool,
}

impl Region<'_> {
    pub fn valid(&self, pc: Address) -> bool {
        self.code(pc)
            .is_some_and(|w| classify(pc, w) != Flow::Invalid)
    }

    /// Walk only the reachable code in [start, bound), including delay slots.
    /// Keep an observed start if just a *later* word is invalid. Sweeping and
    /// inferring new call targets require a whole descent without such gaps.
    pub fn descend(&self, start: Address, bound: Address, roots: &[Address]) -> Option<Body> {
        use Flow::*;
        let mut body = Body::default();
        let mut seen = HashSet::new();
        let mut stack = vec![start];
        stack.extend_from_slice(roots);
        while let Some(mut pc) = stack.pop() {
            let mut zeros = 0;
            while (start..bound).contains(&pc) && !seen.contains(&pc) {
                let word = self.code(pc);
                let mut flow = word.map_or(Invalid, |w| classify(pc, w));
                let ran = self.ran_at.contains(&pc);
                if flow == Invalid && ran {
                    flow = Plain;
                }
                zeros = if !ran && word == Some(0) {
                    zeros + 4
                } else {
                    0
                };
                if flow == Invalid || zeros > PADDING {
                    body.ragged = true;
                    break;
                }
                seen.insert(pc);
                if flow == Plain {
                    pc += 4;
                    continue;
                }
                if flow == Eret {
                    body.ended = true;
                    break;
                }
                if pc + 4 < bound {
                    if !self.valid(pc + 4) {
                        body.ragged = true;
                        break;
                    }
                    seen.insert(pc + 4);
                }
                match flow {
                    Call(_) | CallRegister => {
                        if let Call(target) = flow {
                            // Only a JAL that ran is known to have been linked.
                            let sure = !self.linked
                                || self.relocated.contains_key(&pc)
                                || word.unwrap() >> 26 != 3;
                            body.calls.insert((target, sure));
                        }
                        if self.code(pc + 8).is_some_and(|w| w >> 15 == FRAME) {
                            // Opening a frame after a call indicates a new
                            // function and a call that doesn't return.
                            body.ended = true;
                            break;
                        }
                    }
                    Branch(target) => {
                        if (start..bound).contains(&target) {
                            stack.push(target);
                        }
                    }
                    Jump(target) => {
                        if (start..bound).contains(&target) {
                            stack.push(target);
                        } else {
                            body.ended = true;
                        }
                        break;
                    }
                    Register | Return => {
                        body.ended = true;
                        body.indirect |= flow == Register;
                        break;
                    }
                    _ => unreachable!(),
                }
                pc += 8;
            }
        }
        body.end = *seen.iter().max()? + 4;
        Some(body)
    }
}

#[cfg(test)]
mod tests {
    use super::{Flow::*, *};

    #[test]
    fn control_flow_and_reserved_words() {
        let pc = 0x8000_1000;
        for (word, expected) in [
            (0, Plain),
            (0x2442_0001, Plain),
            (JR_RA, Return),
            (0x0100_0008, Register),
            (0x0100_f809, CallRegister),
            (0x0c00_0800, Call(0x8000_2000)),
            (0x0800_0800, Jump(0x8000_2000)),
            (0x1040_0003, Branch(pc + 16)),
            (0x1000_ffff, Jump(pc)),
            (0x0401_0004, Jump(pc + 20)),
            (0x0441_0004, Branch(pc + 20)),
            (0x0411_0001, Call(pc + 8)),
            (0x044c_0000, Plain),
            (0x0444_0000, Invalid),
            (0x4200_0018, Eret),
            (0x4080_6000, Plain),
            (0x4500_0002, Branch(pc + 12)),
            (0x4600_0000, Plain),
            (1, Invalid),
            (0x7000_0000, Invalid),
            (0xffff_ffff, Plain),
            (0x4142_4344, Invalid),
        ] {
            assert_eq!(classify(pc, word), expected, "{word:08x}");
        }
        // Guest branch/jump arithmetic wraps independently of the scanner.
        assert_eq!(classify(0, 0x1000_fffe), Jump(0xffff_fffc));
        assert_eq!(classify(0xffff_fffc, 0x0c00_0001), Call(4));
    }
}
