// SPDX-License-Identifier: GPL-3.0-or-later

//! Compiled RSP blocks for local clock windows (feature `native-rsp`).
//!
//! A block starts at a PC with no pending delay slot and runs straight-line
//! local words, optionally ending with a branch or jump and its delay slot.
//! Scalar ALU work, DMEM loads and stores, branch decisions, links and
//! register targets run as generated code. A direct J needs only the exit.
//! Frequently reused code can also execute VMUD, VMAD, VMULF/U, VMACF/U, VADD,
//! VSUB, VADDC, VSUBC, VLT, VEQ, VNE, VGE, VCL, VCH, VCR, VMRG, bitwise logic,
//! VMOV, VSAR, contiguous vector transfers, LRV, LPV, LUV, MFC2, MTC2 and CFC2.
//! The generated code calls the vector unit for the remaining COP2 moves,
//! vector arithmetic and transfers in program order, with the same precomputed
//! timing in both plans. COP0 moves that only the RSP can notice run in a
//! block too: MFC0 of SP_STATUS, SP_DMA_FULL and SP_DMA_BUSY reads the local
//! chain's status input, and the DMA registers and the semaphore are calls.
//! Other COP0 operations, BREAK and refused words stay in the interpreter.
//! The block keeps the IMEM words it was built
//! from and runs only while IMEM still holds them, so microcode swaps keep
//! each program's blocks.
//!
//! Timing is exact and static: the block runs the [`Pipeline`] over its
//! words from the entry pipeline, pairing them as ordinary issue does, so
//! it knows how many RSP clocks it takes and the exit pipeline for each
//! branch outcome. It never ends inside a pair. A block runs only
//! when all its clocks fit in the local window. Its effects reach only the
//! RSP's own state and DMEM, which nothing else observes inside the window.
//!
//! The fast engine has no pipeline, so its blocks can go on past a branch that
//! isn't taken and past a direct jump. Each such piece is a segment. Frequently
//! reused code holds all of them, other code only the first. It finds the next
//! block by PC alone, in a table for the program that IMEM holds.

use super::Rsp;
use crate::rsp_pipeline::{Pipeline, PipelineKey, vector_compute};
use crate::rsp_vector::VectorUnit;
use crate::sp_dma::SpDma;
use crate::sp_memory::{ImemGeneration, SpLocalMemory};
use compiler::{Compiler, Job, Made};
use pinch64_native::CompileError;
use pinch64_native::rsp::{
    Alu, Banks, Comparison, CompiledBlock, Condition, Control, Host, Lane, Logic, Mark, MarkBanks,
    Operand, Operation, Outcome, ProductKind, Runner, Slice, Transfer, TransferKind, Vector,
    VectorByte, VectorOp, Width,
};

/// Words a block may hold before it ends at the next word. A branch or
/// jump found at this bound still takes its delay slot along.
const MAX_WORDS: usize = 48;
/// The same bound on the fast engine once a block goes on past a branch.
const MAX_UNTIMED_WORDS: usize = 64;
/// Shorter runs stay in the interpreter, where a call would cost more.
/// Also the minimum window to bother looking up a block. A two-word
/// block can take just one clock when the words pair.
const MIN_WORDS: usize = 2;
/// Before each build, discard every entry and all code once timed entries plus
/// code, compiled or not, reach this many, to bound host memory.
const MAX_ENTRIES: usize = 4096;
/// Compile the larger plan, with generated vector work and every segment,
/// only on the 2,048th actual run of the same code. A fit check that fails or
/// a new timing entry alone costs none.
const PROMOTION_RUNS: u16 = 2048;
/// Starts of a block that the fast engine interprets before it compiles the
/// block. New microcode brings over a hundred blocks at once, and compiling
/// them all at first sight can take longer than a video field. Starts of a
/// typical block cost less than its compilation up to here, and many blocks
/// never get there. A prepared plan waits as long.
const COLD_STARTS: u16 = 1024;
/// Programs whose starts the fast engine keeps. Microcode swaps a few overlays
/// in and out all the time.
const MAX_PROGRAMS: usize = 32;

/// Cumulative host work in local RSP windows, including any run-ahead.
/// Neither block clocks nor segment calls measure guest retirement coverage.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RspBlockStats {
    /// Whether local windows currently permit block execution.
    pub enabled: bool,
    /// Block runs whose generated code holds scalar work, at most one call
    /// per run. A block of only vector words and jumps makes none.
    pub segment_calls: u64,
    /// Block runs.
    pub runs: u64,
    /// RSP clocks those runs covered, or their words on the fast engine.
    pub clocks: u64,
    /// Words those runs executed, including direct jumps and discarded leads.
    pub block_words: u64,
    /// Blocks read from IMEM, once for each entry pipeline, including those
    /// that only record a refusal.
    pub builds: u64,
    /// Successful compilations, including replacements and plans without
    /// scalar work. Pipeline variants share the current plan.
    pub compiled: u64,
    /// Successful replacements included in `compiled`.
    pub promotions: u64,
    /// Generated VMUD, VMAD, VMULF/U, VMACF/U, VRCP(L) and VRSQ(L) words, including
    /// discarded leads.
    pub product_words: u64,
    /// Generated VADD, VSUB, VADDC and VSUBC words, including discarded leads.
    pub sum_words: u64,
    /// Generated VLT through VMRG words, including discarded leads.
    pub select_words: u64,
    /// Generated VAND through VNXOR words, including discarded leads.
    pub logic_words: u64,
    /// Generated VMOV, VSAR, VRCPH, VRSQH, MFC2, MTC2 and CFC2 words, including
    /// discarded leads.
    pub move_words: u64,
    /// Directly generated LWC2 and SWC2 words, including discarded leads.
    pub transfer_words: u64,
    /// Words blocks ran through core handlers: vector work, COP2 moves and
    /// local COP0 moves.
    pub interpreted: u64,
    /// Times the cache was discarded at its size bound.
    pub flushes: u64,
    /// Host time spent in compiler calls, including failed ones and any
    /// preparation. It varies between runs.
    pub compilation_ns: u64,
}

/// Cumulative RSP compiler work. Reading it takes constant time.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RspCompilationStats {
    /// Successful demand compilations, including replacements.
    pub compiled: u64,
    /// Host time in compiler calls, including failures and preparation.
    pub compilation_ns: u64,
}

/// Distinct word sequences in first-compiled order.
#[derive(Default)]
struct SpanRecord {
    spans: Vec<Box<[u32]>>,
    seen: std::collections::HashSet<Box<[u32]>>,
}

/// Plans prepared before use from known block word sequences.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RspPrepared {
    /// Sequences offered, apart from repeats of a waiting plan.
    pub spans: u64,
    /// Sequences compiled into waiting plans.
    pub compiled: u64,
    /// Sequences refused: too short or long, linking, not a block's covered
    /// words, not compilable, or past the bound of waiting plans.
    pub refused: u64,
    /// Waiting plans that a block took instead of compiling.
    pub used: u64,
    /// Host time spent preparing. It varies between runs.
    pub compilation_ns: u64,
}

/// Whether the plan for `word` depends on its address: a link writes the
/// return address. Branch and jump targets are block exits, not plan code.
fn links(word: u32) -> bool {
    match word >> 26 {
        0 => word & 63 == 0x09,
        1 => (word >> 16) & 31 >= 16,
        3 => true,
        _ => false,
    }
}

/// Whether `words` has the shape of a block's first segment: each one
/// compiles, and only the word before the last may be a branch or jump.
fn covered(words: &[u32]) -> bool {
    let mut operations = Vec::new();
    words
        .iter()
        .enumerate()
        .all(|(index, &word)| match decode(word, 0, &mut operations) {
            Word::Plain | Word::Interpreted => true,
            Word::Control(_) => index + 2 == words.len(),
            Word::Stop => false,
        })
}

/// The addresses of a block's words from `pc`. A jump leads to its target,
/// and a branch to the word after its slot.
fn addresses(pc: u16, words: &[u32]) -> impl Iterator<Item = (u16, u32)> {
    let (mut pc, mut jump) = (pc, None);
    words.iter().map(move |&word| {
        let at = pc;
        pc = jump.take().unwrap_or(sequential(at));
        if matches!(word >> 26, 2 | 3) {
            jump = Some((word << 2) as u16 & Rsp::PC_MASK);
        }
        (at, word)
    })
}

/// Successfully issued words on the CPU clock while tracking is enabled.
/// The four categories partition guest work. Pipeline waits, failed issues
/// and discarded run-ahead do not contribute to any of them. Neither do the
/// fast engine's single steps and passed poll laps.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RspIssueStats {
    /// Words lowered into generated segments, once per guest word.
    pub generated: u64,
    /// Vector instructions, COP2 moves and local COP0 moves run by ordinary
    /// handlers inside blocks.
    pub helpers: u64,
    /// Direct jumps resolved by a block's exit without generated operations.
    pub jumps: u64,
    /// Successful issues outside blocks, including local vector batches
    /// and skipped DPC_CURRENT poll laps.
    pub outside: u64,
    /// Pairs among the four categories above, counted once per shared clock.
    pub pairs: u64,
}

#[derive(Default)]
struct IssueTracking {
    counts: RspIssueStats,
    // A lead may be discarded and replayed. Roll back committed issue
    // attribution while keeping the host work of both attempts.
    before_lead: RspIssueStats,
}

impl IssueTracking {
    fn record(&mut self, work: &Work, pairs: u64) {
        let (generated, calls) = (work.generated(), u64::from(work.calls));
        self.counts.generated += generated;
        self.counts.helpers += calls;
        self.counts.jumps += u64::from(work.words) - generated - calls;
        self.counts.pairs += pairs;
    }
}

#[derive(Clone, Copy)]
enum Exit {
    /// A conditional branch to this PC.
    Branch(u16),
    /// An unconditional jump to this PC.
    Jump(u16),
    /// A jump to the recorded register value.
    Register,
}

/// A block's timing from one entry pipeline. Its code is compiled the first
/// time the block fits in a window.
struct Timed {
    /// Leading entry words the block runs.
    words: usize,
    /// RSP clocks from entry through the last issue, the same on both paths.
    clocks: u64,
    /// Complete pairs, independent of promotion.
    pairs: u64,
    targets: Targets,
    /// Compare each exit directly with the next block's entry. Both
    /// exits of an unconditional jump include the taken-slot wait.
    exits: [PipelineKey; 2],
    /// The position of its code in [`Blocks::code`], once compiled. Valid
    /// until [`Blocks::clear`], which drops this entry too.
    code: Option<usize>,
}

/// Where a segment leads, indexed by the generated condition. Only conditional
/// branches distinguish the outcomes. Register jumps supply their PC at run
/// time.
type Targets = [Option<u16>; 2];

fn target(targets: &Targets, outcome: Outcome) -> u16 {
    targets[usize::from(outcome.taken)].unwrap_or(outcome.target as u16 & Rsp::PC_MASK)
}

/// The straight-line words at a PC.
struct Span {
    /// The covered words, then any words that stopped the block. The latter
    /// give a later program that compiles further its own timed block. They
    /// include the word after a sequential exit, which decides whether the
    /// last covered word pairs.
    words: Vec<u32>,
    /// Where the block can end: after a branch or jump and its slot, or after
    /// its last covered word. Blocks of the fast engine go on to the next
    /// segment by themselves while the branch isn't taken and the window has
    /// room. Timed ones have one segment. None if nothing is covered.
    segments: Vec<Segment>,
}

struct Segment {
    /// Covered words up to here.
    words: usize,
    targets: Targets,
    /// Whether a branch or jump and its slot end it.
    controlled: bool,
    /// Whether it always jumps.
    unconditional: bool,
}

/// What the fast engine knows of one PC in one [`Program`].
#[derive(Clone, Copy)]
struct Start {
    /// Words of the first segment, which must fit for the block to run. A
    /// PC where no block is worth running never fits.
    words: u16,
    /// The position in [`Blocks::code`], or [`Self::UNSEEN`]'s.
    code: u16,
}

impl Start {
    const UNSEEN: Self = Self {
        words: 0,
        code: u16::MAX,
    };
    const NONE: Self = Self {
        words: u16::MAX,
        ..Self::UNSEEN
    };
}

const _: () = assert!(MAX_ENTRIES < Start::UNSEEN.code as usize);

/// One IMEM content and the blocks that start in it. A local block cannot
/// modify IMEM, so a chain needs no check between its blocks.
struct Program {
    imem: Box<[u8; 0x1000]>,
    /// The last generation seen with this content.
    held: ImemGeneration,
    starts: Box<[Start; 0x400]>,
}

struct Entry {
    pipeline_key: PipelineKey,
    /// The covered words, then any words that stopped the block.
    words: Box<[u32]>,
    /// The IMEM generation at which IMEM last held the words.
    held: ImemGeneration,
    /// `None` records that no block is worth running here.
    block: Option<Timed>,
}

impl Entry {
    /// A local block cannot modify IMEM or leave a pending slot. On the
    /// same generation the original start and stopping words still hold.
    /// Leave any miss, build or revalidation to the outer clock loop.
    fn ready(
        &self,
        generation: ImemGeneration,
        pipeline_key: PipelineKey,
        available: u64,
    ) -> Option<(&Timed, usize)> {
        if self.held != generation || self.pipeline_key != pipeline_key {
            return None;
        }
        let block = self.block.as_ref()?;
        if block.clocks > available {
            return None;
        }
        Some((block, block.code?))
    }
}

/// A word the generated code hands back to the core, in program order.
enum Call {
    /// Vector compute, which touches only the vector unit.
    Compute(fn(&mut VectorUnit, u32) -> bool, u32),
    /// LWC2 or SWC2 with the base register's value.
    Transfer(u32),
    /// A COP2 move with RT's value.
    Move(u32),
    /// A local COP0 move with RT's value.
    Control(u32),
    /// A group of shadow operations with up to two DMEM bases in transfer order.
    Camera(Box<[u32]>),
}

/// What a block's calls reach: the vector unit, SP memory and the SP registers
/// that only the RSP can notice.
struct BlockHost<'a> {
    vector: &'a mut VectorUnit,
    memory: &'a mut SpLocalMemory,
    dma: &'a mut SpDma,
    semaphore: &'a mut bool,
}

impl Host for BlockHost<'_> {
    type Calls = Vec<Call>;

    fn banks(&mut self) -> Banks<'_> {
        self.vector.banks(self.memory.dmem_mut())
    }

    fn marks(&mut self) -> Option<MarkBanks<'_>> {
        self.memory.camera.as_mut().map(|camera| camera.banks())
    }

    fn call(&mut self, calls: &Vec<Call>, index: u32, operand: u32) -> u32 {
        match calls[index as usize] {
            Call::Camera(ref words) => {
                let camera = self.memory.camera.as_mut().expect("camera plan");
                if camera.resting {
                    return 0;
                }
                // Only the low twelve bits participate in DMEM addressing.
                let mut pair = operand;
                for &word in words {
                    camera.step(word, pair);
                    if word >> 26 >= 0x20 {
                        pair >>= 16;
                    }
                }
                0
            }
            Call::Compute(function, word) => {
                let executed = function(self.vector, word);
                debug_assert!(executed, "a supported vector word");
                0
            }
            Call::Transfer(word) => {
                let transferred = super::transfer_vector(self.vector, self.memory, operand, word);
                debug_assert!(transferred, "a supported vector transfer");
                0
            }
            Call::Move(word) => {
                let moved = super::move_vector(self.vector, word, operand);
                debug_assert!(moved.is_some(), "a COP2 move");
                moved.flatten().unwrap_or(0)
            }
            Call::Control(word) => {
                let register = (word >> 11) & 31;
                let writes = word & 0x0080_0000 != 0;
                match (register, writes) {
                    (7, false) => u32::from(std::mem::replace(self.semaphore, true)),
                    (7, true) => {
                        *self.semaphore = false;
                        0
                    }
                    (_, false) => self.dma.read(4 * register).expect("a DMA register"),
                    (_, true) => {
                        let written = self.dma.write(4 * register, operand);
                        debug_assert!(written, "no transfer is queued");
                        0
                    }
                }
            }
        }
    }
}

/// Code for the covered words at one PC, shared by every entry pipeline.
/// One generated function runs them, calling the core for each [`Call`].
struct Plan {
    code: CompiledBlock,
    calls: Vec<Call>,
    /// What the code has done by the end of each segment.
    segments: Vec<Work>,
}

/// The words from a block's entry to the end of one segment.
#[derive(Clone, Copy, Default)]
struct Work {
    runs: u64,
    words: u8,
    // One guest word can emit several operations, or none.
    scalar: u8,
    calls: u8,
    products: u8,
    sums: u8,
    selections: u8,
    logic: u8,
    moves: u8,
    transfers: u8,
}

impl Work {
    /// Guest words the generated code runs without a call.
    fn generated(&self) -> u64 {
        [
            self.scalar,
            self.products,
            self.sums,
            self.selections,
            self.logic,
            self.moves,
            self.transfers,
        ]
        .map(u64::from)
        .iter()
        .sum()
    }
}

// Each counter covers disjoint words in one block, including a possible slot.
const _: () = assert!(MAX_UNTIMED_WORDS < u8::MAX as usize && MAX_WORDS <= MAX_UNTIMED_WORDS);

// Publication can fail for the entire host even for a valid plan.
// Keep the first refusal with this machine, outside the evictable cache.
#[derive(Default)]
struct Compilation {
    publication_failure: Option<String>,
    nanos: u64,
    /// Compiles for the fast engine, from its first request on.
    compiler: Option<Compiler>,
    /// Never use that thread.
    in_place: bool,
}

impl Compilation {
    /// Compile on this thread.
    fn attempt(&mut self, emit: impl FnOnce() -> Result<Plan, CompileError>) -> Option<Plan> {
        if self.publication_failure.is_some() {
            return None;
        }
        let begin = std::time::Instant::now();
        let result = emit();
        self.accept(result, begin.elapsed().as_nanos() as u64)
    }

    fn accept(&mut self, result: Result<Plan, CompileError>, nanos: u64) -> Option<Plan> {
        self.nanos += nanos;
        match result {
            Ok(plan) => Some(plan),
            Err(CompileError::Code(_)) => None,
            Err(CompileError::Publication(reason)) => {
                self.publication_failure.get_or_insert(reason);
                None
            }
        }
    }

    /// Compile on another thread, if the host has one to give and has not
    /// refused code before. [`Self::made`] returns the outcome.
    fn ask(&mut self, job: Job) -> bool {
        if self.in_place || self.publication_failure.is_some() {
            return false;
        }
        if self.compiler.is_none() {
            self.compiler = Compiler::start();
        }
        self.compiler
            .as_mut()
            .is_some_and(|compiler| compiler.ask(job))
    }

    #[inline]
    fn owed(&self) -> bool {
        self.compiler.as_ref().is_some_and(Compiler::owes)
    }

    /// One outcome of [`Self::ask`], if there is one by now or by waiting.
    fn made(&mut self, wait: bool) -> Option<Made> {
        self.compiler.as_mut()?.made(wait)
    }
}

/// How far the host has got with a block's code.
enum Stage {
    /// Starts left to the interpreter before the code is compiled.
    Cold(u16),
    /// Another thread compiles it.
    Asked,
    /// The host can't compile it.
    Refused,
    Ready(Plan),
}

struct Code {
    words: Box<[u32]>,
    /// The words of the first segment, all that the first plan has.
    first: usize,
    /// Where each segment leads. Only the fast engine asks here.
    targets: Box<[Targets]>,
    stage: Stage,
    until_promotion: u16,
}

impl Code {
    /// The plan to run now, if compiled. Called only after checking IMEM and
    /// the clock window, with no live call into this code.
    #[inline]
    fn plan(&mut self) -> Option<&mut Plan> {
        match &mut self.stage {
            Stage::Ready(plan) => Some(plan),
            _ => None,
        }
    }

    /// Whether this run earns the larger plan. Count host runs, including
    /// speculative leads.
    #[inline]
    fn earns_promotion(&mut self) -> bool {
        if self.until_promotion == 0 {
            return false;
        }
        self.until_promotion -= 1;
        self.until_promotion == 0
    }

    /// Run this first plan from now on.
    fn start_with(&mut self, plan: Plan) {
        let improves = |call: &Call| match *call {
            Call::Compute(_, word) => computation(word).is_some(),
            Call::Transfer(word) => transfer(word).is_some(),
            Call::Move(word) => scalar_move(word).is_some(),
            // A promoted plan updates marks in place.
            Call::Camera(_) => Vector::SUPPORTED,
            Call::Control(_) => false,
        };
        if self.first < self.words.len() || plan.calls.iter().any(improves) {
            self.until_promotion = PROMOTION_RUNS;
        }
        self.stage = Stage::Ready(plan);
    }

    // Try just once. A refusal keeps the original callable plan.
    fn promote(&mut self, plan: Option<Plan>, stats: &mut RspBlockStats) {
        if let Stage::Ready(first) = &mut self.stage
            && let Some(plan) = plan
        {
            first.add_work(stats);
            *first = plan;
            stats.compiled += 1;
            stats.promotions += 1;
        }
    }
}

pub(crate) struct Blocks {
    camera: bool,
    compilation: Compilation,
    /// Timed blocks by entry PC.
    entries: Vec<Vec<Entry>>,
    /// Blocks of the fast engine. The program last run is first.
    programs: Vec<Program>,
    code: Vec<Code>,
    /// The positions in `code` by entry PC.
    code_at: Vec<Vec<usize>>,
    count: usize,
    /// Whether the code is the fast engine's.
    untimed: bool,
    // Live plans contribute their runs and word counts on inspection.
    // Keep all other counters and the work of retired plans here.
    totals: RspBlockStats,
    tracking: Option<Box<IssueTracking>>,
    /// Plans compiled ahead of use, by their words, at most MAX_ENTRIES. A
    /// block takes one at most once, in place of a compilation; the cache
    /// never holds them. Disabling blocks frees them.
    prepared: std::collections::HashMap<Box<[u32]>, Plan>,
    prepared_counts: RspPrepared,
    /// Distinct link-free word sequences compiled on demand, in order.
    recorded: Option<SpanRecord>,
}

impl Default for Blocks {
    /// Disabled, except in unit tests: with the feature, every machine test
    /// that clocks a local window also runs blocks.
    fn default() -> Self {
        Self {
            camera: false,
            compilation: Compilation::default(),
            entries: Vec::new(),
            programs: Vec::new(),
            code: Vec::new(),
            code_at: Vec::new(),
            count: 0,
            untimed: false,
            tracking: None,
            prepared: std::collections::HashMap::new(),
            prepared_counts: RspPrepared::default(),
            recorded: None,
            totals: RspBlockStats {
                enabled: cfg!(test),
                ..Default::default()
            },
        }
    }
}

impl Blocks {
    pub(crate) fn set_enabled(&mut self, enabled: bool) {
        if self.totals.enabled == enabled {
            return;
        }
        self.totals.enabled = enabled;
        if !enabled {
            self.clear();
            self.prepared.clear();
        }
    }

    pub(crate) fn compile_in_place(&mut self) {
        self.compilation.in_place = true;
    }

    /// No blocks: the single-issue interpreter, as a test reference.
    #[cfg(test)]
    pub(crate) fn interpreter() -> Self {
        let mut blocks = Self::default();
        blocks.set_enabled(false);
        blocks
    }

    pub(crate) fn publication_failure(&self) -> Option<&str> {
        self.compilation.publication_failure.as_deref()
    }

    pub(crate) fn enable_issue_stats(&mut self) {
        self.tracking.get_or_insert_default();
    }

    pub(crate) fn issue_stats(&self) -> Option<RspIssueStats> {
        self.tracking.as_ref().map(|tracking| tracking.counts)
    }

    pub(crate) fn save_lead_issues(&mut self) {
        if let Some(tracking) = &mut self.tracking {
            tracking.before_lead = tracking.counts;
        }
    }

    pub(crate) fn discard_lead_issues(&mut self) {
        if let Some(tracking) = &mut self.tracking {
            tracking.counts = tracking.before_lead;
        }
    }

    #[inline]
    pub(crate) fn record_outside(&mut self, words: u64, pairs: u64) {
        if let Some(tracking) = &mut self.tracking {
            tracking.counts.outside += words;
            tracking.counts.pairs += pairs;
        }
    }

    /// Record the words of each link-free plan compiled on demand from here.
    pub(crate) fn record_spans(&mut self) {
        self.recorded.get_or_insert_default();
    }

    pub(crate) fn recorded_spans(&self) -> &[Box<[u32]>] {
        self.recorded.as_ref().map_or(&[], |record| &record.spans)
    }

    /// Compile initial plans for these word sequences before any block needs
    /// them. A block whose words equal one takes it instead of compiling,
    /// still behind the live IMEM checks of every entry.
    pub(crate) fn prepare(&mut self, spans: impl IntoIterator<Item = Box<[u32]>>) {
        let before = self.compilation.nanos;
        for words in spans {
            if self.prepared.contains_key(&words) {
                continue;
            }
            self.prepared_counts.spans += 1;
            // A branch and its slot can follow MAX_WORDS - 1 other words.
            let plan = self.prepared.len() < MAX_ENTRIES
                && (MIN_WORDS..=MAX_WORDS + 1).contains(&words.len())
                && !words.iter().any(|&word| links(word))
                && covered(&words);
            match plan.then(|| self.compilation.attempt(|| Plan::compile(0, &words, false))) {
                Some(Some(plan)) => {
                    self.prepared_counts.compiled += 1;
                    self.prepared.insert(words, plan);
                }
                _ => self.prepared_counts.refused += 1,
            }
        }
        self.prepared_counts.compilation_ns += self.compilation.nanos - before;
    }

    pub(crate) fn prepared(&self) -> RspPrepared {
        self.prepared_counts
    }

    pub(crate) fn compilation_stats(&self) -> RspCompilationStats {
        RspCompilationStats {
            compiled: self.totals.compiled,
            compilation_ns: self.compilation.nanos,
        }
    }

    pub(crate) fn stats(&self) -> RspBlockStats {
        let mut stats = self.totals;
        stats.compilation_ns = self.compilation.nanos;
        for code in &self.code {
            if let Stage::Ready(plan) = &code.stage {
                plan.add_work(&mut stats);
            }
        }
        stats
    }

    fn clear(&mut self) {
        self.totals = self.stats();
        self.entries.clear();
        self.programs.clear();
        self.code.clear();
        self.code_at.clear();
        self.count = 0;
        // What it still compiles is for the code dropped here.
        self.compilation.compiler = None;
    }

    /// Drop the other engine's blocks.
    fn select_mode(&mut self, untimed: bool, camera: bool) {
        // The prepared cache contains only the ordinary variant.
        if self.camera != camera {
            self.clear();
            self.camera = camera;
        }
        if self.untimed != untimed {
            self.clear();
            self.untimed = untimed;
        }
    }

    /// Make room for one entry and its code.
    fn reserve(&mut self) {
        if self.count >= MAX_ENTRIES {
            self.clear();
            self.totals.flushes += 1;
        }
        if self.code_at.is_empty() {
            let slots = usize::from(Rsp::PC_MASK >> 2) + 1;
            self.entries.resize_with(slots, Vec::new);
            self.code_at.resize_with(slots, Vec::new);
        }
    }

    /// Put the program that IMEM holds first.
    #[inline]
    fn select_program(&mut self, memory: &SpLocalMemory) {
        let held = memory.imem_generation();
        if self.programs.first().is_none_or(|first| first.held != held) {
            self.find_program(memory.imem(), held);
        }
    }

    #[cold]
    fn find_program(&mut self, imem: &[u8; 0x1000], held: ImemGeneration) {
        if let Some(position) = self.programs.iter().position(|known| *known.imem == *imem) {
            self.programs[..=position].rotate_right(1);
            self.programs[0].held = held;
        } else {
            self.programs.truncate(MAX_PROGRAMS - 1);
            let program = Program {
                imem: Box::new(*imem),
                held,
                starts: Box::new([Start::UNSEEN; 0x400]),
            };
            self.programs.insert(0, program);
        }
    }

    /// The position in `code` of the shared code for `words` at `pc`, not yet
    /// compiled when new. Positions last until [`Self::clear`].
    fn code(&mut self, pc: u16, words: &[u32], first: usize, targets: &[Targets]) -> usize {
        let index = usize::from(pc >> 2);
        if let Some(&found) = self.code_at[index]
            .iter()
            .find(|&&position| *self.code[position].words == *words)
        {
            return found;
        }
        self.count += 1;
        let position = self.code.len();
        self.code_at[index].push(position);
        self.code.push(Code {
            words: words.into(),
            first,
            targets: targets.into(),
            stage: Stage::Cold(if self.untimed { COLD_STARTS } else { 0 }),
            until_promotion: 0,
        });
        position
    }

    /// Whether the code at this position, about to start at `pc`, has a plan.
    /// Compile it once it has had its cold starts.
    fn start(&mut self, pc: u16, position: usize) -> bool {
        match &mut self.code[position].stage {
            Stage::Ready(_) => true,
            Stage::Asked | Stage::Refused => false,
            Stage::Cold(0) => self.compile(pc, position),
            Stage::Cold(starts) => {
                *starts -= 1;
                false
            }
        }
    }

    /// The plan starts with only the first segment. The fast engine goes on
    /// without it while another thread compiles. Whether it is ready now.
    #[cold]
    fn compile(&mut self, pc: u16, position: usize) -> bool {
        let code = &mut self.code[position];
        let segment = &code.words[..code.first];
        if !self.camera
            && let Some(plan) = self.prepared.remove(segment)
        {
            self.prepared_counts.used += 1;
            code.start_with(plan);
            return true;
        }
        if self.untimed
            && self.compilation.ask(Job {
                camera: self.camera,
                position,
                pc,
                words: segment.into(),
                promote: false,
            })
        {
            code.stage = Stage::Asked;
            return false;
        }
        let plan = self
            .compilation
            .attempt(|| Plan::lower(pc, segment, false, self.camera));
        self.first_plan(position, plan)
    }

    fn first_plan(&mut self, position: usize, plan: Option<Plan>) -> bool {
        let code = &mut self.code[position];
        let Some(plan) = plan else {
            // Leave it to the interpreter.
            code.stage = Stage::Refused;
            return false;
        };
        self.totals.compiled += 1;
        let segment = &code.words[..code.first];
        if let Some(record) = &mut self.recorded
            && !segment.iter().any(|&word| links(word))
            && record.seen.insert(segment.into())
        {
            record.spans.push(segment.into());
        }
        code.start_with(plan);
        true
    }

    /// Take over what the other thread has compiled by now, or `wait` for all
    /// that it has been asked for.
    #[cold]
    pub(crate) fn take_made(&mut self, wait: bool) {
        while let Some(made) = self.compilation.made(wait) {
            let plan = self.compilation.accept(made.result, made.nanos);
            if made.promote {
                self.code[made.position].promote(plan, &mut self.totals);
            } else {
                self.first_plan(made.position, plan);
            }
        }
    }
}

fn arithmetic(word: u32) -> Option<Vector> {
    if !Vector::SUPPORTED || !vector_compute(word) {
        return None;
    }
    let product = |kind| VectorOp::Product {
        kind,
        accumulate: word & 8 != 0,
    };
    let op = match word & 63 {
        0x00 | 0x08 => product(ProductKind::F),
        0x01 | 0x09 => product(ProductKind::U),
        0x04 | 0x0c => product(ProductKind::L),
        0x05 | 0x0d => product(ProductKind::M),
        0x06 | 0x0e => product(ProductKind::N),
        0x07 | 0x0f => product(ProductKind::H),
        0x10 => VectorOp::Add,
        0x11 => VectorOp::Subtract,
        0x14 => VectorOp::AddCarry,
        0x15 => VectorOp::SubtractCarry,
        0x1d => VectorOp::ReadAccumulator,
        0x20 => VectorOp::Compare(Comparison::Less),
        0x21 => VectorOp::Compare(Comparison::Equal),
        0x22 => VectorOp::Compare(Comparison::NotEqual),
        0x23 => VectorOp::Compare(Comparison::GreaterOrEqual),
        0x24 => VectorOp::ClipLow,
        0x25 => VectorOp::ClipHigh,
        0x26 => VectorOp::ClipReverse,
        0x27 => VectorOp::Merge,
        0x28 => VectorOp::Logic(Logic::And),
        0x29 => VectorOp::Logic(Logic::Nand),
        0x2a => VectorOp::Logic(Logic::Or),
        0x2b => VectorOp::Logic(Logic::Nor),
        0x2c => VectorOp::Logic(Logic::Xor),
        0x2d => VectorOp::Logic(Logic::Nxor),
        0x33 => VectorOp::Move,
        _ => return None,
    };
    Some(Vector {
        op,
        vd: ((word >> 6) & 31) as u8,
        vs: ((word >> 11) & 31) as u8,
        vt: ((word >> 16) & 31) as u8,
        element: ((word >> 21) & 15) as u8,
    })
}

/// Every vector word with a generated form.
fn computation(word: u32) -> Option<Vector> {
    arithmetic(word).or_else(|| division(word))
}

/// The words that use the divider. They have the fields of a VMOV. The
/// hybrid's regions copy only `arithmetic`, because their frames have no
/// divider.
fn division(word: u32) -> Option<Vector> {
    let square_root = word & 4 != 0;
    let op = match word & 63 {
        0x30 | 0x31 | 0x34 | 0x35 => VectorOp::Reciprocal {
            square_root,
            double: word & 1 != 0,
            mantissas: if square_root {
                &crate::rsp_divider::RECIPROCAL_SQUARE_ROOT
            } else {
                &crate::rsp_divider::RECIPROCAL
            },
        },
        0x32 | 0x36 => VectorOp::ReciprocalHigh,
        _ => return None,
    };
    let fields = arithmetic(word & !63 | 0x33)?;
    Some(Vector { op, ..fields })
}

/// LBV through LQV and their stores scale a signed seven-bit displacement
/// by their full width. LRV scales by sixteen, LPV and LUV by eight.
fn transfer(word: u32) -> Option<Transfer> {
    use TransferKind::*;
    let subtype = (word >> 11) & 31;
    let kind = match (word >> 26, subtype) {
        (0x32, 0..=4) => Load(1 << subtype),
        (0x3a, 0..=4) => Store(1 << subtype),
        (0x32, 5) => Lrv,
        (0x32, 6) => Lpv,
        (0x32, 7) => Luv,
        _ => return None,
    };
    if !kind.supported() {
        return None;
    }
    let scale = match kind {
        Load(bytes) | Store(bytes) => bytes,
        Lrv => 16,
        Lpv | Luv => 8,
    };
    let displacement = ((word << 25) as i32 >> 25) as i16;
    Some(Transfer {
        base: ((word >> 21) & 31) as u8,
        vector: ((word >> 16) & 31) as u8,
        element: ((word >> 7) & 15) as u8,
        offset: displacement * i16::from(scale),
        kind,
    })
}

/// CFC2 ignores the element field. Control register numbers alias every
/// four indices, and indices 2 and 3 both read VCE. CTC2 stays in the core.
fn scalar_move(word: u32) -> Option<Operation> {
    if !VectorByte::SUPPORTED || word >> 26 != 0x12 || word & 0x7f != 0 {
        return None;
    }
    let scalar = ((word >> 16) & 31) as u8;
    let byte = VectorByte {
        register: ((word >> 11) & 31) as u8,
        element: ((word >> 7) & 15) as u8,
    };
    match (word >> 21) & 31 {
        0 => Some(Operation::ReadVector {
            output: scalar,
            source: byte,
        }),
        2 => Some(Operation::ReadControl {
            output: scalar,
            source: match byte.register & 3 {
                0 => Control::Vco,
                1 => Control::Vcc,
                _ => Control::Vce,
            },
        }),
        4 => Some(Operation::WriteVector {
            input: scalar,
            destination: byte,
        }),
        _ => None,
    }
}

impl Plan {
    // A run executes every word up to the end of its last segment. Count it
    // there once, then expand host work on inspection or before losing the
    // plan. Committed issues still need to follow lead rollback in execution
    // order.
    fn add_work(&self, stats: &mut RspBlockStats) {
        for work in &self.segments {
            let words = |count: u8| work.runs * u64::from(count);
            stats.runs += work.runs;
            stats.block_words += words(work.words);
            if work.scalar != 0 {
                stats.segment_calls += work.runs;
            }
            stats.product_words += words(work.products);
            stats.sum_words += words(work.sums);
            stats.select_words += words(work.selections);
            stats.logic_words += words(work.logic);
            stats.move_words += words(work.moves);
            stats.transfer_words += words(work.transfers);
            stats.interpreted += words(work.calls);
        }
    }

    fn compile(pc: u16, words: &[u32], promote: bool) -> Result<Self, CompileError> {
        Self::lower(pc, words, promote, false)
    }
    fn lower(pc: u16, words: &[u32], promote: bool, camera: bool) -> Result<Self, CompileError> {
        let mut calls = Vec::new();
        let mut operations = Vec::new();
        let mut work = Work::default();
        let mut segments = Vec::new();
        // The end of the segment, once its branch or jump has been seen.
        let mut end = words.len();
        // Generated vector code updates marks beside each word. Without it
        // they take calls in groups.
        let inline = camera && promote && Vector::SUPPORTED;
        let grouped = camera && !inline;
        let mut group = CameraGroup::default();
        for (index, (word_pc, word)) in addresses(pc, words).enumerate() {
            if inline {
                match mark(word) {
                    Some(mark) => operations.extend(mark.map(Operation::Mark)),
                    None => {
                        operations.push(Operation::Call {
                            index: calls.len() as u32,
                            input: if word >> 26 >= 0x20 {
                                ((word >> 21) & 31) as u8
                            } else {
                                0
                            },
                            output: 0,
                        });
                        calls.push(Call::Camera([word].into()));
                    }
                }
            } else if grouped && word >> 26 >= 0x20 {
                group.address(operations.len(), ((word >> 21) & 31) as u8);
            }
            let before = operations.len();
            match decode(word, word_pc, &mut operations) {
                Word::Plain | Word::Control(_) => {
                    debug_assert!(operations.len() > before || word >> 26 == 2);
                    work.scalar += u8::from(operations.len() > before);
                    if matches!(word >> 26, 1..=7) || word >> 26 == 0 && matches!(word & 63, 8 | 9)
                    {
                        end = index + 2;
                    }
                }
                Word::Interpreted if promote && let Some(vector) = computation(word) => {
                    match vector.op {
                        VectorOp::Product { .. } => work.products += 1,
                        VectorOp::Add
                        | VectorOp::Subtract
                        | VectorOp::AddCarry
                        | VectorOp::SubtractCarry => work.sums += 1,
                        VectorOp::Compare(_)
                        | VectorOp::ClipLow
                        | VectorOp::ClipHigh
                        | VectorOp::ClipReverse
                        | VectorOp::Merge => work.selections += 1,
                        VectorOp::Logic(_) => work.logic += 1,
                        VectorOp::Reciprocal { .. } => work.products += 1,
                        VectorOp::Move | VectorOp::ReciprocalHigh | VectorOp::ReadAccumulator => {
                            work.moves += 1;
                        }
                    }
                    operations.push(Operation::Vector(vector));
                }
                Word::Interpreted if promote && let Some(op) = transfer(word) => {
                    operations.push(Operation::Transfer(op));
                    work.transfers += 1;
                }
                Word::Interpreted if promote && let Some(op) = scalar_move(word) => {
                    operations.push(op);
                    work.moves += 1;
                }
                Word::Interpreted => {
                    let rs = ((word >> 21) & 31) as u8;
                    let rt = ((word >> 16) & 31) as u8;
                    let (call, input, output) = if vector_compute(word) {
                        (Call::Compute(VectorUnit::function(word), word), 0, 0)
                    } else if matches!(word >> 26, 0x32 | 0x3a) {
                        (Call::Transfer(word), rs, 0)
                    } else {
                        let call = if word >> 26 == 0x10 {
                            Call::Control(word)
                        } else {
                            Call::Move(word)
                        };
                        // MFC0, MFC2 and CFC2 write RT.
                        if rs & 4 == 0 {
                            (call, 0, rt)
                        } else {
                            (call, rt, 0)
                        }
                    };
                    operations.push(Operation::Call {
                        index: calls.len() as u32,
                        input,
                        output,
                    });
                    calls.push(call);
                    work.calls += 1;
                }
                Word::Stop => unreachable!("a covered word"),
            }
            work.words += 1;
            let boundary = index + 1 == end;
            if grouped && (boundary || (group.second.is_some() && words[index + 1] >> 26 >= 0x20)) {
                group.finish(&words[..=index], &mut operations, &mut calls);
            }
            if boundary {
                segments.push(work);
                if end < words.len() {
                    operations.push(Operation::Boundary { needs: 0 });
                }
                end = words.len();
            }
        }
        // A block holds at least two words, and only J emits no operation.
        debug_assert!(!operations.is_empty());
        debug_assert_eq!(work.words as usize, words.len());
        // Each segment goes on only if the next one fits as a whole.
        let mut ends = segments.iter().skip(1).map(|work| work.words);
        for operation in &mut operations {
            if let Operation::Boundary { needs } = operation {
                *needs = ends.next().expect("a segment follows").into();
            }
        }
        let code = CompiledBlock::compile(&operations)?;
        Ok(Self {
            code,
            calls,
            segments,
        })
    }
}

/// How one IMEM word enters a block.
enum Word {
    Plain,
    /// A branch or jump; its delay slot follows.
    Control(Exit),
    /// Run by a core handler that the block's generated code calls.
    Interpreted,
    /// Not covered. The block ends before it.
    Stop,
}

/// Whether [`Rsp::step`] runs `word` without refusal when it is local and
/// not single-stepped: COP2 moves and vector work, LWC2 and SWC2, and the
/// COP0 moves in [`Rsp::local_word`].
fn interpreted(word: u32) -> bool {
    let rs = (word >> 21) & 31;
    match word >> 26 {
        0x10 => Rsp::local_word(word),
        0x12 => rs & 16 != 0 || (word & 0x7f == 0 && matches!(rs, 0 | 2 | 4 | 6)),
        0x32 | 0x3a => (word >> 11) & 31 <= 11,
        _ => false,
    }
}

fn sequential(pc: u16) -> u16 {
    pc.wrapping_add(4) & Rsp::PC_MASK
}

// Camera steps read only shadow state and the base of each memory
// instruction. Capture up to two bases at their original instructions,
// then update the shadow together. No callback spans a possible exit.
#[derive(Default)]
struct CameraGroup {
    start: usize,
    first: Option<(usize, u8)>,
    second: Option<(usize, u8)>,
}
impl CameraGroup {
    fn address(&mut self, slot: usize, input: u8) {
        if self.first.is_none() {
            self.first = Some((slot, input));
        } else {
            debug_assert!(self.second.is_none());
            self.second = Some((slot, input));
        }
    }
    fn finish(&mut self, prefix: &[u32], operations: &mut Vec<Operation>, calls: &mut Vec<Call>) {
        let words = camera_words(&prefix[self.start..]);
        self.start = prefix.len();
        if words.is_empty() {
            debug_assert!(self.first.is_none());
            return;
        }
        let index = calls.len() as u32;
        let (at, input) = self.first.take().unwrap_or((operations.len(), 0));
        if let Some((last, second)) = self.second.take() {
            // Insert from right to left so both positions still refer
            // to the original operations.
            operations.insert(
                last,
                Operation::CallPair {
                    index,
                    input: second,
                },
            );
            operations.insert(at, Operation::SaveBase(input));
        } else {
            operations.insert(
                at,
                Operation::Call {
                    index,
                    input,
                    output: 0,
                },
            );
        }
        calls.push(Call::Camera(words));
    }
}

// Shadow arithmetic reads register masks, never the numerical guest
// operands. Branches without links and in-place scalar immediates have
// no shadow effect. Vector results overwritten before use can also go,
// provided the accumulator slices they write are dead as well.
fn camera_words(words: &[u32]) -> Box<[u32]> {
    let mut live = u64::MAX;
    let mut kept = Vec::new();
    const LOW: u64 = 1 << 32;
    const ALL: u64 = 7 << 32;
    for &word in words.iter().rev() {
        let op = word >> 26;
        let reg = |n: u32| (word >> n) & 31;
        let (rs, rt, rd) = (reg(21), reg(16), reg(11));
        match op {
            0 if rd == 0 || word & 63 == 8 => continue,
            1 if rt < 16 => continue,
            2 | 4..=7 => continue,
            8..=14 if rt == rs || rt == 0 => continue,
            15 if rt == 0 => continue,
            16 if rs != 0 => continue,
            18 if rs >= 16 => {
                let f = word & 63;
                if matches!(f, 0x37 | 0x3f) {
                    continue;
                }
                if f < 0x30 {
                    let writes = 1 << reg(6)
                        | match f {
                            0..=15 => ALL,
                            0x1d => 0,
                            _ => LOW,
                        };
                    if live & writes == 0 {
                        continue;
                    }
                    live &= !writes;
                    live |= (1 << rd) | (1 << rt);
                    if matches!(f, 2 | 8..=15 | 0x1d) {
                        live |= ALL;
                    }
                } else {
                    // Reciprocal and move operations write partial lanes.
                    live = u64::MAX;
                }
            }
            // Transfers, scalar moves and transposes can expose any lane.
            18 | 0x32 | 0x3a => live = u64::MAX,
            _ => {}
        }
        kept.push(word);
    }
    kept.reverse();
    kept.into()
}

/// The update of the camera's marks for `word`, as [`Camera::step`] makes it.
/// The inner option is empty for a word without one, the outer for a word that
/// takes a call.
///
/// [`Camera::step`]: super::camera::Camera::step
fn mark(word: u32) -> Option<Option<Mark>> {
    let field = |shift: u32| ((word >> shift) & 31) as u8;
    let (rs, rt, rd) = (field(21), field(16), field(11));
    let join = |output, left, right| {
        // A register joined with itself or with register zero stays as it is.
        let same = (left == output || left == 0) && (right == output || right == 0);
        let kept = same && (left == output || right == output);
        (output != 0 && !kept).then_some(Mark::Join {
            output,
            left,
            right,
        })
    };
    let offset = word as i16;
    let width = match (word >> 26) & 3 {
        0 => Width::Byte,
        1 => Width::Halfword,
        _ => Width::Word,
    };
    Some(match word >> 26 {
        0 => match word & 63 {
            9 => join(rd, 0, 0),
            0..=7 | 32.. => join(rd, rs, rt),
            _ => None,
        },
        1 if matches!(rt, 16 | 17) => join(31, 0, 0),
        3 => join(31, 0, 0),
        8..=14 => join(rt, rs, 0),
        15 => join(rt, 0, 0),
        0x10 if rs == 0 => join(rt, 0, 0),
        0x20 | 0x21 | 0x23..=0x25 | 0x27 => (rt != 0).then_some(Mark::Load {
            output: rt,
            base: rs,
            offset,
            width,
        }),
        0x28 | 0x29 | 0x2b => Some(Mark::Store {
            source: rt,
            base: rs,
            offset,
            width,
        }),
        0x32 | 0x3a => Some(Mark::Transfer(transfer(word)?)),
        0x12 if rs < 16 => match scalar_move(word)? {
            Operation::ReadVector { output, source } => {
                (output != 0).then_some(Mark::ReadVector { output, source })
            }
            Operation::ReadControl { output, source } => {
                (output != 0).then_some(Mark::ReadControl { output, source })
            }
            Operation::WriteVector { input, destination } => {
                Some(Mark::WriteVector { input, destination })
            }
            _ => return None,
        },
        0x12 => vector_mark(word),
        _ => None,
    })
}

/// Products replace the accumulator. Multiply-adds depend on its earlier
/// slices and carry between them. Everything else replaces the low slice.
fn vector_mark(word: u32) -> Option<Mark> {
    use Slice::{Clear, Join, Keep};
    let field = |shift: u32| ((word >> shift) & 31) as u8;
    let (vt, vs, vd) = (field(16), field(11), field(6));
    let element = field(21) & 15;
    let function = word & 63;
    let spread = |sources, accumulator, high, low, output| {
        Some(Mark::Vector {
            vd,
            vs,
            vt,
            element,
            sources,
            accumulator,
            high,
            low,
            output,
        })
    };
    let lane = |kind| {
        Some(Mark::Lane {
            kind,
            vd,
            lane: vs & 7,
            vt,
            element,
        })
    };
    match function {
        0x37 | 0x3f => None,
        0x1d => Some(Mark::ReadAccumulator { vd, element }),
        0x33 => lane(Lane::Move),
        0x32 | 0x36 => lane(Lane::High),
        0x31 | 0x35 => lane(Lane::Double),
        0x30 | 0x34 => lane(Lane::Single),
        0..=15 => spread(
            function != 11,
            matches!(function, 2 | 8..=15),
            if function == 4 { Clear } else { Join },
            match function {
                3 | 7 => Clear,
                11 | 15 => Keep,
                _ => Join,
            },
            Join,
        ),
        // A register without itself is zero whatever it held.
        0x2c if vs == vt && element <= 1 => spread(false, false, Keep, Clear, Clear),
        0x12 | 0x16..=0x1c | 0x1e | 0x1f | 0x2e | 0x2f | 0x38..=0x3e => {
            spread(true, false, Keep, Join, Clear)
        }
        _ => spread(true, false, Keep, Join, Join),
    }
}

/// Append the operations for `word` at `pc` and classify it. Mirrors
/// [`Rsp::step`] for every covered encoding; anything else stops.
fn decode(word: u32, pc: u16, operations: &mut Vec<Operation>) -> Word {
    let opcode = word >> 26;
    let rs = ((word >> 21) & 31) as u8;
    let rt = ((word >> 16) & 31) as u8;
    let rd = ((word >> 11) & 31) as u8;
    let shift = (word >> 6) & 31;
    let immediate = u32::from(word as u16);
    let offset = word as i16;
    let slot_pc = sequential(pc);
    let link_pc = u32::from(sequential(slot_pc));
    let alu = |output, alu, left, right| Operation::Alu {
        output,
        alu,
        left,
        right,
    };
    let register = Operand::Register;
    let immediate_operand = Operand::Immediate;
    let link = |output| alu(output, Alu::Or, register(0), immediate_operand(link_pc));
    let load = |width, signed| Operation::Load {
        output: rt,
        base: rs,
        offset,
        width,
        signed,
    };
    let store = |width| Operation::Store {
        source: rt,
        base: rs,
        offset,
        width,
    };
    let operation = match opcode {
        0 => {
            let rs_is_zero = rs == 0;
            let function = word & 63;
            match function {
                0x08 if word & 0x001f_ffc0 == 0 => {
                    operations.push(Operation::Target { register: rs });
                    return Word::Control(Exit::Register);
                }
                0x09 if word & 0x001f_07c0 == 0 => {
                    // The target reads RS before the link can overwrite it.
                    operations.extend([Operation::Target { register: rs }, link(rd)]);
                    return Word::Control(Exit::Register);
                }
                0x00 | 0x02 | 0x03 if rs_is_zero => {
                    let operation = match function {
                        0x00 => Alu::ShiftLeft,
                        0x02 => Alu::ShiftRightLogical,
                        _ => Alu::ShiftRightArithmetic,
                    };
                    alu(rd, operation, register(rt), immediate_operand(shift))
                }
                0x04 | 0x06 | 0x07 if shift == 0 => {
                    let operation = match function {
                        0x04 => Alu::ShiftLeft,
                        0x06 => Alu::ShiftRightLogical,
                        _ => Alu::ShiftRightArithmetic,
                    };
                    alu(rd, operation, register(rt), register(rs))
                }
                0x20..=0x27 | 0x2a | 0x2b if shift == 0 => {
                    let operation = match function {
                        0x20 | 0x21 => Alu::Add,
                        0x22 | 0x23 => Alu::Subtract,
                        0x24 => Alu::And,
                        0x25 => Alu::Or,
                        0x26 => Alu::Xor,
                        0x27 => Alu::Nor,
                        0x2a => Alu::SignedLessThan,
                        _ => Alu::UnsignedLessThan,
                    };
                    alu(rd, operation, register(rs), register(rt))
                }
                _ => return Word::Stop,
            }
        }
        2 | 3 => {
            if opcode == 3 {
                operations.push(link(31));
            }
            return Word::Control(Exit::Jump((word << 2) as u16 & Rsp::PC_MASK));
        }
        1 | 4..=7 => {
            let condition = match (opcode, rt) {
                (1, 0 | 16) => Condition::LessThanZero,
                (1, 1 | 17) => Condition::GreaterEqualZero,
                (4, _) => Condition::Equal,
                (5, _) => Condition::NotEqual,
                (6, 0) => Condition::LessEqualZero,
                (7, 0) => Condition::GreaterThanZero,
                _ => return Word::Stop,
            };
            // The decision reads its registers before the link.
            operations.push(Operation::Decide {
                condition,
                left: rs,
                right: if opcode >= 4 { rt } else { 0 },
            });
            if opcode == 1 && rt >= 16 {
                operations.push(link(31));
            }
            let target = slot_pc.wrapping_add((i32::from(offset) * 4) as u16) & Rsp::PC_MASK;
            return Word::Control(Exit::Branch(target));
        }
        8 | 9 => alu(
            rt,
            Alu::Add,
            register(rs),
            immediate_operand(offset as i32 as u32),
        ),
        0x0a => alu(
            rt,
            Alu::SignedLessThan,
            register(rs),
            immediate_operand(offset as i32 as u32),
        ),
        0x0b => alu(
            rt,
            Alu::UnsignedLessThan,
            register(rs),
            immediate_operand(offset as i32 as u32),
        ),
        0x0c => alu(rt, Alu::And, register(rs), immediate_operand(immediate)),
        0x0d => alu(rt, Alu::Or, register(rs), immediate_operand(immediate)),
        0x0e => alu(rt, Alu::Xor, register(rs), immediate_operand(immediate)),
        0x0f if rs == 0 => alu(rt, Alu::Or, register(0), immediate_operand(immediate << 16)),
        // MFC0 of SP_STATUS, and of the two of its bits that SP_DMA_FULL and
        // SP_DMA_BUSY repeat.
        0x10 if rs == 0 && matches!(rd, 4..=6) && word & 0x7ff == 0 => {
            let read = Operation::ReadStatus { output: rt };
            if rd == 4 {
                read
            } else {
                let bit = immediate_operand(if rd == 5 { 3 } else { 2 });
                let shift = alu(rt, Alu::ShiftRightLogical, register(rt), bit);
                operations.extend([read, shift]);
                alu(rt, Alu::And, register(rt), immediate_operand(1))
            }
        }
        0x20 => load(Width::Byte, true),
        0x21 => load(Width::Halfword, true),
        0x23 | 0x27 => load(Width::Word, false),
        0x24 => load(Width::Byte, false),
        0x25 => load(Width::Halfword, false),
        0x28 => store(Width::Byte),
        0x29 => store(Width::Halfword),
        0x2b => store(Width::Word),
        _ if interpreted(word) => return Word::Interpreted,
        _ => return Word::Stop,
    };
    operations.push(operation);
    Word::Plain
}

/// Keep BREAK and the COP0 moves that others could notice away from the
/// cache lookup. The local driver also limits vector-compute starts to
/// immediate block successors.
#[inline]
pub(super) fn may_start(word: u32) -> bool {
    Rsp::local_word(word)
}

/// Issue `word` at `pc` from `pipeline` as the CPU-retirement clock would,
/// returning the clocks it took. The second word of a pair takes none.
fn issue(pipeline: &mut Pipeline, word: u32, pc: u16, next: Option<u32>, taken_slot: bool) -> u64 {
    if pipeline.owes_second() {
        *pipeline = pipeline
            .prepare(word, pc, next, taken_slot)
            .expect("an owed second word issues at once");
        return 0;
    }
    let mut clocks = 1;
    loop {
        if let Some(issued) = pipeline.prepare(word, pc, next, taken_slot) {
            *pipeline = issued;
            return clocks;
        }
        clocks += 1;
    }
}

/// Read a block at the PC, for one segment or, `onward`, as many as it can hold.
fn span(rsp: &Rsp, onward: bool) -> Span {
    let mut words = Vec::new();
    let mut covered = 0;
    let mut segments: Vec<Segment> = Vec::new();
    let mut pc = rsp.pc;
    let mut seen = [false; Rsp::PC_MASK as usize / 4 + 1];
    let mut operations = Vec::new();
    loop {
        let word = rsp.memory.instruction(pc);
        let most = if segments.is_empty() {
            MAX_WORDS
        } else {
            MAX_UNTIMED_WORDS
        };
        if words.len() >= most {
            words.push(word);
            break;
        }
        seen[usize::from(pc >> 2)] = true;
        match decode(word, pc, &mut operations) {
            Word::Plain | Word::Interpreted => {
                words.push(word);
                covered = words.len();
                pc = sequential(pc);
            }
            Word::Control(exit) => {
                let slot_pc = sequential(pc);
                let slot = rsp.memory.instruction(slot_pc);
                words.extend([word, slot]);
                if !matches!(
                    decode(slot, slot_pc, &mut operations),
                    Word::Plain | Word::Interpreted
                ) {
                    // Leave the branch, its uncovered slot, and the
                    // interpreter's refusal of a branch in a slot alone.
                    break;
                }
                seen[usize::from(slot_pc >> 2)] = true;
                covered = words.len();
                let after = sequential(slot_pc);
                let (targets, next) = match exit {
                    Exit::Branch(target) => ([Some(after), Some(target)], Some(after)),
                    Exit::Jump(target) => ([Some(target); 2], Some(target)),
                    Exit::Register => ([None; 2], None),
                };
                segments.push(Segment {
                    words: covered,
                    targets,
                    controlled: true,
                    unconditional: !matches!(exit, Exit::Branch(_)),
                });
                match next {
                    // Don't unroll a loop.
                    Some(next) if onward && !seen[usize::from(next >> 2)] => pc = next,
                    _ => break,
                }
            }
            Word::Stop => {
                words.push(word);
                break;
            }
        }
    }
    if covered > segments.last().map_or(0, |last| last.words) {
        segments.push(Segment {
            words: covered,
            targets: [Some(pc); 2],
            controlled: false,
            unconditional: false,
        });
    }
    Span { words, segments }
}

fn build(rsp: &Rsp, pipeline: &Pipeline) -> Entry {
    let Span { words, segments } = span(rsp, false);
    let block = segments
        .first()
        .map(|segment| time(rsp.pc, &words, segment, pipeline))
        .filter(|block| block.words >= MIN_WORDS);
    Entry {
        pipeline_key: pipeline.key(),
        words: words.into_boxed_slice(),
        held: rsp.memory.imem_generation(),
        block,
    }
}

/// Issue the segment's words from `pipeline`.
fn time(pc: u16, words: &[u32], segment: &Segment, pipeline: &Pipeline) -> Timed {
    let (mut covered, mut targets) = (segment.words, segment.targets);
    let mut exit_pipeline = *pipeline;
    let mut clocks = 0;
    let mut pairs = 0;
    let mut word_pc = pc;
    let body = covered - usize::from(segment.controlled);
    for index in 0..body {
        let before = exit_pipeline;
        let next = words.get(index + 1).copied();
        let cost = issue(&mut exit_pipeline, words[index], word_pc, next, false);
        if exit_pipeline.owes_second() && index + 1 == body {
            // The last word pairs with one the block leaves out.
            // Leave both to the interpreter, which issues them in
            // one clock.
            exit_pipeline = before;
            (covered, targets) = (index, [Some(word_pc); 2]);
            break;
        }
        clocks += cost;
        pairs += u64::from(cost == 0);
        word_pc = sequential(word_pc);
    }
    let mut pipelines = [exit_pipeline; 2];
    if segment.controlled {
        let [otherwise, taken] = &mut pipelines;
        let slot = words[body];
        let slot_clocks = issue(otherwise, slot, word_pc, None, segment.unconditional);
        debug_assert!(slot_clocks > 0);
        // The taken-slot idle advances history and affects pairing
        // at the target, but does not change the slot's own cost.
        let taken_clocks = issue(taken, slot, word_pc, None, true);
        debug_assert_eq!(slot_clocks, taken_clocks);
        clocks += slot_clocks;
    }
    Timed {
        words: covered,
        clocks,
        pairs,
        targets,
        exits: pipelines.map(|pipeline| pipeline.key()),
        code: None,
    }
}

impl Rsp {
    fn holds(&self, words: &[u32]) -> bool {
        addresses(self.pc, words).all(|(pc, word)| self.memory.instruction(pc) == word)
    }

    /// Run the block at the PC and any ready successors that fit in
    /// `available`. Returns their total clocks. The caller established
    /// that no delay slot is pending and the window is local.
    #[inline]
    pub(super) fn try_block(&mut self, blocks: &mut Blocks, available: u64) -> Option<u64> {
        if !self.may_enter(blocks, available) {
            return None;
        }
        blocks.select_mode(false, self.memory.camera.as_ref().is_some_and(|c| c.live()));
        let mut index = usize::from(self.pc >> 2);
        let generation = self.memory.imem_generation();
        let found = blocks.entries.get_mut(index).and_then(|entries| {
            entries.iter_mut().position(|entry| {
                if entry.pipeline_key != self.pipeline.key() {
                    return false;
                }
                if entry.held != generation {
                    if !self.holds(&entry.words) {
                        return false;
                    }
                    entry.held = generation;
                }
                true
            })
        });
        let position = match found {
            Some(position) => position,
            // New timing entries could evict usable code we cannot replace.
            None if blocks.publication_failure().is_some() => return None,
            None => {
                blocks.reserve();
                blocks.count += 1;
                blocks.totals.builds += 1;
                blocks.entries[index].push(build(self, &self.pipeline));
                blocks.entries[index].len() - 1
            }
        };
        // Keep the most recent pipeline and IMEM match first. Only the code
        // positions are shared across entries, so no reference follows the move.
        if position != 0 {
            blocks.entries[index].swap(0, position);
        }
        let entry = &blocks.entries[index][0];
        let block = entry.block.as_ref()?;
        if block.clocks > available {
            return None;
        }
        let mut code = match block.code {
            Some(code) => code,
            None => {
                let words = entry.words[..block.words].to_vec();
                let code = blocks.code(self.pc, &words, words.len(), &[]);
                let compiled = blocks.start(self.pc, code);
                let block = &mut blocks.entries[index][0].block;
                if !compiled {
                    // Leave an uncompilable block to the interpreter.
                    *block = None;
                    return None;
                }
                block.as_mut()?.code = Some(code);
                code
            }
        };
        let mut block = blocks.entries[index][0].block.as_ref()?;
        let status = self.block_status();
        let mut elapsed = 0;
        let mut pc = self.pc;
        let mut host = BlockHost {
            vector: &mut self.vector,
            memory: &mut self.memory,
            dma: &mut self.dma,
            semaphore: &mut self.semaphore,
        };
        let mut runner = Runner::new(&mut self.registers, &mut host, status);
        let exit = loop {
            let shared = &mut blocks.code[code];
            if shared.earns_promotion() {
                let plan = blocks
                    .compilation
                    .attempt(|| Plan::lower(pc, &shared.words, true, blocks.camera));
                shared.promote(plan, &mut blocks.totals);
            }
            let plan = shared.plan().expect("an entry names only compiled code");
            let outcome = runner.run(&plan.code, &plan.calls, 0);
            let work = &mut plan.segments[0];
            work.runs += 1;
            pc = target(&block.targets, outcome);
            if let Some(tracking) = &mut blocks.tracking {
                tracking.record(work, block.pairs);
            }
            elapsed += block.clocks;
            let exit = block.exits[usize::from(outcome.taken)];
            let remaining = available - elapsed;
            if remaining < MIN_WORDS as u64 {
                break exit;
            }

            index = usize::from(pc >> 2);
            let Some(ready) = blocks.entries[index]
                .first()
                .and_then(|entry| entry.ready(generation, exit, remaining))
            else {
                break exit;
            };
            (block, code) = ready;
        };
        self.leave_blocks(blocks, pc, exit.pipeline(), elapsed);
        Some(elapsed)
    }

    /// [`Self::try_block`] for the fast engine, whose clocks are words.
    #[inline]
    pub(super) fn try_untimed_block(&mut self, blocks: &mut Blocks, words: u64) -> Option<u64> {
        if !self.may_enter(blocks, words) {
            return None;
        }
        blocks.select_mode(true, self.memory.camera.as_ref().is_some_and(|c| c.live()));
        if blocks.compilation.owed() {
            blocks.take_made(false);
        }
        blocks.select_program(&self.memory);
        let words = u16::try_from(words).unwrap_or(u16::MAX).min(u16::MAX - 1);
        let start = blocks.programs[0].starts[usize::from(self.pc >> 2)];
        if start.words > words {
            return None;
        }
        let code = match usize::from(start.code) {
            code if code < blocks.code.len() => code,
            _ => self.find_code(blocks, words)?,
        };
        if !blocks.start(self.pc, code) {
            return None;
        }
        let starts = &blocks.programs[0].starts;
        let status = self.block_status();
        let mut left = words;
        let mut pc = self.pc;
        let mut host = BlockHost {
            vector: &mut self.vector,
            memory: &mut self.memory,
            dma: &mut self.dma,
            semaphore: &mut self.semaphore,
        };
        let mut runner = Runner::new(&mut self.registers, &mut host, status);
        loop {
            let start = starts[usize::from(pc >> 2)];
            if start.words > left {
                break;
            }
            let position = usize::from(start.code);
            let Some(code) = blocks.code.get_mut(position) else {
                break;
            };
            if code.earns_promotion() {
                let asked = blocks.compilation.ask(Job {
                    camera: blocks.camera,
                    position,
                    pc,
                    words: code.words.clone(),
                    promote: true,
                });
                if !asked {
                    let plan = blocks
                        .compilation
                        .attempt(|| Plan::lower(pc, &code.words, true, blocks.camera));
                    code.promote(plan, &mut blocks.totals);
                }
            }
            let Some(plan) = code.plan() else {
                break;
            };
            let outcome = runner.run(&plan.code, &plan.calls, left.into());
            let segment = outcome.segment as usize;
            let work = &mut plan.segments[segment];
            work.runs += 1;
            left -= u16::from(work.words);
            if let Some(tracking) = &mut blocks.tracking {
                tracking.record(work, 0);
            }
            pc = target(&code.targets[segment], outcome);
        }
        let ran = u64::from(words - left);
        self.leave_blocks(blocks, pc, Pipeline::default(), ran);
        Some(ran)
    }

    /// Read the block at the PC into the first program. Returns its position
    /// in the code if it fits.
    #[cold]
    fn find_code(&self, blocks: &mut Blocks, available: u16) -> Option<usize> {
        let index = usize::from(self.pc >> 2);
        // Programs often share code, and some differ only in words that never
        // run. The longest known block will do, even where this program's
        // could go on further.
        let known = blocks.code_at.get(index).and_then(|positions| {
            positions
                .iter()
                .copied()
                .filter(|&position| self.holds(&blocks.code[position].words))
                .max_by_key(|&position| blocks.code[position].words.len())
        });
        let code = known.or_else(|| {
            blocks.reserve();
            // That may have dropped the program.
            blocks.select_program(&self.memory);
            blocks.totals.builds += 1;
            let Span { words, segments } = span(self, true);
            let first = segments.first().map_or(0, |segment| segment.words);
            let covered = segments.last().map_or(0, |segment| segment.words);
            let targets: Vec<_> = segments.iter().map(|segment| segment.targets).collect();
            (first >= MIN_WORDS).then(|| blocks.code(self.pc, &words[..covered], first, &targets))
        });
        let start = code.map_or(Start::NONE, |code| Start {
            words: blocks.code[code].first as u16,
            code: code as u16,
        });
        blocks.programs[0].starts[index] = start;
        code.filter(|_| start.words <= available)
    }

    /// Blocks take the DMA registers as idle.
    fn may_enter(&self, blocks: &Blocks, available: u64) -> bool {
        debug_assert!(self.resume_pc.is_none() && !self.taken_slot);
        debug_assert!(!self.pipeline.owes_second());
        debug_assert!(may_start(self.memory.instruction(self.pc)));
        blocks.totals.enabled && available >= MIN_WORDS as u64 && !self.dma_active()
    }

    /// SP_STATUS for a chain of blocks.
    /// The local calls can see the vector unit and DMEM, but no
    /// observer needs the exit PC or pipeline until the chain returns.
    /// No status writes, single-step, BREAK or DMA in a local chain.
    /// A CPU write ends a lead and the next entry samples again.
    fn block_status(&self) -> u32 {
        u32::from(self.status())
    }

    fn leave_blocks(&mut self, blocks: &mut Blocks, pc: u16, pipeline: Pipeline, clocks: u64) {
        self.pc = pc;
        self.pipeline = pipeline;
        self.publication_owed = false;
        blocks.totals.clocks += clocks;
    }
}

mod compiler;
#[cfg(test)]
mod tests;
