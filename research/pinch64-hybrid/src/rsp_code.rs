// SPDX-License-Identifier: GPL-3.0-or-later

//! Prepared RSP code. One module is one C++ function for the IMEM words that
//! direct control flow reaches from entries seen in use. It runs only while
//! IMEM holds exactly those words, whatever program they belong to.

use crate::rsp::RegionFn;
use crate::{Counters, Options};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ffi::{CString, c_void};
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;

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
/// Longest block, which bounds how much of a run's end is interpreted.
const MAX_BLOCK: usize = 48;
/// Unprepared visits to an entry before it is prepared.
const LEARN_AFTER: u16 = 16;
/// Prepared or refused modules after which no more are made.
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
    fn discover(imem: &Imem, entries: BTreeSet<u16>) -> (Self, BTreeSet<u16>) {
        let mut leaders = entries.clone();
        let mut words = BTreeMap::new();
        let mut open: Vec<u16> = entries.iter().copied().collect();
        while let Some(mut pc) = open.pop() {
            while !words.contains_key(&pc) {
                let here = word(imem, pc);
                words.insert(pc, here);
                let kind = kind(here);
                if kind == Kind::Refused {
                    break;
                }
                if kind == Kind::Plain {
                    pc = step(pc);
                    continue;
                }
                // The slot belongs to this block, and may start another.
                let slot = step(pc);
                let mut next = Vec::new();
                if kind != Kind::Register {
                    next.push(target(pc, here));
                }
                let links = here >> 26 == 3 || here >> 26 == 1 && here >> 20 & 1 != 0;
                if kind == Kind::Branch || links || kind == Kind::Register && here & 63 == 9 {
                    next.push(step(slot));
                }
                for leader in next {
                    if leaders.insert(leader) {
                        open.push(leader);
                    }
                }
                words.entry(slot).or_insert_with(|| word(imem, slot));
                break;
            }
        }
        // A word first reached as a slot stops the walk above, so follow the
        // blocks again until nothing is missing.
        loop {
            let mut missing = Vec::new();
            for &leader in &leaders {
                let mut pc = leader;
                for _ in 0..WORDS {
                    let Some(&here) = words.get(&pc) else {
                        missing.push(pc);
                        break;
                    };
                    match kind(here) {
                        Kind::Plain => pc = step(pc),
                        Kind::Refused => break,
                        _ => {
                            if !words.contains_key(&step(pc)) {
                                missing.push(step(pc));
                            }
                            break;
                        }
                    }
                }
            }
            if missing.is_empty() {
                break;
            }
            for pc in missing {
                let here = word(imem, pc);
                words.insert(pc, here);
                if matches!(kind(here), Kind::Branch | Kind::Jump) {
                    leaders.insert(target(pc, here));
                }
                if !matches!(kind(here), Kind::Plain | Kind::Refused) {
                    leaders.insert(step(step(pc)));
                }
            }
        }
        (Self { entries, words }, leaders)
    }

    fn matches(&self, imem: &Imem) -> bool {
        self.words
            .iter()
            .all(|(&pc, &expected)| word(imem, pc) == expected)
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
        let mut plain = Vec::new();
        let mut pc = leader;
        let transfer = loop {
            if plain.len() == MAX_BLOCK || (pc != leader && leaders.contains(&pc)) {
                break None;
            }
            let here = self.words[&pc];
            match kind(here) {
                Kind::Plain => plain.push((pc, here)),
                _ => break Some((pc, here)),
            }
            pc = step(pc);
        };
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
        let mut module = Self::default();
        for line in text.lines() {
            match line.split_once(' ') {
                Some((pc, word)) => {
                    module.words.insert(hex(pc)? as u16, hex(word)?);
                }
                None => {
                    module.entries.insert(hex(line)? as u16);
                }
            }
        }
        Some(module)
    }
}

struct Prepared {
    module: Module,
    run: RegionFn,
}

// SAFETY: a module function has no state of its own.
unsafe impl Send for Prepared {}

fn digest(text: &str) -> u64 {
    let hash = Sha256::digest(text.as_bytes());
    u64::from_be_bytes(hash[..8].try_into().expect("eight bytes"))
}

/// Load the module at `stem`, whose manifest has the extension `rsp`.
fn load(stem: &Path) -> Option<Prepared> {
    let module = Module::from_text(&std::fs::read_to_string(stem.with_extension("rsp")).ok()?)?;
    let path = CString::new(stem.with_extension("so").to_str()?).ok()?;
    // SAFETY: the library is one this runtime compiled from its own C++. It
    // stays loaded for the life of the process.
    let run = unsafe {
        let library = libc::dlopen(path.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
        if library.is_null() {
            return None;
        }
        libc::dlsym(library, c"R".as_ptr())
    };
    (!run.is_null()).then(|| Prepared {
        module,
        // SAFETY: `write` gives `R` this signature.
        run: unsafe { std::mem::transmute::<*mut c_void, RegionFn>(run) },
    })
}

fn compile(directory: &Path, module: &Module, source: &str) -> Option<Prepared> {
    let manifest = module.to_text();
    let stem = directory.join(format!("{:016x}", digest(&manifest)));
    let code = stem.with_extension("cpp");
    std::fs::write(&code, source).ok()?;
    let status = Command::new("clang")
        .args(FLAGS)
        .arg("-o")
        .arg(stem.with_extension("so"))
        .arg(&code)
        .status()
        .ok()?;
    if !status.success() {
        return None;
    }
    if std::env::var_os("PINCH64_HYBRID_KEEP_C").is_none() {
        let _ = std::fs::remove_file(&code);
    }
    // Written last, so a library without a manifest is never loaded.
    std::fs::write(stem.with_extension("rsp"), manifest).ok()?;
    load(&stem)
}

/// Entry table values besides a function: ask `find`, and none for now.
const UNKNOWN: usize = 0;
const NONE: usize = 1;

struct Image {
    imem: Box<Imem>,
    table: Box<[usize; WORDS]>,
    /// Lookups that found no code.
    heat: Box<[u16; WORDS]>,
}

pub(crate) struct RspCode {
    requests: Option<Sender<(Module, String)>>,
    results: Receiver<Option<Prepared>>,
    worker: Option<JoinHandle<()>>,
    in_flight: usize,
    modules: Vec<Prepared>,
    /// The current one first.
    images: Vec<Image>,
    generation: Option<u64>,
    known: HashSet<u64>,
    withhold: Option<u64>,
    counters: Counters,
}

impl RspCode {
    /// Keep code in `directory`, which holds that of earlier runs.
    pub(crate) fn new(root: &Path, options: &Options) -> Self {
        let version = digest(&format!(
            "{SEMANTICS}{}{}",
            include_str!("rsp_code.rs"),
            FLAGS.join(" ")
        ));
        let directory = root.join(format!("rsp-{version:016x}"));
        std::fs::create_dir_all(&directory).expect("a writable preparation directory");
        std::fs::write(directory.join("rsp.h"), SEMANTICS).expect("write rsp.h");
        let mut stems: Vec<PathBuf> = std::fs::read_dir(&directory)
            .expect("readable")
            .filter_map(|entry| Some(entry.ok()?.path()))
            .filter(|path| path.extension().is_some_and(|kind| kind == "rsp"))
            .collect();
        stems.sort();
        let (requests, incoming) = channel::<(Module, String)>();
        let (outgoing, results) = channel();
        let worker = std::thread::Builder::new()
            .name("hybrid-prepare".into())
            .spawn(move || {
                for (module, source) in incoming {
                    if outgoing
                        .send(compile(&directory, &module, &source))
                        .is_err()
                    {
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
            modules: Vec::new(),
            images: Vec::new(),
            generation: None,
            known: HashSet::new(),
            withhold: options.withhold,
            counters: Counters::default(),
        };
        for prepared in stems.iter().filter_map(|stem| load(stem)) {
            if code.admit(&prepared.module) {
                code.modules.push(prepared);
                code.counters.rsp_from_cache += 1;
            }
        }
        code
    }

    fn admit(&mut self, module: &Module) -> bool {
        let digest = digest(&module.to_text());
        self.known.len() < MAX_MODULES
            && self.known.insert(digest)
            && !self
                .withhold
                .is_some_and(|one_in| digest.is_multiple_of(one_in))
    }

    /// The entry table for the IMEM contents that `generation` names.
    pub(crate) fn select(&mut self, generation: u64, memory: &[u8; 0x2000]) -> *mut usize {
        if self.generation != Some(generation) {
            if self.in_flight != 0 {
                while let Ok(prepared) = self.results.try_recv() {
                    self.receive(prepared);
                }
            }
            let imem = &memory[0x1000..];
            let found = self
                .images
                .iter()
                .position(|image| image.imem[..] == *imem)
                .unwrap_or_else(|| {
                    self.images.truncate(MAX_IMAGES - 1);
                    self.images.push(Image {
                        imem: Box::new(imem.try_into().expect("4 KiB")),
                        table: Box::new([UNKNOWN; WORDS]),
                        heat: Box::new([0; WORDS]),
                    });
                    self.images.len() - 1
                });
            // Images recur in short cycles, so keep recent ones in front.
            self.images[..=found].rotate_right(1);
            self.generation = Some(generation);
        }
        self.images[0].table.as_mut_ptr()
    }

    fn receive(&mut self, prepared: Option<Prepared>) {
        self.in_flight -= 1;
        match prepared {
            Some(prepared) => {
                self.modules.push(prepared);
                for image in &mut self.images {
                    for entry in image.table.iter_mut().filter(|entry| **entry == NONE) {
                        *entry = UNKNOWN;
                    }
                }
            }
            None => self.counters.compile_failures += 1,
        }
    }

    /// The code for an entry that the table leaves open.
    fn find(&mut self, pc: u32) -> usize {
        let image = &mut self.images[0];
        let index = pc as usize / 4;
        let found = self.modules.iter().rev().find(|prepared| {
            prepared.module.entries.contains(&(pc as u16)) && prepared.module.matches(&image.imem)
        });
        if let Some(prepared) = found {
            image.table[index] = prepared.run as usize;
            return image.table[index];
        }
        image.heat[index] = image.heat[index].saturating_add(1);
        if image.heat[index] >= LEARN_AFTER {
            // Asked again once the next module arrives.
            image.table[index] = NONE;
            if self.in_flight == 0 {
                self.request();
            }
        }
        NONE
    }

    /// Prepare every entry of the current image that has been seen often.
    fn request(&mut self) {
        let image = &mut self.images[0];
        let mut entries: BTreeSet<u16> = (0..WORDS)
            .filter(|&index| image.heat[index] >= LEARN_AFTER / 2)
            .map(|index| 4 * index as u16)
            .collect();
        for prepared in &self.modules {
            if prepared.module.matches(&image.imem)
                && !prepared.module.entries.is_disjoint(&entries)
            {
                entries.extend(&prepared.module.entries);
            }
        }
        let (module, leaders) = Module::discover(&image.imem, entries);
        if self.admit(&module) {
            self.counters.rsp_modules += 1;
            let source = module.write(&leaders);
            self.requests
                .as_ref()
                .expect("open until drop")
                .send((module, source))
                .expect("the worker is running");
            self.in_flight += 1;
        }
    }

    pub(crate) fn finish(&mut self) {
        while self.in_flight != 0 {
            let prepared = self.results.recv().expect("the worker is running");
            self.receive(prepared);
        }
    }

    pub(crate) fn count(&self, counters: &mut Counters) {
        counters.rsp_modules = self.counters.rsp_modules;
        counters.rsp_from_cache = self.counters.rsp_from_cache;
        counters.compile_failures += self.counters.compile_failures;
    }
}

impl Drop for RspCode {
    fn drop(&mut self) {
        self.requests = None;
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub(crate) unsafe extern "C" fn find(code: *mut c_void, pc: u32) -> usize {
    // SAFETY: `rsp::run` passes its own `RspCode`, which nothing else borrows
    // while the C code runs.
    unsafe { &mut *code.cast::<RspCode>() }.find(pc)
}
