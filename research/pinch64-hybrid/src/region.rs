// SPDX-License-Identifier: GPL-3.0-or-later

//! Find a region of code from one entry in live RDRAM and write it as C.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

/// Bytes in an instruction cache line.
pub(crate) const LINE: usize = pinch64_core::flat::FETCH_LINE;

/// The C statement for a completed instruction in KSEG0.
fn fetched(pc: u32) -> String {
    format!("fetched(c, {pc:#x}u, {:#x}u);", pc & 0x1fff_ffff)
}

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
            0x00 | 0x05 => 5,
            0x01 => 17,
            0x15 => 10,
            0x19 => 44,
            _ => 0,
        },
        _ if accesses(word) => 1,
        _ => 0,
    }
}

const MAX_WORDS: usize = 2048;
pub(crate) const MAX_BLOCK: usize = 64;
const JUMP_REACH: u32 = 0x2000;

/// Code reachable from `entry` by direct control flow, and its words.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Region {
    pub entry: u32,
    /// KSEG0 addresses at which this region can be entered.
    pub leaders: Vec<u32>,
    /// Contiguous spans of words, by KSEG0 address.
    pub spans: Vec<(u32, Vec<u32>)>,
    /// Words of which the bits in a mask may differ, by KSEG0 address.
    pub loose: Vec<(u32, u32)>,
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

/// The `sem.h` call for a word without control flow.
fn call(word: u32, interpreter: u32) -> String {
    call_on(word, &format!("{word:#010x}u"), interpreter)
}

/// The same with `text` for the word, of which only an immediate may differ.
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

impl Region {
    /// Walk direct control flow from `entry`. `read` returns live words of
    /// KSEG0 RDRAM.
    pub fn discover(entry: u32, read: impl Fn(u32) -> Option<u32>) -> Option<Self> {
        let mut words = BTreeMap::new();
        let mut leaders = BTreeSet::from([entry]);
        let mut pending = vec![entry];
        while let Some(start) = pending.pop() {
            let mut pc = start;
            while words.len() < MAX_WORDS && !words.contains_key(&pc) {
                let Some(word) = read(pc) else { break };
                words.insert(pc, word);
                let mut lead = |target: u32, pending: &mut Vec<u32>| {
                    leaders.insert(target);
                    pending.push(target);
                };
                let slot = read(pc.wrapping_add(4));
                let after = pc.wrapping_add(8);
                match kind(word) {
                    Kind::Plain => {
                        pc += 4;
                        continue;
                    }
                    Kind::Refused(false) => break,
                    Kind::Refused(true) => {
                        lead(pc.wrapping_add(4), &mut pending);
                        break;
                    }
                    _ if idles(pc, word, slot) => break,
                    transfer => {
                        let Some(slot) = slot else { break };
                        words.insert(pc.wrapping_add(4), slot);
                        match transfer {
                            Kind::Branch { always, .. } => {
                                lead(branch_target(pc, word), &mut pending);
                                if !always {
                                    lead(after, &mut pending);
                                }
                            }
                            Kind::Jump { link } => {
                                let target = jump_target(pc, word);
                                if link {
                                    lead(after, &mut pending);
                                } else if target.abs_diff(entry) < JUMP_REACH {
                                    lead(target, &mut pending);
                                }
                            }
                            Kind::Register { link: true } => lead(after, &mut pending),
                            _ => {}
                        }
                        break;
                    }
                }
            }
        }
        // A slot inserted by its branch can also be reached on its own, and
        // the walk can stop short. Keep only leaders whose word was read.
        leaders.retain(|leader| words.contains_key(leader));
        let mut spans: Vec<(u32, Vec<u32>)> = Vec::new();
        for (&pc, &word) in &words {
            match spans.last_mut() {
                Some((start, span)) if *start + 4 * span.len() as u32 == pc => span.push(word),
                _ => spans.push((pc, vec![word])),
            }
        }
        words.contains_key(&entry).then(|| Self {
            entry,
            leaders: leaders.into_iter().collect(),
            spans,
            loose: Vec::new(),
        })
    }

    pub fn word(&self, pc: u32) -> Option<u32> {
        let index = self.spans.partition_point(|(start, _)| *start <= pc);
        let (start, span) = &self.spans[index.checked_sub(1)?];
        span.get(((pc - start) / 4) as usize).copied()
    }

    /// Whether `live` may stand at `pc` in place of `word`.
    pub(crate) fn accepts(&self, pc: u32, word: u32, live: u32) -> bool {
        live == word
            || self
                .loose
                .binary_search_by_key(&pc, |&(at, _)| at)
                .is_ok_and(|index| (live ^ word) & !self.loose[index].1 == 0)
    }

    /// Whether entering `other` could enter this region instead.
    pub fn covers(&self, other: &Self) -> bool {
        self.leaders.binary_search(&other.entry).is_ok()
            && other.spans.iter().all(|(start, words)| {
                words
                    .iter()
                    .zip((*start..).step_by(4))
                    .all(|(&word, pc)| self.word(pc) == Some(word))
            })
    }

    pub fn words(&self) -> usize {
        self.spans.iter().map(|(_, span)| span.len()).sum()
    }

    pub fn write_c(&self, name: &str, out: &mut String) {
        let leaders: BTreeSet<u32> = self.leaders.iter().copied().collect();
        writeln!(out, "int {name}(Ctx *c) {{\n  u64 *const r = c->r;").unwrap();
        writeln!(out, "  switch ((u32)c->pc) {{").unwrap();
        for leader in &leaders {
            writeln!(out, "    case {leader:#x}u: goto L{leader:x};").unwrap();
        }
        writeln!(out, "    default: return INTERPRET;\n  }}").unwrap();
        for &leader in &leaders {
            self.write_block(leader, &leaders, out);
        }
        writeln!(out, "}}").unwrap();
    }

    fn write_block(&self, start: u32, leaders: &BTreeSet<u32>, out: &mut String) {
        let mut body = Vec::new();
        let mut pc = start;
        let transfer = loop {
            let Some(word) = self.word(pc) else {
                break None;
            };
            if !body.is_empty() && (leaders.contains(&pc) || body.len() >= MAX_BLOCK) {
                break None;
            }
            match kind(word) {
                // Its wait depends on a word that the region does not hold.
                Kind::Plain if accesses(word) && self.word(pc.wrapping_add(4)).is_none() => {
                    break None;
                }
                Kind::Plain => body.push((pc, word)),
                Kind::Refused(_) => {
                    body.push((pc, word));
                    break None;
                }
                transfer => {
                    let slot = self.word(pc.wrapping_add(4));
                    if idles(pc, word, slot) {
                        break None;
                    }
                    match slot.filter(|&slot| kind(slot) == Kind::Plain) {
                        Some(slot) => break Some((word, slot, transfer)),
                        None => break None,
                    }
                }
            }
            pc += 4;
        };
        let length = body.len() + if transfer.is_some() { 2 } else { 0 };
        let leave = |pc: u32| format!("{{ c->pc = sx({pc:#x}u); return INTERPRET; }}");
        if length == 0 {
            writeln!(out, "L{start:x}: {}", leave(start)).unwrap();
            return;
        }
        let slot = transfer.map(|(_, slot, _)| slot);
        let words = body.iter().map(|&(_, word)| word).chain(slot);
        writeln!(
            out,
            "L{start:x}: if (UNLIKELY(c->left < {} + {} * c->fill_cost + {} * c->data_fill_cost)) {}",
            length + words.clone().map(most).sum::<usize>(),
            (start as usize % LINE / 4 + length).div_ceil(LINE / 4)
                + words.clone().filter(|word| word >> 26 == CACHE).count(),
            words.filter(|&word| accesses(word)).count(),
            leave(start)
        )
        .unwrap();
        writeln!(out, "  c->left -= {length};").unwrap();
        for (index, (pc, word)) in body.iter().enumerate() {
            let owed = length - index;
            writeln!(
                out,
                "  if (UNLIKELY(!{})) {{ c->left += {owed}; c->pc = sx({pc:#x}u); return INTERPRET; }}",
                call(*word, 0)
            )
            .unwrap();
            // The rest of a line is then held, as only CACHE and a completed
            // instruction of another line take it out.
            if index == 0 || (*pc as usize).is_multiple_of(LINE) || word >> 26 == CACHE {
                writeln!(out, "  {}", fetched(*pc)).unwrap();
            }
            if accesses(*word) && pc & 0xffc != 0xffc {
                let next = self.word(pc + 4).expect("checked above");
                writeln!(out, "  stall(c, waits({word:#010x}u, {next:#010x}u));").unwrap();
            }
        }
        let go = |target: u32| {
            if leaders.contains(&target) {
                format!("goto L{target:x};")
            } else {
                format!("{{ c->pc = sx({target:#x}u); return NEXT; }}")
            }
        };
        let Some((word, slot, transfer)) = transfer else {
            // Falls into the next block, or out of the region.
            if !matches!(
                body.last().map(|(_, word)| kind(*word)),
                Some(Kind::Refused(false))
            ) {
                let next = body.last().map_or(start, |(pc, _)| pc + 4);
                writeln!(out, "  {}", go(next)).unwrap();
            } else {
                writeln!(out, "  __builtin_unreachable();").unwrap();
            }
            return;
        };
        // A slot runs as the interpreter would, so both end a quantum at the
        // same instruction. Its store can retire this very region.
        let run_slot = |target: &str| {
            let stores = slot >> 26 >= 0x28;
            let mut text = format!(
                "if (UNLIKELY(!{})) {{ c->left += 1; c->slot = 1; c->branch_pc = sx({pc:#x}u); c->resume_pc = {target}; c->pc = sx({:#x}u); return STEP; }}",
                call(slot, 1),
                pc + 4
            );
            write!(text, " {}", fetched(pc + 4)).unwrap();
            if stores {
                write!(
                    text,
                    " if (UNLIKELY(c->stale)) {{ c->pc = {target}; return NEXT; }}"
                )
                .unwrap();
            }
            text
        };
        if word >> 26 == 0x11 {
            writeln!(
                out,
                "  if (UNLIKELY(!c->cop1)) {{ c->left += 2; c->pc = sx({pc:#x}u); return INTERPRET; }}"
            )
            .unwrap();
        }
        if body.is_empty() || (pc as usize).is_multiple_of(LINE) {
            writeln!(out, "  {}", fetched(pc)).unwrap();
        }
        match transfer {
            Kind::Branch { likely, .. } => {
                let (target, after) = (branch_target(pc, word), pc + 8);
                writeln!(out, "  if (taken(c, r, {word:#010x}u, sx({pc:#x}u))) {{").unwrap();
                writeln!(out, "    {}", run_slot(&format!("sx({target:#x}u)"))).unwrap();
                writeln!(out, "    {}\n  }}", go(target)).unwrap();
                if likely {
                    writeln!(out, "  c->left += 1;").unwrap();
                } else {
                    writeln!(out, "  {}", run_slot(&format!("sx({after:#x}u)"))).unwrap();
                }
                writeln!(out, "  {}", go(after)).unwrap();
            }
            Kind::Jump { link } => {
                let target = jump_target(pc, word);
                if link {
                    writeln!(out, "  r[31] = sx({:#x}u);", pc + 8).unwrap();
                }
                writeln!(out, "  {}", run_slot(&format!("sx({target:#x}u)"))).unwrap();
                writeln!(out, "  {}", go(target)).unwrap();
            }
            Kind::Register { link } => {
                writeln!(out, "  {{ const u64 t = r[{}];", word >> 21 & 31).unwrap();
                let rd = word >> 11 & 31;
                if link && rd != 0 {
                    writeln!(out, "  r[{rd}] = sx({:#x}u);", pc + 8).unwrap();
                }
                writeln!(out, "  {}", run_slot("t")).unwrap();
                writeln!(out, "  c->pc = t; return NEXT; }}").unwrap();
            }
            Kind::Plain | Kind::Refused(_) => unreachable!("not a transfer"),
        }
    }

    /// One text line for the manifest beside a compiled batch.
    pub fn to_line(&self) -> String {
        let hex = |words: &[u32]| {
            words
                .iter()
                .map(|word| format!("{word:08x}"))
                .collect::<Vec<_>>()
                .join(",")
        };
        let spans = self
            .spans
            .iter()
            .map(|(start, words)| format!("{start:08x}:{}", hex(words)))
            .collect::<Vec<_>>()
            .join(";");
        format!("{:08x} {} {spans}", self.entry, hex(&self.leaders))
    }

    pub fn from_line(line: &str) -> Option<Self> {
        let hex = |text: &str| u32::from_str_radix(text, 16).ok();
        let list = |text: &str| text.split(',').map(hex).collect::<Option<Vec<_>>>();
        let mut fields = line.split(' ');
        let entry = hex(fields.next()?)?;
        let leaders = list(fields.next()?)?;
        let spans = fields
            .next()?
            .split(';')
            .map(|span| {
                let (start, words) = span.split_once(':')?;
                Some((hex(start)?, list(words)?))
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Self {
            entry,
            leaders,
            spans,
            loose: Vec::new(),
        })
    }
}
