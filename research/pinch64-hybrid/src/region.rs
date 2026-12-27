// SPDX-License-Identifier: GPL-3.0-or-later

//! Word classification and C calls for whole functions.

/// Bytes per instruction cache line, as in `fetched` in sem.h.
pub(crate) const LINE: usize = 32;
pub(crate) const MAX_BLOCK: usize = 64;

/// Whether a word is a load or store that `sem.h` can complete.
pub(crate) fn accesses(word: u32) -> bool {
    matches!(
        word >> 26,
        0x20..=0x2b | 0x2e | 0x31 | 0x35 | 0x37 | 0x39 | 0x3d | 0x3f
    )
}

/// CACHE can drop the line that it is in from the record.
pub(crate) const CACHE: u32 = 0x2f;

/// The most that `stall` in `sem.h` can take for a word.
pub(crate) fn most(word: u32) -> usize {
    let (op, rs, function) = (word >> 26, word >> 21 & 31, word & 63);
    match op {
        0 => match function {
            0x18 | 0x19 => 4,
            0x1a | 0x1b => 36,
            0x1c | 0x1d => 7,
            0x1e | 0x1f => 68,
            _ => 0,
        },
        0x11 if rs >= 16 && function < 0x30 => match function {
            2 => 7,
            3 | 4 => 57,
            _ => 4,
        },
        CACHE => match word >> 16 & 31 {
            0x00 | 0x05 | 0x09 | 0x10 | 0x18 => 5,
            0x04 | 0x08 | 0x11 => 6,
            0x01 => 17,
            0x0d | 0x15 => 10,
            0x19 => 44,
            _ => 0,
        },
        _ if accesses(word) => 1,
        _ => 0,
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Kind {
    Plain,
    /// Always taken by the reference step or the interpreter. Whether
    /// execution can continue at the next word.
    Refused(bool),
    Branch {
        likely: bool,
        always: bool,
    },
    Jump {
        link: bool,
    },
    Register {
        link: bool,
    },
}

// Must accept no more than `branch_kind` in `sem.h`.
pub(crate) fn kind(word: u32) -> Kind {
    let (op, rs, rt) = (word >> 26, word >> 21 & 31, word >> 16 & 31);
    match op {
        0 => match word & 63 {
            8 if word & 0x001f_ffc0 == 0 => Kind::Register { link: false },
            9 if word & 0x001f_07c0 == 0 => Kind::Register { link: true },
            8 | 9 | 0x0d => Kind::Refused(false),
            0x0c | 0x0f | 0x01 | 0x05 | 0x0a | 0x0b | 0x0e | 0x15 => Kind::Refused(true),
            _ => Kind::Plain,
        },
        1 if rt & !0x13 != 0 || (rt & 0x10 != 0 && rs == 31) => Kind::Refused(true),
        1 => Kind::Branch {
            likely: rt & 2 != 0,
            always: rs == 0 && rt & 1 != 0,
        },
        2 | 3 => Kind::Jump { link: op == 3 },
        4..=7 | 0x14..=0x17 => Kind::Branch {
            likely: op & 0x10 != 0,
            always: matches!(op, 4 | 0x14) && rs == rt,
        },
        0x10 if word & 0xfe00_003f == 0x4200_0018 => Kind::Refused(false),
        0x10 => Kind::Refused(true),
        0x11 if rs == 8 && rt & !3 == 0 => Kind::Branch {
            likely: rt & 2 != 0,
            always: false,
        },
        0x11 if rs == 8 || rs == 6 => Kind::Refused(true),
        0x12
        | 0x13
        | 0x18
        | 0x1a..=0x1f
        | 0x2c
        | 0x2d
        | 0x30
        | 0x32..=0x34
        | 0x36
        | 0x38
        | 0x3a..=0x3c
        | 0x3e => Kind::Refused(true),
        _ => Kind::Plain,
    }
}

pub(crate) fn branch_target(pc: u32, word: u32) -> u32 {
    pc.wrapping_add(4)
        .wrapping_add((i32::from(word as i16) << 2) as u32)
}

pub(crate) fn jump_target(pc: u32, word: u32) -> u32 {
    (pc.wrapping_add(4) & 0xf000_0000) | ((word & 0x03ff_ffff) << 2)
}

pub(crate) fn idles(pc: u32, word: u32, slot: Option<u32>) -> bool {
    slot == Some(0) && (word == 0x1000_ffff || (word >> 26 == 2 && jump_target(pc, word) == pc))
}

/// Call a non-transfer operation in sem.h with its immediate read at run time if relocated.
pub(crate) fn call_on(word: u32, text: &str, interpreter: u32) -> String {
    let (op, rs, function) = (word >> 26, word >> 21 & 31, word & 63);
    let name = match op {
        0 if SPECIAL.contains(&function) => format!("sp_{function:02x}"),
        0x11 if rs < 8 => "fp_move".to_owned(),
        0x11 if matches!(rs, 16 | 17) => {
            let kind = if rs == 16 { 's' } else { 'd' };
            return match function {
                0..=3 => format!("fp_{kind}_binary(c, {text})"),
                0x30.. => format!("fp_{kind}_compare(c, {text})"),
                _ => format!("fp_other(c, {text})"),
            };
        }
        0x11 => return format!("fp_other(c, {text})"),
        0x25 | 0x27 => format!("op_{:02x}", op - 4),
        0x08..=0x0f
        | 0x19
        | 0x20..=0x24
        | 0x26
        | 0x28..=0x2b
        | 0x2e
        | 0x2f
        | 0x31
        | 0x35
        | 0x37
        | 0x39
        | 0x3d
        | 0x3f => format!("op_{op:02x}"),
        _ => return "0".to_owned(),
    };
    format!("{name}(c, r, {text}, {interpreter})")
}

/// SPECIAL functions with a fast path in `sem.h`.
const SPECIAL: [u32; 40] = [
    0x00, 0x02, 0x03, 0x04, 0x06, 0x07, 0x10, 0x11, 0x12, 0x13, 0x14, 0x16, 0x17, 0x18, 0x19, 0x1a,
    0x1b, 0x1c, 0x1d, 0x1e, 0x1f, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x2a, 0x2b, 0x2d,
    0x2f, 0x34, 0x38, 0x3a, 0x3b, 0x3c, 0x3e, 0x3f,
];
