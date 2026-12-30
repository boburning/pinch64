// SPDX-License-Identifier: GPL-3.0-or-later

//! Compile whole functions of a code map ahead of time.
//!
//! The plan names each function's address and words, one line each:
//! `VRAM WORD,WORD,...`, all in hexadecimal. `cargo xtask program native-plan` makes it
//! from a map and the image that the map's offsets refer to. A loader may
//! change part of some words, which a letter after the word says: `h` for the
//! low 16 bits, `j` for the low 26, `x` if nothing is known of the word.
//!
//! A function becomes one C function with an entry at every word, so the guest
//! can leave it anywhere, for a device access, an exception, an interrupt or
//! another thread, and come back to where it was. All guest state is in the
//! machine whenever it leaves, and a call or return leaves it. See
//! `csrc/native.h` for its two forms of each word.

use crate::region::{
    self, CACHE, COP0, Kind, LINE, MAX_BLOCK, PAGE, accesses, branch_target, jump_target, kind,
    most,
};
use std::collections::BTreeSet;
use std::fmt::Write;

#[cfg(test)]
mod tests;

/// A longer function becomes several, which costs only a way through the
/// dispatcher between them. The compiler's time grows faster than the length.
const LONGEST: usize = 1024;

const HALF: u32 = 0xffff;
const TARGET: u32 = 0x03ff_ffff;
const UNKNOWN: u32 = !0;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct Word {
    bits: u32,
    /// Bits that may differ in RDRAM.
    free: u32,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct Function {
    start: u32,
    words: Vec<Word>,
}

impl Function {
    pub(crate) fn from_line(line: &str) -> Option<Self> {
        fn hex(text: &str) -> Option<u32> {
            if text.len() != 8 || !text.bytes().all(|c| c.is_ascii_hexdigit()) {
                return None;
            }
            u32::from_str_radix(text, 16).ok()
        }
        let (start, words) = line.split_once(' ')?;
        let words = words
            .split(',')
            .map(|text| {
                let (digits, free) = match text.as_bytes().last()? {
                    b'h' => (&text[..text.len() - 1], HALF),
                    b'j' => (&text[..text.len() - 1], TARGET),
                    b'x' => (&text[..text.len() - 1], UNKNOWN),
                    _ => (text, 0),
                };
                Some(Word {
                    bits: hex(digits)?,
                    free,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        let start = hex(start)?;
        // A function must not wrap the guest address space.
        if u64::from(start) + 4 * words.len() as u64 > 1 << 32 {
            return None;
        }
        // Only these have the field, so the rest of the word is still known.
        if !words.iter().all(|word: &Word| match word.free {
            HALF => {
                accesses(word.bits)
                    || matches!(
                        word.bits >> 26,
                        0x09 | 0x0d | 0x0f | 0x1a | 0x1b | 0x2c | 0x2d
                    )
            }
            TARGET => matches!(word.bits >> 26, 2 | 3),
            _ => true,
        }) {
            return None;
        }
        start.is_multiple_of(4).then_some(Self { start, words })
    }

    /// Live learning records exact words only, never relocation masks.
    pub(crate) fn into_exact(self) -> Option<(u32, Vec<u32>)> {
        if self.words.iter().any(|word| word.free != 0) {
            return None;
        }
        Some((
            self.start,
            self.words.into_iter().map(|word| word.bits).collect(),
        ))
    }

    pub(crate) fn len(&self) -> usize {
        self.words.len()
    }

    pub(crate) fn in_kseg0(&self) -> bool {
        self.start >> 29 == 4 && u64::from(self.start) + 4 * self.len() as u64 <= 0xa000_0000
    }

    /// Wholly within addresses that go through the TLB: KUSEG, or KSSEG
    /// and KSEG3 above the direct segments. A function that ends KUSEG is
    /// left out: the next PC is no sign-extended address, so it must fault,
    /// and generated code only keeps the low half of a sequential PC.
    pub(crate) fn mapped(&self) -> bool {
        let end = u64::from(self.start) + 4 * self.len() as u64;
        end < 0x8000_0000 || self.start >= 0xc000_0000
    }

    pub(crate) fn contains(&self, pc: u32) -> bool {
        self.index(pc).is_some()
    }

    /// Byte range within its page of a part at a mapped address.
    pub(crate) fn in_page(&self) -> std::ops::Range<usize> {
        assert!(self.mapped());
        let start = self.start as usize % PAGE;
        assert!(start + 4 * self.len() <= PAGE);
        start..start + 4 * self.len()
    }

    /// The page number of its first word.
    pub(crate) fn page(&self) -> u32 {
        self.start / PAGE as u32
    }

    /// Physical byte range of a whole KSEG0 part.
    pub(crate) fn physical(&self) -> std::ops::Range<usize> {
        assert!(self.in_kseg0());
        let start = (self.start & 0x1fff_ffff) as usize;
        start..start + 4 * self.len()
    }

    pub(crate) fn matches(&self, bytes: &[u8]) -> bool {
        let (words, tail) = bytes.as_chunks::<4>();
        tail.is_empty()
            && words.len() == self.len()
            && self.words.iter().zip(words).all(|(word, &bytes)| {
                let live = u32::from_be_bytes(bytes);
                (live ^ word.bits) & !word.free == 0
            })
    }

    pub(crate) fn to_line(&self) -> String {
        let words: Vec<_> = self
            .words
            .iter()
            .map(|word| {
                let letter = match word.free {
                    HALF => "h",
                    TARGET => "j",
                    UNKNOWN => "x",
                    _ => "",
                };
                format!("{:08x}{letter}", word.bits)
            })
            .collect();
        format!("{:08x} {}", self.start, words.join(","))
    }

    /// Parts of at most [`LONGEST`] words, none of which parts a transfer from
    /// its slot. Two pages at mapped addresses need not be neighbors in RAM,
    /// so there a part also ends with its page. The interpreter then runs a
    /// transfer whose slot is on the next page.
    pub(crate) fn split(self) -> Vec<Self> {
        let mapped = self.mapped();
        if self.len() <= LONGEST && !mapped {
            return vec![self];
        }
        let mut parts = Vec::new();
        let mut from = 0;
        while from < self.words.len() {
            let left_on_page = (PAGE - self.pc(from) as usize % PAGE) / 4;
            let longest = if mapped { left_on_page } else { LONGEST };
            let mut to = (from + longest).min(self.words.len());
            if !mapped
                && to < self.words.len()
                && !matches!(kind(self.words[to - 1].bits), Kind::Plain | Kind::Refused)
            {
                to -= 1;
            }
            parts.push(Self {
                start: self.pc(from),
                words: self.words[from..to].to_vec(),
            });
            from = to;
        }
        parts
    }

    fn pc(&self, at: usize) -> u32 {
        self.start.wrapping_add(4 * at as u32)
    }

    /// The word at this index if its operation is known.
    fn word(&self, at: usize) -> Option<Word> {
        self.words
            .get(at)
            .copied()
            .filter(|word| word.free != UNKNOWN)
    }

    fn index(&self, pc: u32) -> Option<usize> {
        let at = pc.wrapping_sub(self.start) as usize / 4;
        (at < self.words.len()).then_some(at)
    }

    /// The C text for the word, which reads what a loader changes.
    fn text(&self, at: usize) -> String {
        let Word { bits, free } = self.words[at];
        if free == 0 {
            return format!("{bits:#010x}u");
        }
        let physical = self.physical_text(at);
        format!(
            "({:#010x}u | (live(c, {physical}) & {free:#x}u))",
            bits & !free
        )
    }

    /// The C text for the physical address of the word.
    fn physical_text(&self, at: usize) -> String {
        let pc = self.pc(at);
        if self.mapped() {
            format!("(base | {:#x}u)", pc as usize % PAGE)
        } else {
            format!("{:#x}u", pc & 0x1fff_ffff)
        }
    }

    /// Low bits used to find possible edges inside this function.
    /// The CPU computes the full target, including crossings below KSEG0.
    fn target(&self, at: usize) -> Option<u32> {
        let word = self.word(at)?;
        match kind(word.bits) {
            Kind::Branch => Some(branch_target(self.pc(at), word.bits)),
            Kind::Jump if word.free == 0 => Some(jump_target(self.pc(at), word.bits)),
            _ => None,
        }
    }

    /// The words that begin a block.
    fn blocks(&self) -> BTreeSet<usize> {
        let mut starts = BTreeSet::from([0]);
        for at in 0..self.words.len() {
            let Some(word) = self.word(at) else {
                starts.insert(at + 1);
                continue;
            };
            match kind(word.bits) {
                Kind::Plain => {}
                Kind::Refused => {
                    starts.insert(at + 1);
                }
                _ => {
                    starts.insert(at + 2);
                    starts.extend(self.target(at).and_then(|target| self.index(target)));
                }
            }
        }
        let mut length = 0;
        for at in 0..self.words.len() {
            length = if starts.contains(&at) { 1 } else { length + 1 };
            if length > MAX_BLOCK {
                starts.insert(at);
                length = 1;
            }
        }
        starts.split_off(&self.words.len());
        starts
    }

    pub(crate) fn write_c(&self, name: &str, out: &mut String) {
        let blocks = self.blocks();
        let start = self.start;
        writeln!(
            out,
            "int {name}(Ctx *c) {{\n  u64 *const r = c->r; int why, by_word;\n  if (!can_enter(c)) return INTERPRET;"
        )
        .unwrap();
        if self.mapped() {
            let page = self.page();
            writeln!(
                out,
                "  const u32 base = c->map[{page:#x}] & ~0xfffu; (void)base;"
            )
            .unwrap();
        }
        writeln!(out, "  switch (((u32)c->pc - {start:#x}u) >> 2) {{").unwrap();
        for at in 0..self.words.len() {
            let form = if blocks.contains(&at) { 'L' } else { 'X' };
            writeln!(out, "    case {at}: goto {form}{at};").unwrap();
        }
        writeln!(out, "    default: return INTERPRET;\n  }}").unwrap();
        for at in 0..self.words.len() {
            if blocks.contains(&at) {
                self.write_block(at, &blocks, out);
            }
            self.write_one(at, &blocks, out);
        }
        let end = self.pc(self.words.len());
        writeln!(out, "  return stop_at(c, {end:#x}u, NEXT);\n}}").unwrap();
    }

    fn go(&self, target: u32, blocks: &BTreeSet<usize>) -> String {
        match self.index(target) {
            Some(at) if target.is_multiple_of(4) => {
                let form = if blocks.contains(&at) { 'L' } else { 'X' };
                format!("goto {form}{at};")
            }
            _ => format!("return stop_at(c, {target:#x}u, NEXT);"),
        }
    }

    /// Whether the transfer at this index runs its slot in the same step.
    fn slot(&self, at: usize) -> Option<Word> {
        self.word(at + 1)
            .filter(|slot| kind(slot.bits) == Kind::Plain)
    }

    /// The words from `start` up to the next block, if the time suffices.
    fn write_block(&self, start: usize, blocks: &BTreeSet<usize>, out: &mut String) {
        let mut end = start;
        // Whether the block ends in a transfer with its slot.
        let mut transfer = false;
        while end < self.words.len() && (end == start || !blocks.contains(&end)) {
            let Some(word) = self.word(end) else { break };
            match kind(word.bits) {
                // Its wait depends on a word that the function does not hold.
                Kind::Plain if accesses(word.bits) && self.word(end + 1).is_none() => break,
                Kind::Plain => end += 1,
                Kind::Refused => break,
                _ => {
                    transfer = self.slot(end).is_some();
                    break;
                }
            }
        }
        writeln!(out, "L{start}:").unwrap();
        // A transfer alone has nothing to gain.
        if end == start {
            return;
        }
        // Reserve only the plain prefix. A transfer retires its own words,
        // including a delay slot only if the CPU actually completes one.
        let length = end - start;
        let pair = 2 * usize::from(transfer);
        let mut extra = pair
            + self.words[start..end + pair]
                .iter()
                .map(|word| most(word.bits))
                .sum::<usize>();
        writeln!(
            out,
            "  if (!begin_block(c, {length}, {extra})) goto X{start};"
        )
        .unwrap();
        // A COP0 word leaves the fill of its line to the next word.
        let mut unfilled = true;
        for at in start..end {
            let (word, pc) = (self.words[at].bits, self.pc(at));
            unfilled |= (pc as usize).is_multiple_of(LINE) || word >> 26 == CACHE;
            let enters = unfilled && word >> 26 != COP0;
            unfilled &= !enters;
            let owed = end - at - 1;
            // Waits depend only on the fixed opcode and register fields.
            let next = self.word(at + 1).map_or(0, |word| word.bits);
            let call = region::call_on(word, &self.text(at));
            writeln!(
                out,
                "  if ((why = block_word(c, {pc:#x}u, {}, {word:#010x}u, {next:#010x}u, {}, {owed}, {call}))) return why;",
                self.physical_text(at),
                u8::from(enters),
            )
            .unwrap();
            // A line fill can consume the remaining allowance. Finish what
            // still fits in the form that checks time before each word.
            extra -= most(word);
            if (enters || accesses(word)) && (owed != 0 || transfer) {
                writeln!(
                    out,
                    "  if (short_block(c, {extra}, {owed})) goto X{};",
                    at + 1
                )
                .unwrap();
            }
        }
        if transfer {
            writeln!(out, "  by_word = 0; goto T{end};").unwrap();
        } else {
            writeln!(out, "  {}", self.go(self.pc(end), blocks)).unwrap();
        }
    }

    /// One instruction, or a transfer with its slot.
    fn write_one(&self, at: usize, blocks: &BTreeSet<usize>, out: &mut String) {
        let pc = self.pc(at);
        let physical = self.physical_text(at);
        write!(out, "X{at}: ").unwrap();
        let Some(word) = self.word(at) else {
            writeln!(out, "return stop_at(c, {pc:#x}u, INTERPRET);").unwrap();
            return;
        };
        let text = self.text(at);
        match kind(word.bits) {
            Kind::Plain => {
                let bits = word.bits;
                let entry = if bits >> 26 == 0 {
                    64 | bits & 63
                } else {
                    bits >> 26
                };
                writeln!(
                    out,
                    "if ((why = one_{entry:#04x}(c, {text}, {pc:#x}u, {physical}))) return why;"
                )
                .unwrap();
                return;
            }
            // Still a block boundary. Only a synchronized retry may run it.
            Kind::Refused if matches!(word.bits >> 26, 0x1a | 0x1b | 0x2c | 0x2d) => {
                writeln!(out, "return merge_at(c, {text}, {pc:#x}u, {physical});").unwrap();
                return;
            }
            Kind::Refused => {
                writeln!(out, "return refuse_at(c, {pc:#x}u);").unwrap();
                return;
            }
            // Unknown or absent slot. The interpreter owns the pair.
            _ if self.word(at + 1).is_none() => {
                writeln!(out, "return stop_at(c, {pc:#x}u, INTERPRET);").unwrap();
                return;
            }
            _ => {}
        }
        writeln!(out, "by_word = 1;\nT{at}:").unwrap();
        writeln!(
            out,
            "  if ((why = transfer_at(c, {pc:#x}u, {physical}, {text}, {}, by_word))) return why;",
            self.text(at + 1)
        )
        .unwrap();
        // A 32-bit plan address is only a hint for an internal edge. The
        // shared transfer has already set the full 64-bit PC for every exit.
        let after = (kind(word.bits) == Kind::Branch).then_some(pc.wrapping_add(8));
        for target in [self.target(at), after].into_iter().flatten() {
            if self.index(target).is_some() {
                writeln!(
                    out,
                    "  if (c->pc == sx({target:#x}u)) {}",
                    self.go(target, blocks)
                )
                .unwrap();
            }
        }
        writeln!(out, "  return NEXT;").unwrap();
    }
}
