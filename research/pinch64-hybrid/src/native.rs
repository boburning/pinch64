// SPDX-License-Identifier: GPL-3.0-or-later

//! Compile whole functions of a code map ahead of time.
//!
//! The plan names each function's address and words, one line each:
//! `VRAM WORD,WORD,...`, all in hexadecimal. `tools/native_plan.py` makes it
//! from a map and the image that the map's offsets refer to. A loader may
//! change part of some words, which a letter after the word says: `h` for the
//! low 16 bits, `j` for the low 26, `x` if nothing is known of the word.
//!
//! A function becomes one C function with an entry at every word, so the guest
//! can leave it anywhere, for a device access, an exception, an interrupt or
//! another thread, and come back to where it was. All guest state is in the
//! machine whenever it leaves, and a call or return leaves it. See
//! `csrc/native.h` for its two forms of each word.

use crate::RegionFn;
use crate::cache::{self, digest};
use crate::prepare::Installed;
use crate::region::{
    self, CACHE, Kind, LINE, MAX_BLOCK, Region, accesses, branch_target, idles, jump_target, kind,
    most,
};
use std::collections::BTreeSet;
use std::ffi::{CString, c_void};
use std::fmt::Write;
use std::path::Path;
use std::sync::Mutex;

const HEADERS: [(&str, &str); 2] = [
    ("sem.h", include_str!("../csrc/sem.h")),
    ("native.h", include_str!("../csrc/native.h")),
];
const FLAGS: [&str; 8] = [
    "-O1",
    "-march=x86-64-v2",
    "-ffp-contract=off",
    "-fno-math-errno",
    "-fno-strict-aliasing",
    "-fPIC",
    "-shared",
    "-w",
];
/// Words of code per compiler run.
const BATCH_WORDS: usize = 8000;
/// A longer function becomes several, which costs only a way through the
/// dispatcher between them. The compiler's time grows faster than the length.
const LONGEST: usize = 1024;
const EXTENSION: &str = "functions";
/// In the directory of a build: the digest of the plan, then the libraries
/// that it needs. Others can be there from another plan.
const INDEX: &str = "index";

const HALF: u32 = 0xffff;
const TARGET: u32 = 0x03ff_ffff;
const UNKNOWN: u32 = !0;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Word {
    bits: u32,
    /// Bits that may differ in RDRAM.
    free: u32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Function {
    start: u32,
    words: Vec<Word>,
}

impl Function {
    fn from_line(line: &str) -> Option<Self> {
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
                let bits = u32::from_str_radix(digits, 16).ok()?;
                (digits.len() == 8).then_some(Word { bits, free })
            })
            .collect::<Option<Vec<_>>>()?;
        let start = u32::from_str_radix(start, 16).ok()?;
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

    fn to_line(&self) -> String {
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
    /// its slot.
    fn split(self) -> Vec<Self> {
        let mut parts = Vec::new();
        let mut from = 0;
        while from < self.words.len() {
            let mut to = (from + LONGEST).min(self.words.len());
            if to < self.words.len()
                && !matches!(
                    kind(self.words[to - 1].bits),
                    Kind::Plain | Kind::Refused(_)
                )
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

    /// What must be in RDRAM for it to run, with an entry at every word.
    fn region(&self) -> Region {
        Region {
            entry: self.start,
            leaders: (0..self.words.len()).map(|at| self.pc(at)).collect(),
            spans: vec![(
                self.start,
                self.words.iter().map(|word| word.bits).collect(),
            )],
            loose: (0..)
                .zip(&self.words)
                .filter(|(_, word)| word.free != 0)
                .map(|(at, word)| (self.pc(at), word.free))
                .collect(),
        }
    }

    fn pc(&self, at: usize) -> u32 {
        self.start + 4 * at as u32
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
        let physical = self.pc(at) & 0x1fff_ffff;
        format!(
            "({:#010x}u | (live(c, {physical:#x}u) & {free:#x}u))",
            bits & !free
        )
    }

    /// Where a direct transfer at this index goes, if that is known.
    fn target(&self, at: usize) -> Option<u32> {
        let word = self.word(at)?;
        match kind(word.bits) {
            Kind::Branch { .. } => Some(branch_target(self.pc(at), word.bits)),
            Kind::Jump { .. } if word.free == 0 => Some(jump_target(self.pc(at), word.bits)),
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
                Kind::Refused(_) => {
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

    fn write_c(&self, name: &str, out: &mut String) {
        let blocks = self.blocks();
        let start = self.start;
        writeln!(
            out,
            "int {name}(Ctx *c) {{\n  u64 *const r = c->r; int why;"
        )
        .unwrap();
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

    fn fetched(&self, at: usize) -> String {
        let pc = self.pc(at);
        format!("fetched(c, {pc:#x}u, {:#x}u);", pc & 0x1fff_ffff)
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

    /// The transfer at this index only waits for an interrupt.
    fn waits(&self, at: usize) -> bool {
        self.word(at).is_some_and(|word| {
            word.free == 0
                && idles(
                    self.pc(at),
                    word.bits,
                    self.word(at + 1)
                        .filter(|slot| slot.free == 0)
                        .map(|slot| slot.bits),
                )
        })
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
                Kind::Refused(_) => break,
                _ => {
                    transfer = !self.waits(end) && self.slot(end).is_some();
                    break;
                }
            }
        }
        writeln!(out, "L{start}:").unwrap();
        let length = end - start + 2 * usize::from(transfer);
        // A transfer alone has nothing to gain.
        if end == start {
            return;
        }
        let bits: Vec<u32> = self.words[start..start + length]
            .iter()
            .map(|word| word.bits)
            .collect();
        // The most that the words from each on can take beyond an instruction
        // each, line fills apart.
        let mut rest: usize = bits.iter().map(|&word| most(word)).sum();
        writeln!(
            out,
            "  if (UNLIKELY(c->left < {})) goto X{start};",
            length + rest
        )
        .unwrap();
        writeln!(out, "  c->left -= {length};").unwrap();
        for at in start..end {
            let (word, pc) = (self.words[at].bits, self.pc(at));
            writeln!(
                out,
                "  if (UNLIKELY(!{})) {{ c->left += {}; goto X{at}; }}",
                region::call_on(word, &self.text(at), 0),
                length - (at - start)
            )
            .unwrap();
            let enters = at == start || (pc as usize).is_multiple_of(LINE) || word >> 26 == CACHE;
            if enters {
                writeln!(out, "  {}", self.fetched(at)).unwrap();
            }
            if accesses(word) && pc & 0xffc != 0xffc {
                let next = self.word(at + 1).expect("checked above").bits;
                writeln!(out, "  stall(c, waits({word:#010x}u, {next:#010x}u));").unwrap();
            }
            // A line that was filled may have left too little for the rest,
            // which the other form then runs as far as the time goes.
            rest -= most(word);
            let owed = length - (at - start) - 1;
            if (enters || accesses(word)) && owed != 0 {
                writeln!(
                    out,
                    "  if (UNLIKELY(c->left < {rest})) {{ c->left += {owed}; goto X{}; }}",
                    at + 1
                )
                .unwrap();
            }
        }
        if transfer {
            writeln!(out, "  goto T{end};").unwrap();
        } else if blocks.contains(&end) || end == self.words.len() {
            writeln!(out, "  {}", self.go(self.pc(end), blocks)).unwrap();
        } else {
            writeln!(out, "  goto X{end};").unwrap();
        }
    }

    /// One instruction, or a transfer with its slot.
    fn write_one(&self, at: usize, blocks: &BTreeSet<usize>, out: &mut String) {
        let pc = self.pc(at);
        let physical = pc & 0x1fff_ffff;
        write!(out, "X{at}: ").unwrap();
        let leave =
            |why: &str| format!("return stop_at(c, {pc:#x}u, c->left > 0 ? {why} : QUANTUM);");
        let Some(word) = self.word(at) else {
            writeln!(out, "return stop_at(c, {pc:#x}u, INTERPRET);").unwrap();
            return;
        };
        let text = self.text(at);
        let (link, likely) = match kind(word.bits) {
            Kind::Plain => {
                let bits = word.bits;
                let entry = if bits >> 26 == 0 {
                    64 | bits & 63
                } else {
                    bits >> 26
                };
                writeln!(
                    out,
                    "if ((why = one_{entry:#04x}(c, {text}, {pc:#x}u, {physical:#x}u))) return why;"
                )
                .unwrap();
                return;
            }
            Kind::Refused(_) => {
                writeln!(out, "{}", leave("STEP")).unwrap();
                return;
            }
            _ if self.waits(at) => {
                writeln!(out, "{}", leave("IDLE")).unwrap();
                return;
            }
            // The map cuts the slot off.
            _ if self.word(at + 1).is_none() => {
                writeln!(out, "return stop_at(c, {pc:#x}u, INTERPRET);").unwrap();
                return;
            }
            Kind::Branch { likely, .. } => (false, likely),
            Kind::Jump { link } | Kind::Register { link } => (link, false),
        };
        writeln!(
            out,
            "if (UNLIKELY(c->left <= 0)) return stop_at(c, {pc:#x}u, QUANTUM);"
        )
        .unwrap();
        if word.bits >> 26 == 0x11 {
            // A block comes here too, with the time of both words taken.
            writeln!(
                out,
                "  if (UNLIKELY(!c->cop1)) return stop_at(c, {pc:#x}u, STEP);"
            )
            .unwrap();
        }
        let slot = self.slot(at);
        let taken = 1 + u32::from(slot.is_some());
        writeln!(out, "  c->left -= {taken}; c->stepped += {taken};").unwrap();
        writeln!(out, "T{at}: {{").unwrap();
        if word.bits >> 26 == 0x11 {
            writeln!(
                out,
                "  if (UNLIKELY(!c->cop1)) {{ c->left += {taken}; return stop_at(c, {pc:#x}u, STEP); }}"
            )
            .unwrap();
        }
        let after = pc + 8;
        let known = self.target(at);
        match kind(word.bits) {
            Kind::Branch { .. } => {
                let target = known.expect("a branch");
                writeln!(out, "  const int goes = taken(c, r, {text}, sx({pc:#x}u));").unwrap();
                writeln!(
                    out,
                    "  const u64 to = goes ? sx({target:#x}u) : sx({after:#x}u);"
                )
                .unwrap();
            }
            Kind::Jump { .. } => match known {
                Some(target) => writeln!(out, "  const u64 to = sx({target:#x}u);").unwrap(),
                None => {
                    let high = (pc + 4) & 0xf000_0000;
                    writeln!(
                        out,
                        "  const u64 to = sx({high:#x}u | ({text} & {TARGET:#x}u) << 2);"
                    )
                    .unwrap();
                    if self.words[at + 1] == (Word { bits: 0, free: 0 }) && !link {
                        writeln!(
                            out,
                            "  if (to == sx({pc:#x}u)) {{ c->left += {taken}; return stop_at(c, {pc:#x}u, IDLE); }}"
                        )
                        .unwrap();
                    }
                }
            },
            _ => writeln!(out, "  const u64 to = r[{}];", word.bits >> 21 & 31).unwrap(),
        }
        if link {
            let register = if word.bits >> 26 == 3 {
                31
            } else {
                word.bits >> 11 & 31
            };
            if register != 0 {
                writeln!(out, "  r[{register}] = sx({after:#x}u);").unwrap();
            }
        }
        writeln!(out, "  {}", self.fetched(at)).unwrap();
        if likely {
            writeln!(
                out,
                "  if (!goes) {{ c->left += {}; {} }}",
                taken - 1,
                self.go(after, blocks)
            )
            .unwrap();
        }
        let Some(slot) = slot else {
            writeln!(out, "  return leave_slot(c, {:#x}u, to);\n}}", pc + 4).unwrap();
            return;
        };
        // A slot runs as the interpreter would. Its store can retire this
        // very function.
        writeln!(
            out,
            "  if (UNLIKELY(!{})) {{ c->left += 1; return leave_slot(c, {:#x}u, to); }}",
            region::call_on(slot.bits, &self.text(at + 1), 1),
            pc + 4
        )
        .unwrap();
        writeln!(out, "  {}", self.fetched(at + 1)).unwrap();
        if slot.bits >> 26 >= 0x28 {
            writeln!(
                out,
                "  if (UNLIKELY(c->stale)) {{ c->pc = to; return NEXT; }}"
            )
            .unwrap();
        }
        match (kind(word.bits), known) {
            (Kind::Branch { .. }, Some(target)) => {
                if !likely {
                    writeln!(out, "  if (!goes) {}", self.go(after, blocks)).unwrap();
                }
                writeln!(out, "  {}\n}}", self.go(target, blocks)).unwrap();
            }
            (_, Some(target)) => writeln!(out, "  {}\n}}", self.go(target, blocks)).unwrap(),
            _ => writeln!(out, "  c->pc = to; return NEXT;\n}}").unwrap(),
        }
    }
}

/// What [`build`] made.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Built {
    pub functions: usize,
    pub words: usize,
    /// Functions outside KSEG0, which the interpreter runs.
    pub mapped_memory: usize,
    pub libraries: usize,
}

/// Compile every function of `plan` into the directory `into`, with `jobs`
/// compilers at once. What is there from the same plan is used again.
pub fn build(plan: &str, into: &Path, jobs: usize) -> Result<Built, String> {
    let mut functions = Vec::new();
    let mut built = Built::default();
    for (index, line) in plan.lines().enumerate() {
        let function =
            Function::from_line(line).ok_or_else(|| format!("line {} of the plan", index + 1))?;
        let end = u64::from(function.start) + 4 * function.words.len() as u64;
        if function.start >> 29 != 4 || end > 0xa000_0000 {
            built.mapped_memory += 1;
            continue;
        }
        built.functions += 1;
        built.words += function.words.len();
        functions.extend(
            function
                .split()
                .into_iter()
                .map(|part| (part.to_line(), part)),
        );
    }
    let mut batches: Vec<(usize, Vec<(String, Function)>)> = Vec::new();
    for (line, function) in functions {
        match batches.last_mut() {
            Some((words, batch)) if *words + function.words.len() <= BATCH_WORDS => {
                *words += function.words.len();
                batch.push((line, function));
            }
            _ => batches.push((function.words.len(), vec![(line, function)])),
        }
    }
    built.libraries = batches.len();
    let into = &into.join(version().trim_end());
    std::fs::create_dir_all(into).map_err(|error| format!("{}: {error}", into.display()))?;
    for (name, text) in HEADERS {
        std::fs::write(into.join(name), text).map_err(|error| format!("{name}: {error}"))?;
    }
    let version = version();
    let _ = std::fs::remove_file(into.join(INDEX));
    let waiting = Mutex::new(batches);
    let (failed, stems) = (Mutex::new(0), Mutex::new(Vec::new()));
    std::thread::scope(|scope| {
        for _ in 0..jobs.max(1) {
            scope.spawn(|| {
                loop {
                    let Some((_, batch)) = waiting.lock().expect("no panic").pop() else {
                        return;
                    };
                    match compile(into, &version, &batch) {
                        Some(stem) => stems.lock().expect("no panic").push(stem),
                        None => *failed.lock().expect("no panic") += 1,
                    }
                }
            });
        }
    });
    match failed.into_inner().expect("no panic") {
        0 => {
            let mut stems = stems.into_inner().expect("no panic");
            stems.sort_unstable();
            let index = format!("{:016x}\n{}\n", digest(plan.as_bytes()), stems.join("\n"));
            std::fs::write(into.join(INDEX), index).map_err(|error| error.to_string())?;
            Ok(built)
        }
        failed => Err(format!("{failed} libraries were not compiled")),
    }
}

/// The first line of a manifest: what else the code depends on.
fn version() -> String {
    let mut text = FLAGS.join(" ");
    for (_, header) in HEADERS {
        text.push_str(header);
    }
    text.push_str(include_str!("native.rs"));
    text.push_str(include_str!("region.rs"));
    format!("{:016x}\n", digest(text.as_bytes()))
}

/// Returns the name of the library.
fn compile(into: &Path, version: &str, batch: &[(String, Function)]) -> Option<String> {
    let mut manifest = version.to_owned();
    let mut source = String::from("#include \"native.h\"\n");
    for (index, (line, function)) in batch.iter().enumerate() {
        manifest.push_str(line);
        manifest.push('\n');
        function.write_c(&format!("F{index}"), &mut source);
    }
    let name = format!("{:016x}", digest(manifest.as_bytes()));
    let made = cache::open(&into.join(&name), EXTENSION).is_some()
        || cache::compile(into, &manifest, EXTENSION, &source, "c", &FLAGS).is_some();
    made.then_some(name)
}

/// The functions in the libraries that this build of the crate compiled into
/// the directory `from`.
///
/// # Panics
///
/// Panics if there are none, if one is missing or if another build made one,
/// so that a run does not pass for compiled when it is not.
pub(crate) fn load(from: &Path) -> (String, Vec<Installed>) {
    let version = version();
    let mut functions = Vec::new();
    let from = &from.join(version.trim_end());
    let index = std::fs::read_to_string(from.join(INDEX)).unwrap_or_else(|error| {
        panic!("this build compiled nothing in {}: {error}", from.display())
    });
    let (plan, stems) = index.split_once('\n').expect("as written");
    for name in stems.lines() {
        let stem = from.join(name);
        let (manifest, library) = cache::open(&stem, EXTENSION)
            .unwrap_or_else(|| panic!("{} is damaged", stem.display()));
        let lines = manifest
            .strip_prefix(&version)
            .unwrap_or_else(|| panic!("another build compiled {}", stem.display()));
        for (index, line) in lines.lines().enumerate() {
            let name = CString::new(format!("F{index}")).expect("no NUL");
            let run = library.symbol(&name).expect("one for each line");
            let function = Function::from_line(line).expect("as written");
            functions.push(Installed {
                region: function.region(),
                // SAFETY: `write_c` gives each `F` symbol this signature.
                run: unsafe { std::mem::transmute::<*mut c_void, RegionFn>(run) },
            });
        }
    }
    assert!(
        !functions.is_empty(),
        "{} has no compiled functions",
        from.display()
    );
    (plan.to_owned(), functions)
}
