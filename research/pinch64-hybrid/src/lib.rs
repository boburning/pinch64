// SPDX-License-Identifier: GPL-3.0-or-later

//! Research prototype: a hybrid CPU runtime in which the guest keeps its own
//! kernel and device code, prepared native code is optional, and an
//! interpreter over live RDRAM is the general fallback.
//!
//! Nothing here recognizes a library, a service or a title. Frequently
//! visited code is prepared automatically from live words, in this run or an
//! earlier one, and runs only while RDRAM still holds those words. See
//! `pinch64_core::flat` for the execution contract.

pub mod auto;
pub mod bus;
mod native;
pub mod share;
pub use native::build as build_native;
mod cache;
mod prepare;
pub mod region;
mod rsp;
mod rsp_blocks;
mod rsp_code;
mod shape;
pub mod wide;

use pinch64_core::flat::{self, Contract, FlatBurst, FlatEngine, FlatExit, FlatRsp};
use prepare::{Installed, Preparer};
use region::Region;
use rsp_code::RspCode;
use std::ffi::c_void;
use std::path::PathBuf;

const LINE: usize = 32;
const PAGE: usize = 4096;
/// Visits to an entry before its code is prepared.
const LEARN_AFTER: u32 = 32;
/// Bursts between checks for finished preparation.
const POLL_BURSTS: u32 = 256;

type RegionFn = unsafe extern "C" fn(*mut Ctx) -> i32;

/// `Way` in `csrc/sem.h`, field for field.
#[repr(C)]
#[derive(Clone, Copy)]
struct Way {
    run: Option<RegionFn>,
    pc: u32,
    generation: u32,
    first_page: u32,
    last_page: u32,
    region: u32,
}

/// `WAYS` in `csrc/sem.h`.
const WAYS: usize = 8192;

/// `Ctx` in `csrc/sem.h`, field for field.
#[repr(C)]
struct Ctx {
    r: *mut u64,
    f: *mut u64,
    hi: *mut u64,
    lo: *mut u64,
    fcsr: *mut u32,
    ram: *mut u8,
    hidden: *mut u8,
    written: *mut u64,
    map: *mut u32,
    code_pages: *const u8,
    code_lines: *const u8,
    pc: u64,
    branch_pc: u64,
    resume_pc: u64,
    left: i64,
    fetched: *mut u32,
    fills: u64,
    fill_cost: i64,
    data: *mut u32,
    data_fills: u64,
    data_fill_cost: i64,
    stalls: u64,
    slot: u32,
    cop1: u32,
    fast_fp: u32,
    full: u32,
    fill: unsafe extern "C" fn(*mut c_void, u32) -> u32,
    fill_with: *mut c_void,
    clear: unsafe extern "C" fn(*mut c_void, u32, i32) -> i32,
    code_store: unsafe extern "C" fn(*mut c_void, u32, u32),
    hot: unsafe extern "C" fn(*mut c_void, u32),
    engine: *mut c_void,
    entries: *mut u32,
    heat: *mut u16,
    ram_bytes: u32,
    learn: u32,
    stale: u32,
    publish: u32,
    publish_at: u32,
    publish_store: u32,
    interpreted: u64,
    native: u64,
    native_calls: u64,
    stepped: u64,
    ran: *mut u64,
    found: u32,
    ways: *mut Way,
    generation: *const u32,
    inexact_missing: u32,
    inexact_reads: u64,
    observe: unsafe extern "C" fn(*mut c_void, u32, u32, u64),
    observe_with: *mut c_void,
    call: u64,
}

unsafe extern "C" {
    fn hybrid_widen_ratio(context: *mut Ctx) -> i32;
    fn hybrid_widen_edges(context: *mut Ctx) -> i32;
    fn hybrid_single(context: *mut Ctx) -> i32;
    fn hybrid_single_observed(context: *mut Ctx) -> i32;
    fn hybrid_burst_observed(
        context: *mut Ctx,
        find: unsafe extern "C" fn(*mut c_void, u32) -> Option<RegionFn>,
    ) -> i32;
    fn hybrid_burst(
        context: *mut Ctx,
        find: unsafe extern "C" fn(*mut c_void, u32) -> Option<RegionFn>,
    ) -> i32;
}

/// What makes native RSP code.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Compiler {
    /// The system's clang, through C++ source.
    #[default]
    Clang,
    /// The compiler built into the emulator.
    Cranelift,
}

/// What the runtime may do beyond interpreting.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// Prepare frequently visited code in the background.
    pub prepare: bool,
    /// Prepare RSP code only, to tell its share of a gain.
    pub rsp_only: bool,
    /// Use the cache as it is and compile nothing.
    pub fixed: bool,
    /// What prepares RSP code.
    pub compiler: Compiler,
    /// Keep prepared code here and use it again on the next launch.
    pub cache: Option<PathBuf>,
    /// Refuse to install one region in this many, chosen by digest, so that
    /// it must run through the fallback. 1 withholds everything.
    pub withhold: Option<u64>,
    /// Timing parameters, for choosing the frozen ones.
    pub contract: Contract,
    /// Functions that [`build_native`] compiled here.
    pub functions: Option<PathBuf>,
    /// Run every lap of an RSP loop that waits for DPC_CURRENT, to compare
    /// with passing the steady ones.
    pub every_lap: bool,
}

impl Options {
    /// `PINCH64_HYBRID=interpret|rsp|prepare|native`,
    /// `PINCH64_HYBRID_FUNCTIONS=DIR` for `native`, `PINCH64_HYBRID_CACHE=DIR`,
    /// `PINCH64_HYBRID_FIXED=1`, `PINCH64_HYBRID_COMPILER=clang|cranelift`,
    /// `PINCH64_HYBRID_WITHHOLD=N`, `PINCH64_HYBRID_SLICE=TICKS`,
    /// `PINCH64_HYBRID_CPU=QUARTER_TICKS` (4 or more),
    /// `PINCH64_HYBRID_FILL=INSTRUCTIONS`,
    /// `PINCH64_HYBRID_DATA_FILL=INSTRUCTIONS`, `PINCH64_HYBRID_RSP=HALF_TICKS`
    /// (1 or more), `PINCH64_HYBRID_DRAWING=PERCENT` (0 to 100) and
    /// `PINCH64_HYBRID_EVERY_LAP=1`.
    /// `None` when the runtime is not requested.
    pub fn from_environment() -> Option<Self> {
        let mode = std::env::var("PINCH64_HYBRID").ok()?;
        assert!(
            matches!(mode.as_str(), "interpret" | "rsp" | "prepare" | "native"),
            "PINCH64_HYBRID must be interpret, rsp, prepare or native"
        );
        let prepare = mode != "interpret";
        let number = |name| {
            std::env::var(name)
                .ok()
                .map(|value| value.parse::<u32>().expect("a number"))
        };
        let mut contract = Contract::default();
        if let Some(slice) = number("PINCH64_HYBRID_SLICE") {
            contract.slice = slice;
        }
        if let Some(cost) = number("PINCH64_HYBRID_CPU") {
            contract.cpu_quarter_ticks = cost;
        }
        if let Some(cost) = number("PINCH64_HYBRID_FILL") {
            contract.fill_instructions = cost;
        }
        if let Some(cost) = number("PINCH64_HYBRID_DATA_FILL") {
            contract.data_fill_instructions = cost;
        }
        if let Some(cost) = number("PINCH64_HYBRID_RSP") {
            contract.rsp_half_ticks = cost;
        }
        if let Some(percent) = number("PINCH64_HYBRID_DRAWING") {
            contract.drawing_percent = percent;
        }
        Some(Self {
            prepare,
            rsp_only: matches!(mode.as_str(), "rsp" | "native"),
            functions: (mode == "native").then(|| {
                std::env::var_os("PINCH64_HYBRID_FUNCTIONS")
                    .expect("PINCH64_HYBRID_FUNCTIONS names what was compiled")
                    .into()
            }),
            fixed: setting("PINCH64_HYBRID_FIXED").is_some_and(|value| value != 0),
            compiler: match std::env::var("PINCH64_HYBRID_COMPILER").as_deref() {
                Err(_) | Ok("clang") => Compiler::Clang,
                Ok("cranelift") => Compiler::Cranelift,
                Ok(_) => panic!("PINCH64_HYBRID_COMPILER must be clang or cranelift"),
            },
            cache: std::env::var_os("PINCH64_HYBRID_CACHE")
                .map(PathBuf::from)
                .filter(|_| prepare),
            withhold: std::env::var("PINCH64_HYBRID_WITHHOLD")
                .ok()
                .map(|count| count.parse().expect("a count")),
            contract,
            every_lap: setting("PINCH64_HYBRID_EVERY_LAP").is_some_and(|value| value != 0),
        })
    }
}

/// Host counters, not guest state.
#[derive(Clone, Copy, Debug, Default)]
pub struct Counters {
    pub interpreted: u64,
    pub native: u64,
    pub native_calls: u64,
    /// Of `native`, instructions that ran one at a time near a slice's end or
    /// from a place that no block begins at. A likely branch that is not taken
    /// there counts as two.
    pub stepped: u64,
    pub rsp_native: u64,
    pub rsp_modules: u64,
    pub rsp_from_cache: u64,
    /// Worker CPU time for RSP code, without that of compiler processes.
    pub rsp_compile_ns: u64,
    /// Code writes that hit lines holding prepared code.
    pub code_stores: u64,
    pub regions_installed: u64,
    pub regions_from_cache: u64,
    pub regions_withheld: u64,
    pub regions_matched: u64,
    pub regions_mismatched: u64,
    pub regions_discovered: u64,
    pub compile_batches: u64,
    pub compile_failures: u64,
    /// CPU time of the compiler processes.
    pub compile_cpu_ns: u64,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum State {
    /// Its words must be compared with RDRAM before the next entry.
    Stale,
    Matched,
    Mismatched,
}

struct Prepared {
    region: Region,
    run: RegionFn,
    state: State,
}

struct Node {
    region: u32,
    next: u32,
}

/// Everything the C callbacks reach. Boxed, so its address is stable.
struct Code {
    regions: Vec<Prepared>,
    nodes: Vec<Node>,
    /// Node index plus one per RDRAM word.
    entries: Vec<u32>,
    pages: Vec<u8>,
    lines: Vec<u8>,
    heat: Vec<u16>,
    by_page: Vec<Vec<u32>>,
    hot: Vec<u32>,
    ram: *const u8,
    map: *const u32,
    /// Valid during a burst.
    clear: *const c_void,
    ram_bytes: usize,
    stale: *mut u32,
    found: *mut u32,
    ways: Vec<Way>,
    /// Goes up when a region is added or has to be compared again. No way
    /// has 0.
    generation: u32,
    /// The digest of the plan that the functions are from.
    plan: String,
    /// Instructions that each region ran, and those in it that took the core's
    /// reference step.
    ran: Vec<u64>,
    steps: Vec<[u64; share::CAUSES.len()]>,
    counters: Counters,
}

// SAFETY: the raw pointers are set at each burst and used only within it.
unsafe impl Send for Code {}

pub struct Hybrid {
    code: Option<Box<Code>>,
    preparer: Option<Preparer>,
    rsp_code: Option<Box<RspCode>>,
    rsp_native: u64,
    /// Reference steps at addresses that no matching region holds.
    steps_outside: u64,
    options: Options,
    countdown: u32,
}

/// Print the CPU time of each live thread name, and of finished children.
pub fn report_thread_cpu() {
    let mut threads = std::collections::BTreeMap::<String, u64>::new();
    let Ok(tasks) = std::fs::read_dir("/proc/self/task") else {
        return;
    };
    for task in tasks.flatten() {
        let read = |name| std::fs::read_to_string(task.path().join(name)).unwrap_or_default();
        let ns = read("schedstat")
            .split(' ')
            .next()
            .and_then(|ns| ns.parse::<u64>().ok())
            .unwrap_or(0);
        *threads.entry(read("comm").trim().to_owned()).or_default() += ns;
    }
    // Threads keep the name of the one that started them unless they set one.
    eprintln!("thread cpu ns by name: {threads:?}");
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let peak = status.lines().find_map(|line| line.strip_prefix("VmHWM:"));
    eprintln!(
        "compiler cpu ns: {}, left out of field times: {}, peak memory: {}",
        prepare::children_cpu_ns(),
        UNMEASURED.load(std::sync::atomic::Ordering::Relaxed),
        peak.unwrap_or("unknown").trim(),
    );
}

/// Where to write the picture of a field, for `PINCH64_SHOTS=STEP:PREFIX`.
pub fn shot_path(field: u64) -> Option<PathBuf> {
    static WANTED: std::sync::LazyLock<Option<(u64, String)>> = std::sync::LazyLock::new(|| {
        let wanted = std::env::var("PINCH64_SHOTS").ok()?;
        let (step, prefix) = wanted.split_once(':').expect("STEP:PREFIX");
        Some((step.parse().expect("a field step"), prefix.to_owned()))
    });
    let (step, prefix) = WANTED.as_ref()?;
    field
        .is_multiple_of(*step)
        .then(|| PathBuf::from(format!("{prefix}{field:05}.ppm")))
}

fn setting(name: &str) -> Option<u64> {
    let text = std::env::var(name).ok()?;
    Some(text.parse().expect("a number"))
}

/// The most instructions to ask for at once, `PINCH64_HYBRID_REQUEST`.
pub fn request_size() -> u64 {
    setting("PINCH64_HYBRID_REQUEST").unwrap_or(u64::MAX)
}

/// Whether to save and reload the machine before this field, for
/// `PINCH64_HYBRID_RELOAD=STEP`.
pub fn reload_before(field: u64) -> bool {
    static STEP: std::sync::LazyLock<Option<u64>> =
        std::sync::LazyLock::new(|| setting("PINCH64_HYBRID_RELOAD"));
    STEP.is_some_and(|step| field != 0 && field.is_multiple_of(step))
}

/// `PINCH64_HYBRID_SWITCH=auto`.
pub fn moves_by_itself() -> bool {
    std::env::var_os("PINCH64_HYBRID_SWITCH").is_some_and(|value| value == "auto")
}

/// Let this thread run only when nothing else wants its CPU.
pub fn stay_behind() {
    // SAFETY: changes only the calling thread's own scheduling, and a refusal
    // leaves it as it is.
    unsafe { libc::setpriority(libc::PRIO_PROCESS, libc::gettid() as _, 19) };
}

/// Graphics tasks that the machines on this thread have started.
pub fn graphics_tasks() -> u64 {
    flat::OWN_GRAPHICS_TASKS.get()
}

/// Whether the ordinary machine runs the guest in this field, for
/// `PINCH64_HYBRID_SWITCH=FIELD,FIELD,...`: it starts, and at each of these
/// fields, in rising order, the other machine takes over.
pub fn held_at(field: u64) -> Option<bool> {
    static FIELDS: std::sync::LazyLock<Option<Vec<u64>>> = std::sync::LazyLock::new(|| {
        let text = std::env::var("PINCH64_HYBRID_SWITCH").ok()?;
        if text == "auto" {
            return None;
        }
        let fields: Vec<u64> = text
            .split(',')
            .map(|field| field.parse().expect("field numbers"))
            .collect();
        assert!(fields.is_sorted_by(|a, b| a < b), "{text}");
        Some(fields)
    });
    let passed = FIELDS.as_ref()?.partition_point(|&at| at <= field);
    Some(passed.is_multiple_of(2))
}

static WANTED: std::sync::LazyLock<bool> =
    std::sync::LazyLock::new(|| std::env::var_os("PINCH64_FIELD_CPU").is_some());
static RSP_NATIVE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static UNMEASURED: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

fn clock_ns(clock: libc::clockid_t) -> i64 {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: the call fills the struct it is given.
    let result = unsafe { libc::clock_gettime(clock, &raw mut time) };
    assert_eq!(result, 0, "the clock can be read");
    time.tv_sec * 1_000_000_000 + time.tv_nsec
}

/// Leave the CPU time of `work` out of [`report_field_cpu`].
pub fn unmeasured<T>(work: impl FnOnce() -> T) -> T {
    if !*WANTED {
        return work();
    }
    let before = clock_ns(libc::CLOCK_THREAD_CPUTIME_ID);
    let done = work();
    let spent = clock_ns(libc::CLOCK_THREAD_CPUTIME_ID) - before;
    UNMEASURED.fetch_add(spent, std::sync::atomic::Ordering::Relaxed);
    done
}

/// How long this process's machines have waited for RSP code in ns: elapsed
/// and CPU time of requesting and installing it, and elapsed time of looking
/// it up.
pub fn rsp_held_ns() -> [u64; 3] {
    std::array::from_fn(|at| rsp_code::HELD_NS[at].load(std::sync::atomic::Ordering::Relaxed))
}

/// How far a player that holds full speed would be ahead of this thread's CPU
/// time, in ns.
static AHEAD: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

/// The time in ns on a player that starts each field no earlier than the
/// display does and otherwise takes this thread's CPU time.
pub(crate) fn paced_ns() -> i64 {
    use std::sync::atomic::Ordering::Relaxed;
    clock_ns(libc::CLOCK_THREAD_CPUTIME_ID) - UNMEASURED.load(Relaxed) + AHEAD.load(Relaxed)
}

fn end_paced_field() {
    static FIELDS: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
    use std::sync::atomic::Ordering::Relaxed;
    let next = (FIELDS.fetch_add(1, Relaxed) + 1) * 16_683_333;
    AHEAD.fetch_add((next - paced_ns()).max(0), Relaxed);
}

/// With `PINCH64_FIELD_CPU` set, print this thread's CPU time and the time of
/// day in ns, then the graphics tasks and full RDP syncs so far, then the CPU
/// time of all other threads, then the audio tasks and RDP command words, then
/// how often the picture on show moved to another frame buffer, then the
/// three times in `rsp_code::HELD_NS`, then the RSP words that prepared code
/// ran, then `compiled`: how many RSP blocks the ordinary machine has compiled
/// and the ns that this thread spent on it, none if another thread compiles.
pub fn report_field_cpu(video: Option<[u32; 14]>, compiled: [u64; 2]) {
    if !*WANTED {
        return;
    }
    let count =
        |counter: &std::sync::atomic::AtomicU64| counter.load(std::sync::atomic::Ordering::Relaxed);
    let thread = clock_ns(libc::CLOCK_THREAD_CPUTIME_ID);
    static SHOWN: std::sync::Mutex<(u32, u64)> = std::sync::Mutex::new((0, 0));
    let mut shown = SHOWN.lock().expect("one reporting thread");
    if let Some([_, origin, width, ..]) = video {
        // The two fields of one interlaced frame start a line or two apart.
        if origin.abs_diff(shown.0) > 16 * width {
            shown.1 += 1;
        }
        shown.0 = origin;
    }
    eprintln!(
        "fieldcpu {} {} {} {} {} {} {} {} {} {} {} {} {} {}",
        thread - UNMEASURED.load(std::sync::atomic::Ordering::Relaxed),
        clock_ns(libc::CLOCK_MONOTONIC),
        count(&flat::GRAPHICS_TASKS),
        count(&flat::FULL_SYNCS),
        clock_ns(libc::CLOCK_PROCESS_CPUTIME_ID) - thread,
        count(&flat::AUDIO_TASKS),
        count(&flat::RDP_WORDS),
        shown.1,
        count(&rsp_code::HELD_NS[0]),
        count(&rsp_code::HELD_NS[1]),
        count(&rsp_code::HELD_NS[2]),
        count(&RSP_NATIVE),
        compiled[0],
        compiled[1],
    );
    end_paced_field();
}

fn offset(address: u32) -> usize {
    (address & 0x1fff_ffff) as usize
}

impl Code {
    fn new(ram_bytes: usize) -> Self {
        Self {
            regions: Vec::new(),
            nodes: Vec::new(),
            entries: vec![0; ram_bytes / 4],
            pages: vec![0; ram_bytes / PAGE],
            lines: vec![0; ram_bytes / LINE],
            heat: vec![0; ram_bytes / 4],
            by_page: vec![Vec::new(); ram_bytes / PAGE],
            hot: Vec::new(),
            ram: std::ptr::null(),
            map: std::ptr::null(),
            clear: std::ptr::null(),
            ram_bytes,
            stale: std::ptr::null_mut(),
            found: std::ptr::null_mut(),
            ways: vec![
                Way {
                    run: None,
                    pc: 0,
                    generation: 0,
                    first_page: 0,
                    last_page: 0,
                    region: 0,
                };
                WAYS
            ],
            generation: 1,
            plan: String::new(),
            ran: Vec::new(),
            steps: Vec::new(),
            counters: Counters::default(),
        }
    }

    fn install(&mut self, installed: Installed) {
        let Installed { region, run } = installed;
        if region
            .spans
            .iter()
            .any(|(start, words)| offset(*start) + 4 * words.len() > self.ram_bytes)
        {
            return;
        }
        let index = self.regions.len() as u32;
        for &leader in &region.leaders {
            let entry = &mut self.entries[offset(leader) / 4];
            self.nodes.push(Node {
                region: index,
                next: *entry,
            });
            *entry = self.nodes.len() as u32;
        }
        for (start, words) in &region.spans {
            let first = offset(*start) / PAGE;
            let last = (offset(*start) + 4 * words.len() - 1) / PAGE;
            for page in first..=last {
                self.pages[page] = 1;
                if self.by_page[page].last() != Some(&index) {
                    self.by_page[page].push(index);
                }
            }
        }
        self.regions.push(Prepared {
            region,
            run,
            state: State::Stale,
        });
        self.ran.push(0);
        self.steps.push(Default::default());
        self.counters.regions_installed += 1;
        self.generation += 1;
    }

    fn matches(&self, region: &Region) -> bool {
        region.spans.iter().all(|(start, words)| {
            // SAFETY: `install` checked the span against `ram_bytes`, and
            // `ram` points at that many bytes during a burst.
            let live = unsafe {
                std::slice::from_raw_parts(self.ram.add(offset(*start)), 4 * words.len())
            };
            live.as_chunks::<4>()
                .0
                .iter()
                .zip(words)
                .zip((*start..).step_by(4))
                .all(|((bytes, word), pc)| region.accepts(pc, *word, u32::from_be_bytes(*bytes)))
        })
    }

    /// Whether deferred RDP output leaves these bytes alone.
    fn is_clear(&self, physical: u32, bytes: usize, store: bool) -> bool {
        // SAFETY: `burst` points this at its own closure reference.
        let clear = unsafe { *self.clear.cast::<&dyn Fn(u32, usize, bool) -> bool>() };
        clear(physical, bytes, store)
    }

    /// Whether the CPU can fetch every word of a region now. The interpreter
    /// stops exactly at one that it cannot.
    fn readable(&self, index: usize) -> bool {
        self.regions[index]
            .region
            .spans
            .iter()
            .all(|(start, words)| {
                let first = *start >> 12;
                let last = (*start + 4 * words.len() as u32 - 1) >> 12;
                // The interpreter also looks at the word after a load or
                // store if that is on the same page, and at doublewords.
                let from = *start & !7;
                let to = (*start + 4 * words.len() as u32 + 4)
                    .next_multiple_of(8)
                    .min((last + 1) << 12);
                let bytes = (to - from) as usize;
                let mut guarded = false;
                for page in first..=last {
                    // SAFETY: `map` has an entry for each page during a burst.
                    let flags = unsafe { *self.map.add(page as usize) };
                    if flags & flat::NO_READ != 0 {
                        if flags & flat::GUARD_READ == 0 {
                            return false;
                        }
                        guarded = true;
                    }
                }
                !guarded || self.is_clear(offset(from) as u32, bytes, false)
            })
    }

    fn find(&mut self, pc: u32) -> Option<RegionFn> {
        let mut node = self.entries[offset(pc) / 4];
        while node != 0 {
            let Node { region, next } = self.nodes[node as usize - 1];
            let index = region as usize;
            if self.regions[index].state == State::Stale {
                let matched = self.matches(&self.regions[index].region);
                if matched {
                    self.counters.regions_matched += 1;
                } else {
                    self.counters.regions_mismatched += 1;
                }
                self.regions[index].state = if matched {
                    State::Matched
                } else {
                    State::Mismatched
                };
                for (start, words) in &self.regions[index].region.spans {
                    let first = offset(*start) / LINE;
                    let last = (offset(*start) + 4 * words.len() - 1) / LINE;
                    self.lines[first..=last].fill(1);
                }
            }
            if self.regions[index].state == State::Matched && self.readable(index) {
                // SAFETY: set for the burst that makes this call.
                if let Some(found) = unsafe { self.found.as_mut() } {
                    *found = region;
                }
                self.remember(pc, region);
                return Some(self.regions[index].run);
            }
            node = next;
        }
        None
    }

    /// Let the C code find this again by itself.
    fn remember(&mut self, pc: u32, region: u32) {
        let prepared = &self.regions[region as usize];
        let [(start, words)] = &prepared.region.spans[..] else {
            return;
        };
        let (first_page, last_page) = (start >> 12, (start + 4 * words.len() as u32 - 1) >> 12);
        if last_page - first_page < 2 {
            self.ways[pc as usize / 4 % WAYS] = Way {
                run: Some(prepared.run),
                pc,
                generation: self.generation,
                first_page,
                last_page,
                region,
            };
        }
    }

    /// Credit a reference step at `pc` to the region that holds it. Returns
    /// whether there is one.
    fn stepped(&mut self, pc: u64, word: u32) -> bool {
        let at = (pc as u32).wrapping_sub(0x8000_0000) as usize / 4;
        let mut node = if pc as i32 as u64 == pc {
            self.entries.get(at).copied().unwrap_or(0)
        } else {
            0
        };
        while node != 0 {
            let Node { region, next } = self.nodes[node as usize - 1];
            if self.regions[region as usize].state == State::Matched {
                self.steps[region as usize][share::cause(word)] += 1;
                return true;
            }
            node = next;
        }
        false
    }

    fn code_store(&mut self, physical: usize) {
        self.counters.code_stores += 1;
        let line = physical / LINE;
        for &index in &self.by_page[physical / PAGE] {
            let prepared = &mut self.regions[index as usize];
            let covers = prepared.region.spans.iter().any(|(start, words)| {
                let start = offset(*start);
                (start / LINE..=(start + 4 * words.len() - 1) / LINE).contains(&line)
            });
            if covers {
                prepared.state = State::Stale;
                self.generation += 1;
            }
        }
        // Every region here is now compared before use, which marks it again.
        self.lines[line] = 0;
        self.heat[line * LINE / 4..(line + 1) * LINE / 4].fill(0);
        // SAFETY: set for the burst that makes this call.
        unsafe { *self.stale = 1 };
    }

    fn pages_written(&mut self, pages: &[u64]) {
        for (word_index, &word) in pages.iter().enumerate() {
            let mut bits = word;
            while bits != 0 {
                let page = word_index * 64 + bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if page >= self.by_page.len() {
                    return;
                }
                for &index in &self.by_page[page] {
                    let state = &mut self.regions[index as usize].state;
                    if *state != State::Stale {
                        *state = State::Stale;
                        self.generation += 1;
                    }
                }
                self.heat[page * PAGE / 4..(page + 1) * PAGE / 4].fill(0);
            }
        }
    }
}

unsafe extern "C" fn find(code: *mut c_void, pc: u32) -> Option<RegionFn> {
    // SAFETY: `burst` passes its boxed `Code`, which nothing else borrows
    // while the C code runs. The same holds for the callbacks below.
    unsafe { &mut *code.cast::<Code>() }.find(pc)
}

unsafe extern "C" fn code_store(code: *mut c_void, physical: u32, _bytes: u32) {
    // SAFETY: as for `find`.
    unsafe { &mut *code.cast::<Code>() }.code_store(physical as usize);
}

unsafe extern "C" fn clear(code: *mut c_void, physical: u32, store: i32) -> i32 {
    // The doubleword covers every access width.
    // SAFETY: as for `find`.
    let clear = unsafe { &*code.cast::<Code>() }.is_clear(physical & !7, 8, store != 0);
    clear.into()
}

unsafe extern "C" fn hot(code: *mut c_void, pc: u32) {
    // SAFETY: as for `find`.
    unsafe { &mut *code.cast::<Code>() }.hot.push(pc);
}

unsafe extern "C" fn observe(with: *mut c_void, pc: u32, word: u32, call: u64) {
    // SAFETY: the observed interpreter runs only with a pointer to the
    // burst's own callback reference.
    let observe = unsafe { &mut *with.cast::<&mut dyn FnMut(u32, u32, Option<u32>)>() };
    observe(pc, word, (call != 0).then_some(call as u32));
}

unsafe extern "C" fn fill(with: *mut c_void, address: u32) -> u32 {
    // SAFETY: `burst` passes a pointer to the burst's own closure reference.
    let fill = unsafe { &mut *with.cast::<&mut dyn FnMut(u32) -> u32>() };
    fill(address)
}

impl Hybrid {
    pub fn new(options: Options) -> Self {
        let preparer = options.prepare.then(|| Preparer::new(&options));
        let rsp_code = preparer
            .as_ref()
            .map(|preparer| Box::new(RspCode::new(preparer.root(), &options)));
        Self {
            code: None,
            preparer,
            rsp_code,
            rsp_native: 0,
            steps_outside: 0,
            options,
            countdown: 0,
        }
    }

    pub fn options(&self) -> &Options {
        &self.options
    }

    pub fn counters(&self) -> Counters {
        let mut counters = self
            .code
            .as_ref()
            .map_or_else(Counters::default, |code| code.counters);
        if let Some(preparer) = &self.preparer {
            preparer.count(&mut counters);
        }
        if let Some(code) = &self.rsp_code {
            code.count(&mut counters);
        }
        counters.rsp_native = self.rsp_native;
        counters
    }

    /// Wait until requested preparation is finished and stored.
    pub fn finish(&mut self) {
        if let Some(preparer) = &mut self.preparer {
            preparer.finish();
        }
        if let Some(code) = &mut self.rsp_code {
            code.finish();
        }
    }

    fn service(&mut self) {
        if self.options.rsp_only {
            return;
        }
        let (Some(preparer), Some(code)) = (&mut self.preparer, &mut self.code) else {
            return;
        };
        for installed in preparer.finished() {
            code.install(installed);
        }
        let hot = std::mem::take(&mut code.hot);
        for pc in hot {
            if code.find(pc).is_some() {
                continue;
            }
            let (ram, ram_bytes) = (code.ram, code.ram_bytes);
            let read = |address: u32| {
                let at = offset(address);
                (address >> 29 == 4 && address.is_multiple_of(4) && at + 4 <= ram_bytes).then(
                    || {
                        // SAFETY: in range, and `ram` is live during a burst.
                        let bytes = unsafe { std::slice::from_raw_parts(ram.add(at), 4) };
                        u32::from_be_bytes(bytes.try_into().expect("four bytes"))
                    },
                )
            };
            if let Some(region) = Region::discover(pc, read) {
                preparer.request(region);
            }
        }
        preparer.submit();
    }
}

impl Drop for Hybrid {
    fn drop(&mut self) {
        // A restore replaces the machine and with it the engine.
        self.finish();
        eprintln!("hybrid engine: {:?}", self.counters());
    }
}

impl FlatEngine for Hybrid {
    fn burst(&mut self, burst: &mut FlatBurst<'_>) -> FlatExit {
        let ram_bytes = burst.ram.len();
        {
            let code = self.code.get_or_insert_with(|| {
                let mut code = Box::new(Code::new(ram_bytes));
                if let Some(from) = &self.options.functions {
                    let (plan, functions) = native::load(from);
                    code.plan = plan;
                    for installed in functions {
                        code.install(installed);
                    }
                }
                code
            });
            assert_eq!(code.ram_bytes, ram_bytes);
            code.ram = burst.ram.as_ptr();
            code.map = burst.map.as_ptr();
            code.clear = (&raw const burst.clear).cast();
        }
        if self.countdown == 0 {
            self.countdown = POLL_BURSTS;
            self.service();
        }
        self.countdown -= 1;
        for found in wide::found() {
            let code = self.code.as_mut().expect("created above");
            code.install(found);
        }
        let code: *mut Code = self.code.as_deref_mut().expect("created above");
        let mut fill_with: &mut dyn FnMut(u32) -> u32 = &mut *burst.fill;
        // SAFETY: `code` is the live box above.
        let (entries, heat, pages, lines) = unsafe {
            (
                (*code).entries.as_mut_ptr(),
                (*code).heat.as_mut_ptr(),
                (*code).pages.as_ptr(),
                (*code).lines.as_ptr(),
            )
        };
        let mut report = burst.observe.as_deref_mut();
        let observed = report.is_some();
        let mut context = Ctx {
            r: burst.gpr.as_mut_ptr(),
            f: burst.fpr.as_mut_ptr(),
            hi: burst.hi,
            lo: burst.lo,
            fcsr: burst.fcsr,
            ram: burst.ram.as_mut_ptr(),
            hidden: burst.hidden.as_mut_ptr(),
            written: burst.written.as_mut_ptr(),
            map: burst.map.as_mut_ptr(),
            code_pages: pages,
            code_lines: lines,
            pc: burst.pc,
            branch_pc: burst.slot.map_or(0, |slot| slot.0),
            resume_pc: burst.slot.map_or(0, |slot| slot.1),
            left: burst.left,
            fetched: burst.fetched.as_mut_ptr(),
            fills: 0,
            fill_cost: burst.fill_instructions.into(),
            data: burst.data.as_mut_ptr(),
            data_fills: 0,
            data_fill_cost: burst.data_fill_instructions.into(),
            stalls: 0,
            slot: burst.slot.is_some().into(),
            cop1: burst.cop1.into(),
            fast_fp: burst.fast_fp.into(),
            full: burst.full_fpr.into(),
            fill,
            clear,
            fill_with: (&raw mut fill_with).cast(),
            code_store,
            hot,
            engine: code.cast(),
            entries,
            heat,
            ram_bytes: ram_bytes as u32,
            // Prepared code does not run while observed.
            learn: if self.preparer.is_some() && !self.options.rsp_only && !observed {
                LEARN_AFTER
            } else {
                0
            },
            stale: 0,
            publish: 0,
            publish_at: 0,
            publish_store: 0,
            interpreted: 0,
            native: 0,
            native_calls: 0,
            stepped: 0,
            // SAFETY: as above.
            ran: unsafe { (*code).ran.as_mut_ptr() },
            found: 0,
            // SAFETY: as above.
            ways: unsafe { (*code).ways.as_mut_ptr() },
            // SAFETY: as above.
            generation: unsafe { &raw const (*code).generation },
            inexact_missing: burst.inexact_missing.into(),
            inexact_reads: 0,
            observe,
            observe_with: report
                .as_mut()
                .map_or(std::ptr::null_mut(), |report| (&raw mut *report).cast()),
            call: 0,
        };
        // The flag that generated code tests lives in the context.
        // SAFETY: `code` is live and `context` outlives the call below.
        unsafe {
            (*code).stale = &raw mut context.stale;
            (*code).found = &raw mut context.found;
        }
        // SAFETY: every pointer above covers the ranges `sem.h` indexes: RDRAM
        // addresses come from map entries, which name only installed pages.
        let exit = unsafe {
            match (observed, burst.single) {
                (false, false) => hybrid_burst(&raw mut context, find),
                (false, true) => hybrid_single(&raw mut context),
                (true, false) => hybrid_burst_observed(&raw mut context, find),
                (true, true) => hybrid_single_observed(&raw mut context),
            }
        };
        burst.pc = context.pc;
        burst.left = context.left;
        burst.fills = context.fills;
        burst.data_fills = context.data_fills;
        burst.stalls = context.stalls;
        burst.inexact_reads = context.inexact_reads;
        burst.slot = (context.slot != 0).then_some((context.branch_pc, context.resume_pc));
        let code = self.code.as_mut().expect("created above");
        code.found = std::ptr::null_mut();
        let counters = &mut code.counters;
        counters.stepped += context.stepped;
        counters.interpreted += context.interpreted;
        counters.native += context.native;
        counters.native_calls += context.native_calls;
        match exit {
            1 => FlatExit::Quantum,
            2 => FlatExit::Step,
            3 => FlatExit::Idle,
            5 => FlatExit::Publish {
                physical: context.publish_at,
                store: context.publish_store != 0,
            },
            other => unreachable!("burst exit {other}"),
        }
    }

    fn rsp(&mut self, rsp: &mut FlatRsp<'_>) {
        let native = rsp::run(rsp, self.rsp_code.as_deref_mut());
        self.rsp_native += native;
        RSP_NATIVE.fetch_add(native, std::sync::atomic::Ordering::Relaxed);
    }

    fn learned_rsp(&mut self) -> Vec<pinch64_core::RspProgram> {
        self.rsp_code
            .as_mut()
            .map_or_else(Vec::new, |code| code.learned())
    }

    fn pages_written(&mut self, pages: &[u64]) {
        if let Some(code) = &mut self.code {
            code.pages_written(pages);
        }
    }

    fn stepped(&mut self, pc: u64, word: u32) {
        let inside = self
            .code
            .as_mut()
            .is_some_and(|code| code.stepped(pc, word));
        self.steps_outside += u64::from(!inside);
    }

    fn pass_polls(&self) -> bool {
        !self.options.every_lap
    }

    fn as_any(&mut self) -> &mut dyn std::any::Any {
        self
    }
}
