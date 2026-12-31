// SPDX-License-Identifier: GPL-3.0-or-later

//! What guest words are, what they cost and which of them form a function.

use std::ops::Range;

/// Bytes that the guest can map apart from their neighbors.
const PAGE: u32 = 4096;
/// The most instructions in one block.
const LONGEST_BLOCK: usize = 64;
/// How far a function may go from the word that asked for it, to either side,
/// in bytes. Data that looks like code can go on without a return.
const REACH: u32 = 4 * 1000;

pub(super) fn opcode(word: u32) -> u32 {
    word >> 26
}

pub(super) fn rs(word: u32) -> u32 {
    word >> 21 & 31
}

pub(super) fn rt(word: u32) -> u32 {
    word >> 16 & 31
}

pub(super) fn rd(word: u32) -> u32 {
    word >> 11 & 31
}

pub(super) fn immediate(word: u32) -> i64 {
    i64::from(word as i16)
}

/// Loads of the integer registers but LDL and LDR.
fn loads(word: u32) -> bool {
    matches!(opcode(word), 0x20..=0x27 | 0x37)
}

/// Stores that use the data cache.
fn stores(word: u32) -> bool {
    matches!(opcode(word), 0x28..=0x2e | 0x39 | 0x3d | 0x3f)
}

/// Whether a word is a load or store that compiled code can complete.
pub(super) fn accesses(word: u32) -> bool {
    matches!(
        opcode(word),
        0x20..=0x2b | 0x2e | 0x31 | 0x35 | 0x37 | 0x39 | 0x3d | 0x3f
    )
}

/// MFC0 and MTC0 of Status.
pub(super) fn moves_status(word: u32) -> bool {
    opcode(word) == 0x10 && word & 0xffff == 12 << 11 && matches!(rs(word), 0 | 4)
}

const CACHE: u32 = 0x2f;

/// CACHE operations that compiled code can complete. Index Load Tag is rare
/// and sets a register of COP0.
pub(super) fn caches(word: u32) -> bool {
    opcode(word) == CACHE
        && matches!(
            rt(word),
            0 | 1 | 8 | 9 | 0x0d | 0x10 | 0x11 | 0x14 | 0x15 | 0x18 | 0x19
        )
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Kind {
    /// Goes on to the next word, unless it has to be interpreted.
    Plain,
    /// The interpreter runs every such word.
    Interpreted,
    Branch,
    BranchLikely,
    Jump,
    Call,
    JumpRegister,
    CallRegister,
}

pub(super) fn kind(word: u32) -> Kind {
    let plain = match opcode(word) {
        0 => match word & 63 {
            8 if word & 0x001f_ffc0 == 0 => return Kind::JumpRegister,
            9 if word & 0x001f_07c0 == 0 => return Kind::CallRegister,
            function => special(word, function),
        },
        1 if rt(word) & !0x13 == 0 && (rt(word) & 0x10 == 0 || rs(word) != 31) => {
            return branch(rt(word) & 2 != 0);
        }
        2 => return Kind::Jump,
        3 => return Kind::Call,
        4..=7 => return branch(false),
        0x14..=0x17 => return branch(true),
        0x11 => match rs(word) {
            8 if rt(word) & !3 == 0 => return branch(rt(word) & 2 != 0),
            0..=2 | 4 | 5 | 16 | 17 | 20 | 21 => true,
            _ => false,
        },
        0x10 => moves_status(word),
        0x08..=0x0f | 0x19 => true,
        CACHE => caches(word),
        _ => accesses(word),
    };
    if plain {
        Kind::Plain
    } else {
        Kind::Interpreted
    }
}

fn branch(likely: bool) -> Kind {
    if likely {
        Kind::BranchLikely
    } else {
        Kind::Branch
    }
}

/// Whether compiled code has the function of a SPECIAL word in this encoding.
fn special(word: u32, function: u32) -> bool {
    match function {
        0 | 2 | 3 | 0x34 => true,
        0x10 | 0x12 => word & 0x03ff_07c0 == 0,
        0x11 | 0x13 => word & 0x001f_ffc0 == 0,
        0x18..=0x1f => word & 0xffc0 == 0,
        0x38 | 0x3a | 0x3b | 0x3c | 0x3e | 0x3f => rs(word) == 0,
        4 | 6 | 7 | 0x14 | 0x16 | 0x17 | 0x20..=0x27 | 0x2a | 0x2b | 0x2d | 0x2f => {
            word >> 6 & 31 == 0
        }
        _ => false,
    }
}

/// Clocks that a word waits for the one after it, outside a delay slot.
pub(super) fn waits(word: u32, next: u32) -> u32 {
    if loads(word) {
        let (first, second) = (rs(next) == rt(word), rt(next) == rt(word));
        if !(first || second) || rt(word) == 0 {
            return 0;
        }
        return u32::from(match opcode(next) {
            2 | 3 => false,
            0x10 | 0x11 => second && rs(next) < 8,
            // Here rt is an FPR.
            0x31 | 0x35 | 0x39 | 0x3d => first,
            CACHE => first && rt(next) == 5,
            _ => true,
        });
    }
    let transfers =
        loads(next) || stores(next) || matches!(opcode(next), 0x1a | 0x1b | 0x31 | 0x35);
    u32::from(stores(word) && transfers)
}

/// Clocks beyond the first that a word always takes.
pub(super) fn clocks(word: u32) -> u32 {
    if moves_status(word) {
        return u32::from(rs(word) == 4);
    }
    match (opcode(word), word & 63) {
        (0, 0x18 | 0x19) => 4,
        (0, 0x1a | 0x1b) => 36,
        (0, 0x1c | 0x1d) => 7,
        (0, 0x1e | 0x1f) => 68,
        _ => 0,
    }
}

/// The most clocks beyond the first that a floating-point word can take. How
/// many depends on its operands.
pub fn most_float_clocks(word: u32) -> u32 {
    if opcode(word) != 0x11 || rs(word) < 16 {
        return 0;
    }
    match word & 63 {
        0x30.. => 0,
        2 => 7,
        3 | 4 => 57,
        _ => 4,
    }
}

/// Words that ran in one piece, at the address where they ran.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct Function {
    pub start: u32,
    pub words: Vec<u32>,
}

impl Function {
    /// Whether it is at an address that goes through the TLB. Such a function
    /// lies within one page.
    pub fn mapped(&self) -> bool {
        self.start >> 30 != 2
    }

    pub(super) fn pc(&self, index: usize) -> u32 {
        self.start.wrapping_add(4 * index as u32)
    }

    /// The whole address of a word, or of one after the last. Past the end of
    /// KUSEG it is not the extension of its low half.
    pub(super) fn address(&self, index: usize) -> i64 {
        extended(self.start) + 4 * index as i64
    }

    pub(super) fn index(&self, address: i64) -> Option<usize> {
        let offset = address - extended(self.start);
        let index = usize::try_from(offset >> 2).ok()?;
        (offset & 3 == 0 && index < self.words.len()).then_some(index)
    }

    /// Where a branch or jump goes, if its word says so.
    pub(super) fn target(&self, index: usize) -> Option<i64> {
        let (word, next) = (self.words[index], self.address(index + 1));
        match kind(word) {
            Kind::Branch | Kind::BranchLikely => Some(branch_target(word, next)),
            Kind::Jump | Kind::Call => Some(jump_target(word, next)),
            _ => None,
        }
    }

    /// Whether this only waits for an interrupt. The interpreter passes the
    /// time of such a wait at once.
    pub(super) fn idles(&self, index: usize) -> bool {
        let word = self.words[index];
        self.words.get(index + 1) == Some(&0)
            && self.target(index) == Some(self.address(index))
            && (word == 0x1000_ffff || kind(word) == Kind::Jump)
    }

    /// Which words begin a block.
    pub(super) fn leaders(&self) -> Vec<bool> {
        let count = self.words.len();
        let mut leads = vec![false; count + 3];
        leads[0] = true;
        for (index, &word) in self.words.iter().enumerate() {
            match kind(word) {
                // The interpreter has to write Status now and then. How long
                // CACHE takes depends on the line it finds.
                Kind::Plain if !caches(word) && (!moves_status(word) || rs(word) == 0) => {}
                Kind::Plain | Kind::Interpreted => leads[index + 1] = true,
                _ => {
                    leads[index + 2] = true;
                    if let Some(target) = self.target(index).and_then(|pc| self.index(pc)) {
                        leads[target] = true;
                    }
                }
            }
        }
        leads.truncate(count);
        let mut length = 0;
        for lead in &mut leads {
            length = if *lead { 1 } else { length + 1 };
            if length > LONGEST_BLOCK {
                *lead = true;
                length = 1;
            }
        }
        leads
    }

    /// Whether a short loop that only waits begins here. The interpreter
    /// passes its laps at once, by the rule of `Burst::repeats` in the core,
    /// and compiled code would run them all.
    pub(super) fn waits_from(&self, first: usize) -> bool {
        let last = self.words.len().saturating_sub(1).min(first + 7);
        (first..last).any(|branch| {
            self.target(branch) == Some(self.address(first)) && self.repeats(first, branch)
        })
    }

    fn repeats(&self, first: usize, branch: usize) -> bool {
        let laps = first..branch + 2;
        let writes = |index: usize| {
            if index == branch {
                0
            } else {
                1_u32 << rt(self.words[index])
            }
        };
        let names = |index: usize| 1_u32 << rs(self.words[index]) | 1 << rt(self.words[index]);
        let all = laps.clone().fold(0, |all, index| all | writes(index)) & !1;
        let (mut done, mut counts) = (0, false);
        laps.clone().all(|index| {
            let word = self.words[index];
            let sources = match opcode(word) {
                _ if index == branch => names(index),
                0 if word == 0 => 0,
                0x09..=0x0f | 0x19 | 0x20 | 0x21 | 0x23..=0x25 | 0x27 | 0x37 => 1 << rs(word),
                _ => return false,
            };
            let mut own = sources & all & !done == 0;
            if !own && matches!(opcode(word), 0x09 | 0x19) && rs(word) == rt(word) {
                let mut others = laps.clone().filter(|&other| other != index);
                own = !counts && others.all(|other| names(other) & sources == 0);
                counts = true;
            }
            done |= writes(index);
            own
        })
    }
}

/// A guest address as the VR4300 holds it.
pub(super) fn extended(pc: u32) -> i64 {
    i64::from(pc.cast_signed())
}

fn branch_target(word: u32, next: i64) -> i64 {
    next + (immediate(word) << 2)
}

fn jump_target(word: u32, next: i64) -> i64 {
    next & !0x0fff_ffff | i64::from(word & 0x03ff_ffff) << 2
}

/// The addresses that control can reach from `seed` without following a call,
/// as one run. `live` reads a guest word. The result only has to be likely
/// code: whoever runs it compares the words first.
pub fn reach(seed: u32, live: impl Fn(u32) -> Option<u32>) -> Option<Range<u32>> {
    let mapped = seed >> 30 != 2;
    let live = |pc: u32| {
        let near = if mapped {
            // Addresses in the last page have no end.
            pc / PAGE == seed / PAGE && pc < 0_u32.wrapping_sub(PAGE)
        } else {
            pc >> 29 == seed >> 29 && pc.abs_diff(seed) < REACH
        };
        if near { live(pc) } else { None }
    };
    let mut span = seed..seed;
    let mut open = vec![seed];
    let mut seen = [false; 2 * REACH.next_multiple_of(PAGE) as usize / 4];
    while let Some(pc) = open.pop() {
        let Some(word) = live(pc) else { continue };
        let place = &mut seen[pc as usize / 4 % (2 * REACH.next_multiple_of(PAGE) as usize / 4)];
        if std::mem::replace(place, true) {
            continue;
        }
        span = span.start.min(pc)..span.end.max(pc + 4);
        let next = pc.wrapping_add(4);
        let kind = kind(word);
        match kind {
            Kind::Plain => open.push(next),
            Kind::Interpreted => {
                // ERET, and opcodes that no VR4300 has, end what looks like code.
                if word != 0x4200_0018 && !matches!(opcode(word), 0x13 | 0x1c..=0x1f | 0x33 | 0x3b)
                {
                    open.push(next);
                }
            }
            _ => {
                if live(next).is_some() {
                    span.end = span.end.max(next + 4);
                }
                match kind {
                    Kind::Branch | Kind::BranchLikely => {
                        open.push(branch_target(word, extended(next)) as u32);
                    }
                    // Another function may be reached by a jump. One inside
                    // what is already known is not another.
                    Kind::Jump => {
                        let target = jump_target(word, extended(next)) as u32;
                        if (seed..span.end).contains(&target) {
                            open.push(target);
                        }
                    }
                    _ => {}
                }
                let always = match kind {
                    Kind::Jump | Kind::JumpRegister => true,
                    Kind::Branch => opcode(word) == 4 && rs(word) == rt(word),
                    _ => false,
                };
                if !always {
                    open.push(next.wrapping_add(4));
                }
            }
        }
    }
    (!span.is_empty()).then_some(span)
}
