// SPDX-License-Identifier: GPL-3.0-or-later

//! Compiled RSP blocks for local clock windows (feature `native-rsp`).
//!
//! A block starts at a PC with no pending delay slot and runs straight-line
//! local words, optionally ending with a branch or jump and its delay slot.
//! Scalar ALU work, DMEM loads and stores, branch decisions, links and
//! register targets run as generated code. A direct J needs only the exit.
//! Frequently reused code can also execute VMUD, VMAD, VMULF, VMACF, VADD,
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
//! reused code holds all of them, other code only the first.

use super::Rsp;
use crate::rsp_pipeline::{Pipeline, PipelineKey, vector_compute};
use crate::rsp_vector::VectorUnit;
use crate::sp_dma::SpDma;
use crate::sp_memory::{ImemGeneration, SpLocalMemory};
use pinch64_native::CompileError;
use pinch64_native::rsp::{
    Alu, Banks, Comparison, CompiledBlock, Condition, Control, Host, Logic, Operand, Operation,
    ProductKind, Transfer, TransferKind, Vector, VectorByte, VectorOp, Width,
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
/// Before each build, discard every entry and all code once entries plus
/// compiled code reach this many, to bound host memory.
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
    /// Entries built, including those that only record a refusal.
    pub builds: u64,
    /// Successful compilations, including replacements and plans without
    /// scalar work. Pipeline variants share the current plan.
    pub compiled: u64,
    /// Successful replacements included in `compiled`.
    pub promotions: u64,
    /// Generated VMUD, VMAD, VMULF and VMACF words, including discarded leads.
    pub product_words: u64,
    /// Generated VADD, VSUB, VADDC and VSUBC words, including discarded leads.
    pub sum_words: u64,
    /// Generated VLT through VMRG words, including discarded leads.
    pub select_words: u64,
    /// Generated VAND through VNXOR words, including discarded leads.
    pub logic_words: u64,
    /// Generated VMOV, VSAR, MFC2, MTC2 and CFC2 words, including discarded leads.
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

#[derive(Clone, Copy)]
enum Exit {
    /// A conditional branch to this PC.
    Branch(u16),
    /// An unconditional jump to this PC.
    Jump(u16),
    /// A jump to the recorded register value.
    Register,
}

/// A block's timing from one entry pipeline. With the pipeline model, code
/// is compiled the first time the block fits in a window.
///
/// The fast engine has no pipeline. There a word takes one clock, blocks are
/// compiled for entry and exit with an empty one, and only after
/// [`COLD_STARTS`].
struct Timed {
    /// RSP clocks of the first segment, which must fit for the block to run.
    clocks: u64,
    /// The block's segments. Timed blocks have one, and code that has not run
    /// often holds only the first.
    segments: Box<[Segment]>,
    /// The position of its code in the PC slot's [`Blocks::code`], once
    /// compiled. Valid until [`Blocks::clear`], which drops this entry too.
    code: Option<usize>,
    /// Starts left to the interpreter before the code is compiled.
    cold: u16,
}

/// Where the block can end: after a branch or jump and its slot, or after its
/// last word. The code goes on to the next segment by itself while the branch
/// isn't taken and the window has room.
struct Segment {
    /// Leading entry words up to here.
    words: usize,
    /// RSP clocks from entry through the last issue, the same on both paths.
    clocks: u64,
    /// Complete pairs up to here, independent of promotion.
    pairs: u64,
    /// Indexed by the generated condition. Only conditional branches
    /// distinguish the outcomes. Register jumps supply their PC at run time.
    targets: [Option<u16>; 2],
    /// Compare each exit directly with the next block's entry. Both
    /// exits of an unconditional jump include the taken-slot wait.
    exits: [PipelineKey; 2],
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
#[derive(Clone, Copy)]
enum Call {
    /// Vector compute, which touches only the vector unit.
    Compute(fn(&mut VectorUnit, u32) -> bool, u32),
    /// LWC2 or SWC2 with the base register's value.
    Transfer(u32),
    /// A COP2 move with RT's value.
    Move(u32),
    /// A local COP0 move with RT's value.
    Control(u32),
}

/// What a block's calls reach: the vector unit, SP memory and the SP registers
/// that only the RSP can notice.
struct BlockHost<'a> {
    vector: &'a mut VectorUnit,
    memory: &'a mut SpLocalMemory,
    dma: &'a mut SpDma,
    semaphore: &'a mut bool,
    calls: &'a [Call],
}

impl Host for BlockHost<'_> {
    fn banks(&mut self) -> Banks<'_> {
        self.vector.banks(self.memory.dmem_mut())
    }

    fn call(&mut self, index: u32, operand: u32) -> u32 {
        match self.calls[index as usize] {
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
}

impl Compilation {
    fn attempt(&mut self, emit: impl FnOnce() -> Result<Plan, CompileError>) -> Option<Plan> {
        if self.publication_failure.is_some() {
            return None;
        }
        let begin = std::time::Instant::now();
        let result = emit();
        self.nanos += begin.elapsed().as_nanos() as u64;
        match result {
            Ok(plan) => Some(plan),
            Err(CompileError::Code(_)) => None,
            Err(CompileError::Publication(reason)) => {
                self.publication_failure = Some(reason);
                None
            }
        }
    }
}

struct Code {
    words: Box<[u32]>,
    plan: Plan,
    until_promotion: u16,
}

impl Code {
    /// Called only after checking IMEM and the clock window, with no live
    /// call into this code. Count host runs, including speculative leads.
    #[inline]
    fn prepare(
        &mut self,
        pc: u16,
        stats: &mut RspBlockStats,
        compilation: &mut Compilation,
    ) -> &mut Plan {
        if self.until_promotion != 0 {
            self.until_promotion -= 1;
            if self.until_promotion == 0 {
                self.promote(pc, stats, compilation);
            }
        }
        &mut self.plan
    }

    // Try just once. A refusal keeps the original callable plan.
    #[cold]
    fn promote(&mut self, pc: u16, stats: &mut RspBlockStats, compilation: &mut Compilation) {
        if let Some(plan) = compilation.attempt(|| Plan::compile(pc, &self.words, true)) {
            self.plan.add_work(stats);
            self.plan = plan;
            stats.compiled += 1;
            stats.promotions += 1;
        }
    }
}

/// Entries and code by entry PC.
pub(crate) struct Blocks {
    compilation: Compilation,
    entries: Vec<Vec<Entry>>,
    code: Vec<Vec<Code>>,
    count: usize,
    /// Whether the entries' clocks are the pipeline's or, for the fast
    /// engine, their words.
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
            compilation: Compilation::default(),
            entries: Vec::new(),
            code: Vec::new(),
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
        for code in self.code.iter().flatten() {
            code.plan.add_work(&mut stats);
        }
        stats
    }

    fn clear(&mut self) {
        self.totals = self.stats();
        self.entries.clear();
        self.code.clear();
        self.count = 0;
    }

    fn reserve(&mut self) {
        if self.count >= MAX_ENTRIES {
            self.clear();
            self.totals.flushes += 1;
        }
        if self.entries.is_empty() {
            let slots = usize::from(Rsp::PC_MASK >> 2) + 1;
            self.entries.resize_with(slots, Vec::new);
            self.code.resize_with(slots, Vec::new);
        }
        self.count += 1;
    }

    /// The position in `code[index]` of the shared plan for `words` at PC
    /// slot `index`, compiled on first use. Positions last until [`Self::clear`].
    /// The plan starts with only the `first` words, the first segment.
    fn plan(&mut self, index: usize, pc: u16, words: &[u32], first: usize) -> Option<usize> {
        if let Some(found) = self.code[index]
            .iter()
            .position(|code| *code.words == *words)
        {
            return Some(found);
        }
        let segment = &words[..first];
        let plan = if let Some(plan) = self.prepared.remove(segment) {
            self.prepared_counts.used += 1;
            plan
        } else {
            let plan = self
                .compilation
                .attempt(|| Plan::compile(pc, segment, false))?;
            self.totals.compiled += 1;
            if let Some(record) = &mut self.recorded
                && !segment.iter().any(|&word| links(word))
                && record.seen.insert(segment.into())
            {
                record.spans.push(segment.into());
            }
            plan
        };
        let improves = |&call: &Call| match call {
            Call::Compute(_, word) => arithmetic(word).is_some(),
            Call::Transfer(word) => transfer(word).is_some(),
            Call::Move(word) => scalar_move(word).is_some(),
            Call::Control(_) => false,
        };
        let until_promotion = if first < words.len() || plan.calls.iter().any(improves) {
            PROMOTION_RUNS
        } else {
            0
        };
        self.count += 1;
        self.code[index].push(Code {
            words: words.into(),
            plan,
            until_promotion,
        });
        Some(self.code[index].len() - 1)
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
        let mut calls = Vec::new();
        let mut operations = Vec::new();
        let mut work = Work::default();
        let mut segments = Vec::new();
        // The end of the segment, once its branch or jump has been seen.
        let mut end = words.len();
        for (index, (word_pc, word)) in addresses(pc, words).enumerate() {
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
                Word::Interpreted if promote && let Some(vector) = arithmetic(word) => {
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
                        VectorOp::Move | VectorOp::ReadAccumulator => work.moves += 1,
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
            if index + 1 == end {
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

fn build(rsp: &Rsp, pipeline: &Pipeline, untimed: bool) -> Entry {
    let mut words = Vec::new();
    // Trailing words that stopped the block, kept so that a later program
    // that compiles further gets its own entry. They include the word after
    // a sequential exit, which decides whether the last word pairs.
    let mut covered = 0;
    // The covered words up to each segment's end, its targets and whether
    // it always jumps.
    let mut ends: Vec<(usize, [Option<u16>; 2], bool)> = Vec::new();
    let mut pc = rsp.pc;
    let mut seen = [false; Rsp::PC_MASK as usize / 4 + 1];
    let mut operations = Vec::new();
    loop {
        let word = rsp.memory.instruction(pc);
        let most = if ends.is_empty() {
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
                ends.push((covered, targets, !matches!(exit, Exit::Branch(_))));
                match next {
                    // Don't unroll a loop.
                    Some(next) if untimed && !seen[usize::from(next >> 2)] => pc = next,
                    _ => break,
                }
            }
            Word::Stop => {
                words.push(word);
                break;
            }
        }
    }
    let controlled = ends.last().is_some_and(|end| end.0 == covered);
    if !controlled && covered != 0 {
        ends.push((covered, [Some(pc); 2], false));
    }
    let segments: Vec<Segment> = if untimed {
        let segment = |(words, targets, _)| Segment {
            words,
            clocks: words as u64,
            pairs: 0,
            targets,
            exits: [pipeline.key(); 2],
        };
        ends.into_iter().map(segment).collect()
    } else {
        ends.first_mut()
            .map(|(end, targets, unconditional)| {
                let mut exit_pipeline = *pipeline;
                let mut clocks = 0;
                let mut pairs = 0;
                let mut word_pc = rsp.pc;
                let body = covered - usize::from(controlled);
                for index in 0..body {
                    let before = exit_pipeline;
                    let next = words.get(index + 1).copied();
                    let cost = issue(&mut exit_pipeline, words[index], word_pc, next, false);
                    if exit_pipeline.owes_second() && index + 1 == body {
                        // The last word pairs with one the block leaves out.
                        // Leave both to the interpreter, which issues them in
                        // one clock.
                        exit_pipeline = before;
                        covered = index;
                        (*end, *targets) = (index, [Some(word_pc); 2]);
                        break;
                    }
                    clocks += cost;
                    pairs += u64::from(cost == 0);
                    word_pc = sequential(word_pc);
                }
                let mut pipelines = [exit_pipeline; 2];
                if controlled {
                    let [otherwise, taken] = &mut pipelines;
                    let slot = words[body];
                    let slot_clocks = issue(otherwise, slot, word_pc, None, *unconditional);
                    debug_assert!(slot_clocks > 0);
                    // The taken-slot idle advances history and affects pairing
                    // at the target, but does not change the slot's own cost.
                    let taken_clocks = issue(taken, slot, word_pc, None, true);
                    debug_assert_eq!(slot_clocks, taken_clocks);
                    clocks += slot_clocks;
                }
                Segment {
                    words: *end,
                    clocks,
                    pairs,
                    targets: *targets,
                    exits: pipelines.map(|pipeline| pipeline.key()),
                }
            })
            .into_iter()
            .collect()
    };
    let block = (covered >= MIN_WORDS).then(|| Timed {
        clocks: segments[0].clocks,
        segments: segments.into(),
        code: None,
        cold: if untimed { COLD_STARTS } else { 0 },
    });
    Entry {
        pipeline_key: pipeline.key(),
        words: words.into_boxed_slice(),
        held: rsp.memory.imem_generation(),
        block,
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
        self.enter_block::<false>(blocks, available)
    }

    /// [`Self::try_block`] for the fast engine, whose clocks are words.
    #[inline]
    pub(super) fn try_untimed_block(&mut self, blocks: &mut Blocks, words: u64) -> Option<u64> {
        self.enter_block::<true>(blocks, words)
    }

    fn enter_block<const UNTIMED: bool>(
        &mut self,
        blocks: &mut Blocks,
        available: u64,
    ) -> Option<u64> {
        debug_assert!(self.resume_pc.is_none() && !self.taken_slot);
        debug_assert!(!self.pipeline.owes_second());
        debug_assert!(may_start(self.memory.instruction(self.pc)));
        // Blocks take the DMA registers as idle.
        if !blocks.totals.enabled || available < MIN_WORDS as u64 || self.dma_active() {
            return None;
        }
        if blocks.untimed != UNTIMED {
            blocks.clear();
            blocks.untimed = UNTIMED;
        }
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
                blocks.totals.builds += 1;
                blocks.entries[index].push(build(self, &self.pipeline, UNTIMED));
                blocks.entries[index].len() - 1
            }
        };
        // Keep the most recent pipeline and IMEM match first. Only the code
        // indices are shared across entries, so no reference follows the move.
        if position != 0 {
            blocks.entries[index].swap(0, position);
        }
        let entry = &mut blocks.entries[index][0];
        let block = entry.block.as_mut()?;
        if block.clocks > available {
            return None;
        }
        let mut code = match block.code {
            Some(code) => code,
            None if block.cold != 0 => {
                block.cold -= 1;
                return None;
            }
            None => {
                let first = block.segments[0].words;
                let last = &block.segments[block.segments.len() - 1];
                let words = entry.words[..last.words].to_vec();
                let code = blocks.plan(index, self.pc, &words, first);
                let block = blocks.entries[index][0].block.as_mut()?;
                match code {
                    Some(code) => {
                        block.code = Some(code);
                        code
                    }
                    None => {
                        // Leave an uncompilable block to the interpreter.
                        blocks.entries[index][0].block = None;
                        return None;
                    }
                }
            }
        };
        let mut block = blocks.entries[index][0].block.as_ref()?;
        let mut elapsed = 0;
        // The local calls can see the vector unit and DMEM, but no
        // observer needs the exit PC or pipeline until we return.
        // No status writes, single-step, BREAK or DMA in a local chain.
        // A CPU write ends a lead and the next entry samples again.
        let status = u32::from(self.status());
        let mut pc = self.pc;
        let exit = loop {
            let plan =
                blocks.code[index][code].prepare(pc, &mut blocks.totals, &mut blocks.compilation);
            let mut host = BlockHost {
                vector: &mut self.vector,
                memory: &mut self.memory,
                dma: &mut self.dma,
                semaphore: &mut self.semaphore,
                calls: &plan.calls,
            };
            let limit = u32::try_from(available - elapsed).unwrap_or(u32::MAX);
            let outcome = plan.code.run(&mut self.registers, &mut host, status, limit);
            let work = &mut plan.segments[outcome.segment as usize];
            work.runs += 1;
            let segment = &block.segments[outcome.segment as usize];
            let path = usize::from(outcome.taken);
            pc = segment.targets[path].unwrap_or(outcome.target as u16 & Self::PC_MASK);
            if let Some(tracking) = &mut blocks.tracking {
                let issued = &mut tracking.counts;
                let (generated, calls) = (work.generated(), u64::from(work.calls));
                issued.generated += generated;
                issued.helpers += calls;
                issued.jumps += u64::from(work.words) - generated - calls;
                issued.pairs += segment.pairs;
            }
            elapsed += segment.clocks;
            let exit = segment.exits[path];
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
        self.pc = pc;
        self.pipeline = exit.pipeline();
        self.publication_owed = false;
        blocks.totals.clocks += elapsed;
        Some(elapsed)
    }
}

#[cfg(test)]
mod tests;
