// SPDX-License-Identifier: GPL-3.0-or-later

//! Prepared RSP code. One module is one function for the IMEM words that
//! direct control flow reaches from entries seen in use, compiled in this
//! process or, for comparison, as C++ by clang. It runs only while
//! IMEM holds exactly those words, whatever program they belong to.

use crate::cache::{self, digest};
use crate::rsp::{self, RegionFn};
use crate::rsp_blocks::actions;
use crate::{Compiler, Counters, Options};
use pinch64_core::RspProgram;
use pinch64_native::rsp::region::{Block, CompiledRegion, End, Word};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ffi::c_void;
use std::fmt::Write;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;
use std::time::Instant;

const SEMANTICS: &str = include_str!("../csrc/rsp.h");
const FLAGS: [&str; 7] = [
    "-O2",
    "-march=x86-64-v3",
    "-fno-exceptions",
    "-fno-strict-aliasing",
    "-fPIC",
    "-shared",
    "-w",
];
const WORDS: usize = 0x400;
/// The upper 11 bits of a read of a device register, which the core steps
/// if the register's value isn't known.
const MFC0: u32 = 0x200;
/// Longest block, which bounds how much of a run's end is interpreted.
const MAX_BLOCK: usize = 16;
/// Unprepared visits to an entry before it is prepared.
const LEARN_AFTER: u16 = 16;
/// Modules asked for in one run, and modules recalled from earlier ones,
/// after which there are no more.
const MAX_MODULES: usize = 512;
/// IMEM contents whose entry tables are kept, most recent first. Programs
/// differ in what earlier ones left behind, so there is no natural end.
const MAX_IMAGES: usize = 64;

#[derive(Clone, Copy, Eq, PartialEq)]
enum Kind {
    Plain,
    Branch,
    Jump,
    Register,
    Refused,
}

/// `rsp_kind` in `csrc/rsp.h`.
fn kind(word: u32) -> Kind {
    let (op, rt, function) = (word >> 26, word >> 16 & 31, word & 63);
    match op {
        0 if function == 8 && word & 0x001f_ffc0 == 0 => Kind::Register,
        0 if function == 9 && word & 0x001f_07c0 == 0 => Kind::Register,
        0 if matches!(function, 8 | 9 | 13) => Kind::Refused,
        1 if rt & !0x11 != 0 => Kind::Refused,
        1 | 4 | 5 => Kind::Branch,
        2 | 3 => Kind::Jump,
        6 | 7 if rt != 0 => Kind::Refused,
        6 | 7 => Kind::Branch,
        _ => Kind::Plain,
    }
}

fn step(pc: u16) -> u16 {
    (pc + 4) & 0xffc
}

fn target(pc: u16, word: u32) -> u16 {
    match kind(word) {
        Kind::Jump => (word << 2) as u16 & 0xffc,
        _ => step(pc).wrapping_add((word as u16) << 2) & 0xffc,
    }
}

/// The words that a module was made from, and where it can be entered.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct Module {
    entries: BTreeSet<u16>,
    words: BTreeMap<u16, u32>,
}

type Imem = [u8; 4 * WORDS];

fn word(imem: &Imem, pc: u16) -> u32 {
    let at = usize::from(pc);
    u32::from_be_bytes(imem[at..at + 4].try_into().expect("four bytes"))
}

impl Module {
    /// What `entries` reach, with the start of every block.
    fn discover(imem: &Imem, entries: BTreeSet<u16>) -> (Self, BTreeSet<u16>) {
        let mut leaders = entries.clone();
        let mut words = BTreeMap::new();
        let mut open: Vec<u16> = entries.iter().copied().collect();
        while let Some(mut pc) = open.pop() {
            loop {
                let here = word(imem, pc);
                words.insert(pc, here);
                let kind = kind(here);
                if kind == Kind::Refused {
                    break;
                }
                if kind == Kind::Plain {
                    let may_step = here >> 21 == MFC0 || actions(here, pc).is_none();
                    pc = step(pc);
                    if leaders.contains(&pc) {
                        break;
                    }
                    if may_step {
                        // After the core's step, the next run starts here.
                        leaders.insert(pc);
                    }
                    continue;
                }
                // The slot belongs to this block, and may start another.
                let slot = step(pc);
                words.insert(slot, word(imem, slot));
                let links = here >> 26 == 3 || here >> 26 == 1 && here >> 20 & 1 != 0;
                let returns =
                    kind == Kind::Branch || links || kind == Kind::Register && here & 63 == 9;
                let next = [
                    (kind != Kind::Register).then(|| target(pc, here)),
                    returns.then(|| step(slot)),
                ];
                for leader in next.into_iter().flatten() {
                    if leaders.insert(leader) {
                        open.push(leader);
                    }
                }
                break;
            }
        }
        (Self { entries, words }, leaders)
    }

    /// The start of every block, for a module that came without them. `None`
    /// if the module is not one that `discover` returns.
    fn leaders(&self) -> Option<BTreeSet<u16>> {
        let mut imem = [0; 4 * WORDS];
        for (&pc, word) in &self.words {
            imem.get_mut(usize::from(pc)..usize::from(pc) + 4)?
                .copy_from_slice(&word.to_be_bytes());
        }
        let (whole, leaders) = Self::discover(&imem, self.entries.clone());
        (whole == *self).then_some(leaders)
    }

    /// The plain words from `leader` up to the next block or transfer, that
    /// transfer, and the PC after the plain words.
    fn run(&self, leader: u16, leaders: &BTreeSet<u16>) -> (Vec<(u16, u32)>, Option<u32>, u16) {
        let mut plain = Vec::new();
        let mut pc = leader;
        loop {
            if plain.len() == MAX_BLOCK || pc != leader && leaders.contains(&pc) {
                return (plain, None, pc);
            }
            let here = self.words[&pc];
            if kind(here) != Kind::Plain {
                return (plain, Some(here), pc);
            }
            plain.push((pc, here));
            pc = step(pc);
        }
    }

    fn blocks(&self, leaders: &BTreeSet<u16>) -> BTreeMap<u16, Block> {
        let mut blocks = BTreeMap::new();
        // Splitting a long block adds a leader, which then gets a block too.
        let mut open: Vec<u16> = leaders.iter().copied().collect();
        while let Some(leader) = open.pop() {
            if blocks.contains_key(&leader) {
                continue;
            }
            let block = self.block(leader, leaders);
            if let End::Goto(next) = block.end {
                open.push(next);
            }
            blocks.insert(leader, block);
        }
        blocks
    }

    fn block(&self, leader: u16, leaders: &BTreeSet<u16>) -> Block {
        let (plain, transfer, after) = self.run(leader, leaders);
        let mut words = Vec::new();
        let finish = |words: Vec<Word>, end| Block {
            count: words.len() as u32,
            words,
            end,
            open_slot: None,
        };
        for (pc, here) in plain {
            let Some(actions) = actions(here, pc) else {
                return finish(words, End::Leave(pc));
            };
            words.push(Word { pc, actions });
        }
        let Some(here) = transfer else {
            return finish(words, End::Goto(after));
        };
        // A transfer whose slot is another transfer is left to the core.
        let slot_pc = step(after);
        let slot = self.words.get(&slot_pc).copied();
        let slot = slot.filter(|&slot| kind(here) != Kind::Refused && kind(slot) == Kind::Plain);
        let (Some(slot), Some(own)) = (slot, actions(here, after)) else {
            return finish(words, End::Leave(after));
        };
        words.push(Word {
            pc: after,
            actions: own,
        });
        let slot = actions(slot, slot_pc);
        let open_slot = slot.is_none().then_some(slot_pc);
        words.extend(slot.map(|actions| Word {
            pc: slot_pc,
            actions,
        }));
        let end = match kind(here) {
            Kind::Branch => End::Branch {
                taken: target(after, here),
                otherwise: step(slot_pc),
            },
            Kind::Jump => End::Jump(target(after, here)),
            _ => End::Register,
        };
        Block {
            open_slot,
            ..finish(words, end)
        }
    }

    fn write(&self, leaders: &BTreeSet<u16>) -> String {
        let mut out = String::from(
            "#include \"rsp.h\"\n\
             extern \"C\" int R(RspCtx *__restrict c, u8 *__restrict m, u32 *__restrict r, \
             Vu *__restrict v, Vu *__restrict acc) {\n  \
             s64 left = c->left;\n  u32 pc = c->pc;\n  int why;\n  switch (pc) {\n",
        );
        for entry in &self.entries {
            writeln!(out, "  case {entry:#x}: goto L{entry:x};").unwrap();
        }
        out.push_str("  default: __builtin_unreachable();\n  }\n");
        // Splitting a long block adds a leader, which is then written too.
        let mut open: Vec<u16> = leaders.iter().rev().copied().collect();
        let mut written = BTreeSet::new();
        while let Some(leader) = open.pop() {
            if written.insert(leader) {
                self.write_block(leader, leaders, &mut open, &mut out);
            }
        }
        out.push_str("out:\n  c->left = left;\n  c->pc = pc;\n  return why;\n}\n");
        out
    }

    fn write_block(
        &self,
        leader: u16,
        leaders: &BTreeSet<u16>,
        open: &mut Vec<u16>,
        out: &mut String,
    ) {
        let (plain, transfer, pc) = self.run(leader, leaders);
        let transfer = transfer.map(|here| (pc, here));
        // A transfer whose slot is another transfer is left to the core.
        let slot = transfer
            .filter(|(_, here)| kind(*here) != Kind::Refused)
            .map(|(at, _)| (step(at), self.words[&step(at)]))
            .filter(|(_, slot)| kind(*slot) == Kind::Plain);
        let count = plain.len() + if slot.is_some() { 2 } else { 0 };
        writeln!(out, "L{leader:x}:").unwrap();
        if count == 0 {
            writeln!(out, "  pc = {leader:#x}; why = RSP_STEP; goto out;").unwrap();
            return;
        }
        writeln!(
            out,
            "  if (UNLIKELY(left < {count})) {{ pc = {leader:#x}; why = RSP_INTERPRET; goto out; }}\n  left -= {count};"
        )
        .unwrap();
        for (done, (at, here)) in plain.iter().enumerate() {
            writeln!(
                out,
                "  if (UNLIKELY(!rsp_op<{here:#010x}u>(RSP_ARGS))) {{ left += {}; pc = {at:#x}; why = RSP_STEP; goto out; }}",
                count - done
            )
            .unwrap();
        }
        let Some((at, here)) = transfer else {
            open.push(pc);
            writeln!(out, "  goto L{pc:x};").unwrap();
            return;
        };
        let Some((slot_pc, slot)) = slot else {
            writeln!(out, "  pc = {at:#x}; why = RSP_STEP; goto out;").unwrap();
            return;
        };
        let run_slot = |taken: u32, target: &str| {
            format!(
                "if (UNLIKELY(!rsp_op<{slot:#010x}u>(RSP_ARGS))) {{ left += 1; c->slot = 1; c->taken = {taken}; c->resume = {target}; pc = {slot_pc:#x}; why = RSP_STEP; goto out; }}"
            )
        };
        let link = (at + 8) & 0xffc;
        match kind(here) {
            Kind::Branch => {
                let (to, after) = (target(at, here), step(slot_pc));
                writeln!(
                    out,
                    "  if (rsp_taken(RSP_ARGS, {here:#010x}u, {at:#x})) {{\n    {}\n    goto L{to:x};\n  }}\n  {}\n  goto L{after:x};",
                    run_slot(1, &format!("{to:#x}")),
                    run_slot(0, &format!("{after:#x}")),
                )
                .unwrap();
            }
            Kind::Jump => {
                let to = target(at, here);
                if here >> 26 == 3 {
                    writeln!(out, "  r[31] = {link:#x};").unwrap();
                }
                writeln!(
                    out,
                    "  {}\n  goto L{to:x};",
                    run_slot(1, &format!("{to:#x}"))
                )
                .unwrap();
            }
            Kind::Register => {
                writeln!(out, "  {{ const u32 t = r[{}] & PC_MASK;", here >> 21 & 31).unwrap();
                let rd = here >> 11 & 31;
                if here & 63 == 9 && rd != 0 {
                    writeln!(out, "  r[{rd}] = {link:#x};").unwrap();
                }
                writeln!(
                    out,
                    "  {}\n  pc = t; why = RSP_NEXT; goto out; }}",
                    run_slot(1, "t")
                )
                .unwrap();
            }
            Kind::Plain | Kind::Refused => unreachable!("not a transfer with a slot"),
        }
    }

    fn to_text(&self) -> String {
        let mut text = String::new();
        for entry in &self.entries {
            writeln!(text, "{entry:x}").unwrap();
        }
        for (pc, word) in &self.words {
            writeln!(text, "{pc:x} {word:08x}").unwrap();
        }
        text
    }

    fn from_text(text: &str) -> Option<Self> {
        let hex = |text| u32::from_str_radix(text, 16).ok();
        let pc = |text| hex(text).filter(|pc| pc & !0xffc == 0).map(|pc| pc as u16);
        let mut module = Self::default();
        for line in text.lines() {
            match line.split_once(' ') {
                Some((at, word)) => {
                    module.words.insert(pc(at)?, hex(word)?);
                }
                None => {
                    module.entries.insert(pc(line)?);
                }
            }
        }
        Some(module)
    }
}

struct Prepared {
    module: Module,
    /// The module's words again, quick to compare.
    words: Vec<(u16, u32)>,
    /// Where entering it gets anywhere. The core runs the first word of the
    /// module's other entries.
    entries: Vec<u16>,
    run: RegionFn,
    /// What `run` lives in, unless that stays loaded.
    _code: Option<CompiledRegion>,
}

impl Prepared {
    fn new(module: Module, run: RegionFn, code: Option<CompiledRegion>) -> Self {
        let words = module.words.iter().map(|(&pc, &word)| (pc, word)).collect();
        let entries = module.entries.iter().copied();
        let entries = entries
            .filter(|&pc| actions(module.words[&pc], pc).is_some())
            .collect();
        Self {
            module,
            words,
            entries,
            run,
            _code: code,
        }
    }

    fn matches(&self, imem: &Imem) -> bool {
        self.words
            .iter()
            .all(|&(pc, expected)| word(imem, pc) == expected)
    }
}

// SAFETY: a module function has no state of its own.
unsafe impl Send for Prepared {}

/// Load the module at `stem`.
fn load(stem: &Path) -> Option<Prepared> {
    let (manifest, library) = cache::open(stem, "rsp")?;
    let run = library.symbol(c"R")?;
    // SAFETY: `write` gives `R` this signature.
    let run = unsafe { std::mem::transmute::<*mut c_void, RegionFn>(run) };
    Some(Prepared::new(Module::from_text(&manifest)?, run, None))
}

fn compile_with_clang(
    directory: &Path,
    module: &Module,
    leaders: &BTreeSet<u16>,
) -> Option<Prepared> {
    load(&cache::compile(
        directory,
        &module.to_text(),
        "rsp",
        &module.write(leaders),
        "cpp",
        &FLAGS,
    )?)
}

fn compile_here(module: &Module, leaders: &BTreeSet<u16>) -> Option<Prepared> {
    let entries: Vec<u16> = module.entries.iter().copied().collect();
    let code =
        CompiledRegion::compile(&entries, &module.blocks(leaders), rsp::LAYOUT, rsp::word).ok()?;
    // SAFETY: a compiled region has this signature.
    let run = unsafe { std::mem::transmute::<*const u8, RegionFn>(code.address()) };
    Some(Prepared::new(module.clone(), run, Some(code)))
}

/// Keep the words of a module, from which a later run compiles it again.
/// The file is named after its content and appears whole. Losing it only
/// costs learning the module again.
fn remember(directory: &Path, module: &Module) {
    let text = module.to_text();
    let path = directory.join(format!("{:016x}.rsp", digest(text.as_bytes())));
    let unfinished = path.with_extension(format!("{}.tmp", std::process::id()));
    if std::fs::write(&unfinished, text).is_ok() {
        let _ = std::fs::rename(&unfinished, &path);
    }
}

fn recall(path: &Path) -> Option<(Module, BTreeSet<u16>)> {
    let text = std::fs::read_to_string(path).ok()?;
    if path.file_stem()?.to_str()? != format!("{:016x}", digest(text.as_bytes())) {
        return None;
    }
    let module = Module::from_text(&text)?;
    let leaders = module.leaders()?;
    Some((module, leaders))
}

struct Request {
    module: Module,
    leaders: BTreeSet<u16>,
    /// From an earlier run.
    recalled: bool,
}

struct Response {
    prepared: Option<Prepared>,
    recalled: bool,
    cpu_ns: u64,
}

fn answer(compiler: Compiler, directory: &Path, request: Request) -> Response {
    let begin = thread_cpu_ns();
    let Request {
        module,
        leaders,
        recalled,
    } = request;
    let compile = || match compiler {
        Compiler::Clang => compile_with_clang(directory, &module, &leaders),
        Compiler::Cranelift => {
            let prepared = compile_here(&module, &leaders)?;
            if !recalled {
                remember(directory, &module);
            }
            Some(prepared)
        }
    };
    // Without this code the interpreter goes on.
    let prepared = catch_unwind(AssertUnwindSafe(compile)).ok().flatten();
    Response {
        prepared,
        recalled,
        cpu_ns: thread_cpu_ns() - begin,
    }
}

/// CPU time of this thread, without that of a compiler process.
fn thread_cpu_ns() -> u64 {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: the pointer is to a live `timespec`.
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &raw mut time) };
    time.tv_sec as u64 * 1_000_000_000 + time.tv_nsec as u64
}

/// Entry table values besides a function: ask `find`, none until new code
/// arrives, and none while `find` counts the transfers here.
const UNKNOWN: usize = 0;
const NONE: usize = 1;
const COUNTED: usize = 2;

struct Image {
    hash: u64,
    imem: Box<Imem>,
    table: Box<[usize; WORDS]>,
    /// Transfers to an entry without code.
    heat: Box<[u16; WORDS]>,
}

/// Distinguishes IMEM contents before they are compared.
fn hash(imem: &[u8]) -> u64 {
    let mut lanes = [0u64; 4];
    for block in imem.as_chunks::<32>().0 {
        for (lane, word) in lanes.iter_mut().zip(block.as_chunks::<8>().0) {
            *lane = (*lane ^ u64::from_ne_bytes(*word)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
            *lane ^= *lane >> 29;
        }
    }
    lanes
        .into_iter()
        .fold(0, |sum, lane| sum.rotate_left(17).wrapping_mul(31) ^ lane)
}

pub(crate) struct RspCode {
    requests: Option<Sender<Request>>,
    results: Receiver<Response>,
    worker: Option<JoinHandle<()>>,
    in_flight: usize,
    /// `PINCH64_HYBRID_PACED`: code arrives when a player at full speed would
    /// have it, if its worker took this many percent of the CPU time here.
    paced: Option<i64>,
    /// With `paced`, when that worker is free, and what it has finished.
    worker_free: i64,
    asked: std::collections::VecDeque<i64>,
    arriving: std::collections::VecDeque<(i64, Response)>,
    compiler: Compiler,
    modules: Vec<Prepared>,
    /// The modules that can be entered at each word, oldest first.
    by_entry: Box<[Vec<u16>; WORDS]>,
    /// The current one first.
    images: Vec<Image>,
    generation: Option<u64>,
    known: HashSet<u64>,
    fixed: bool,
    withhold: Option<u64>,
    counters: Counters,
    /// What modules were made from, until the machine asks.
    learned: Vec<RspProgram>,
}

impl RspCode {
    /// Keep code in `directory`, which holds that of earlier runs.
    pub(crate) fn new(root: &Path, options: &Options) -> Self {
        let compiler = options.compiler;
        let version = digest(
            format!(
                "{SEMANTICS}{}{}",
                include_str!("rsp_code.rs"),
                FLAGS.join(" ")
            )
            .as_bytes(),
        );
        let directory: PathBuf = match compiler {
            Compiler::Clang => root.join(format!("rsp-{version:016x}")),
            // Only guest words, which no change to a compiler outdates.
            Compiler::Cranelift => root.join("rsp-words"),
        };
        std::fs::create_dir_all(&directory).expect("a writable preparation directory");
        if compiler == Compiler::Clang {
            std::fs::write(directory.join("rsp.h"), SEMANTICS).expect("write rsp.h");
        }
        let stems = cache::stems(&directory, "rsp");
        let (requests, incoming) = channel::<Request>();
        let (outgoing, results) = channel();
        let worker = std::thread::Builder::new()
            .name("hybrid-prepare".into())
            .spawn(move || {
                for request in incoming {
                    let before = crate::clock_ns(libc::CLOCK_THREAD_CPUTIME_ID);
                    let response = answer(compiler, &directory, request);
                    let spent = crate::clock_ns(libc::CLOCK_THREAD_CPUTIME_ID) - before;
                    PREPARED_NS.fetch_add(spent as u64, std::sync::atomic::Ordering::Relaxed);
                    if outgoing.send(response).is_err() {
                        return;
                    }
                }
            })
            .expect("start the preparation thread");
        let mut code = Self {
            requests: Some(requests),
            results,
            worker: Some(worker),
            in_flight: 0,
            paced: crate::setting("PINCH64_HYBRID_PACED").map(|percent: u64| percent as i64),
            worker_free: 0,
            asked: std::collections::VecDeque::new(),
            arriving: std::collections::VecDeque::new(),
            compiler,
            modules: Vec::new(),
            by_entry: Box::new([const { Vec::new() }; WORDS]),
            images: Vec::new(),
            generation: None,
            known: HashSet::new(),
            fixed: options.fixed,
            withhold: options.withhold,
            counters: Counters::default(),
            learned: Vec::new(),
        };
        match compiler {
            Compiler::Clang => {
                for prepared in stems.iter().filter_map(|stem| load(stem)) {
                    if code.admit(&prepared.module) {
                        code.install(prepared);
                        code.counters.rsp_from_cache += 1;
                    }
                }
            }
            Compiler::Cranelift => {
                let recalled = stems
                    .iter()
                    .filter_map(|stem| recall(&stem.with_extension("rsp")));
                let mut recalled: Vec<_> = recalled.collect();
                // Later ones are preferred, so end with those that hold most.
                recalled.sort_by_key(|(module, _)| module.words.len());
                for (module, leaders) in recalled.into_iter().rev().take(MAX_MODULES).rev() {
                    if code.admit(&module) {
                        code.send(module, leaders, true);
                    }
                }
                if code.fixed {
                    code.finish();
                }
            }
        }
        code
    }

    fn admit(&mut self, module: &Module) -> bool {
        let digest = digest(module.to_text().as_bytes());
        self.known.insert(digest)
            && !self
                .withhold
                .is_some_and(|one_in| digest.is_multiple_of(one_in))
    }

    fn send(&mut self, module: Module, leaders: BTreeSet<u16>, recalled: bool) {
        self.learned.push(RspProgram {
            words: module.words.clone(),
            starts: leaders.clone(),
        });
        self.requests
            .as_ref()
            .expect("open until drop")
            .send(Request {
                module,
                leaders,
                recalled,
            })
            .expect("the worker is running");
        self.in_flight += 1;
        if self.paced.is_some() {
            self.asked.push_back(crate::paced_ns());
        }
    }

    pub(crate) fn learned(&mut self) -> Vec<RspProgram> {
        std::mem::take(&mut self.learned)
    }

    /// The next response that has arrived.
    fn arrived(&mut self) -> Option<Response> {
        let Some(percent) = self.paced else {
            return self.results.try_recv().ok();
        };
        while let Some(asked) = self.asked.pop_front() {
            let response = self.results.recv().expect("the worker is running");
            self.worker_free = self.worker_free.max(asked) + response.cpu_ns as i64 * percent / 100;
            self.arriving.push_back((self.worker_free, response));
        }
        let ready = self.arriving.front()?.0;
        (crate::paced_ns() >= ready).then(|| self.arriving.pop_front().expect("seen above").1)
    }

    /// The entry table for the IMEM contents that `generation` names.
    pub(crate) fn select(&mut self, generation: u64, memory: &[u8; 0x2000]) -> *mut usize {
        // A program may stay in IMEM for good, so don't wait for a change.
        if self.in_flight != 0
            && let Some(response) = self.arrived()
        {
            preparing(|| self.receive(response));
        }
        if self.generation != Some(generation) {
            looking(|| self.show(&memory[0x1000..]));
            self.generation = Some(generation);
        }
        self.images[0].table.as_mut_ptr()
    }

    /// Bring the image with these contents to the front.
    fn show(&mut self, imem: &[u8]) {
        let hash = hash(imem);
        let found = self
            .images
            .iter()
            .position(|image| image.hash == hash && image.imem[..] == *imem)
            .unwrap_or_else(|| {
                self.images.truncate(MAX_IMAGES - 1);
                self.images.push(Image {
                    hash,
                    imem: Box::new(imem.try_into().expect("4 KiB")),
                    table: Box::new([UNKNOWN; WORDS]),
                    heat: Box::new([0; WORDS]),
                });
                self.images.len() - 1
            });
        // Images recur in short cycles, so keep recent ones in front.
        self.images[..=found].rotate_right(1);
    }

    fn install(&mut self, prepared: Prepared) {
        for entry in &prepared.entries {
            self.by_entry[usize::from(*entry) / 4].push(self.modules.len() as u16);
        }
        self.modules.push(prepared);
    }

    fn receive(&mut self, response: Response) {
        self.in_flight -= 1;
        self.counters.rsp_compile_ns += response.cpu_ns;
        match response.prepared {
            Some(prepared) => {
                self.counters.rsp_from_cache += u64::from(response.recalled);
                for image in &mut self.images {
                    if prepared.matches(&image.imem) {
                        for &entry in &prepared.entries {
                            let code = &mut image.table[usize::from(entry) / 4];
                            // The new one joins those in use when it was made.
                            if *code <= COUNTED || self.compiler == Compiler::Cranelift {
                                *code = prepared.run as usize;
                            }
                        }
                    }
                }
                self.install(prepared);
            }
            None => self.counters.compile_failures += 1,
        }
    }

    /// The table's value for an entry that it leaves open. To `learn` is to
    /// prepare the entry once it has been asked for often.
    fn find(&mut self, pc: u32, learn: bool) -> usize {
        let index = pc as usize / 4;
        if self.images[0].table[index] == UNKNOWN {
            let value = looking(|| {
                self.module_at(&self.images[0].imem, pc as u16)
                    .map_or(COUNTED, |prepared| prepared.run as usize)
            });
            self.images[0].table[index] = value;
            if value != COUNTED {
                return value;
            }
        }
        if learn {
            let image = &mut self.images[0];
            image.heat[index] = image.heat[index].saturating_add(1);
            // While the worker is busy, keep asking.
            if image.heat[index] >= LEARN_AFTER && (self.fixed || self.in_flight == 0) {
                image.table[index] = NONE;
                if !self.fixed {
                    preparing(|| self.request());
                }
            }
        }
        NONE
    }

    fn request(&mut self) {
        let made = self.counters.rsp_modules as usize;
        if made < MAX_MODULES {
            let (module, leaders) = self.all_hot();
            if self.admit(&module) {
                self.counters.rsp_modules += 1;
                self.send(module, leaders, false);
                return;
            }
        }
        // Nothing comes of it, so don't ask again for any of these.
        let image = &mut self.images[0];
        for (code, heat) in image.table.iter_mut().zip(image.heat.iter()) {
            if *code == COUNTED && *heat >= LEARN_AFTER / 2 {
                *code = NONE;
            }
        }
    }

    /// The latest module with these contents that can be entered here.
    fn module_at(&self, imem: &Imem, pc: u16) -> Option<&Prepared> {
        self.by_entry[usize::from(pc) / 4]
            .iter()
            .rev()
            .map(|&module| &self.modules[usize::from(module)])
            .find(|prepared| prepared.matches(imem))
    }

    /// Every entry of the current image that has been seen often, together
    /// with the modules already in use there.
    fn all_hot(&self) -> (Module, BTreeSet<u16>) {
        let image = &self.images[0];
        let hot = (0..WORDS).filter(|&index| image.heat[index] >= LEARN_AFTER / 2);
        let mut entries: BTreeSet<u16> = hot.map(|index| 4 * index as u16).collect();
        let used = |prepared: &Prepared| match self.compiler {
            Compiler::Clang => !prepared.module.entries.is_disjoint(&entries),
            Compiler::Cranelift => image.table.contains(&(prepared.run as usize)),
        };
        let used: Vec<&Prepared> = self
            .modules
            .iter()
            .filter(|prepared| prepared.matches(&image.imem) && used(prepared))
            .collect();
        for prepared in used {
            entries.extend(&prepared.module.entries);
        }
        let (mut module, leaders) = Module::discover(&image.imem, entries);
        if self.compiler == Compiler::Cranelift {
            // Another entry costs no more than its place in a table.
            module.entries.clone_from(&leaders);
        }
        (module, leaders)
    }

    pub(crate) fn finish(&mut self) {
        while self.in_flight != 0 {
            let response = match self.arriving.pop_front() {
                Some((_, response)) => response,
                None => self.results.recv().expect("the worker is running"),
            };
            self.receive(response);
        }
    }

    pub(crate) fn count(&self, counters: &mut Counters) {
        counters.rsp_modules = self.counters.rsp_modules;
        counters.rsp_from_cache = self.counters.rsp_from_cache;
        counters.rsp_compile_ns = self.counters.rsp_compile_ns;
        counters.compile_failures += self.counters.compile_failures;
    }
}

impl Drop for RspCode {
    fn drop(&mut self) {
        self.requests = None;
        // The worker stops at its next answer, whatever it was asked since.
        self.results = channel().1;
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// CPU time in ns of the threads that prepare RSP code.
pub(crate) static PREPARED_NS: AtomicU64 = AtomicU64::new(0);

/// How long the machine waited, in this process, while its thread requested
/// and installed RSP code, that thread's CPU time for it, and how long it
/// waited while its thread looked for code that is there.
pub(crate) static HELD_NS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

fn add(counter: usize, ns: u64) {
    HELD_NS[counter].fetch_add(ns, Ordering::Relaxed);
}

/// Time a rare step both ways. Other programs can lengthen only the wait.
fn preparing<T>(work: impl FnOnce() -> T) -> T {
    let (wall, cpu) = (Instant::now(), thread_cpu_ns());
    let done = work();
    add(1, thread_cpu_ns() - cpu);
    add(0, wall.elapsed().as_nanos() as u64);
    done
}

fn looking<T>(work: impl FnOnce() -> T) -> T {
    let begin = Instant::now();
    let done = work();
    add(2, begin.elapsed().as_nanos() as u64);
    done
}

pub(crate) unsafe extern "C" fn find(code: *mut c_void, pc: u32, learn: i32) -> usize {
    // SAFETY: `rsp::run` passes its own `RspCode`, which nothing else borrows
    // while the C code runs.
    unsafe { &mut *code.cast::<RspCode>() }.find(pc, learn != 0)
}
