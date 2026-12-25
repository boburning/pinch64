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
//! timing in both plans. Within a block, MFC0 from SP_STATUS reads the
//! local chain's status input. Other COP0 operations, BREAK and refused
//! words stay in the interpreter. The block keeps the IMEM words it was built
//! from and runs only while IMEM still holds them, so microcode swaps keep
//! each program's blocks.
//!
//! Timing is exact and static: the block runs the [`Pipeline`] over its
//! words from the entry pipeline, pairing them as ordinary issue does, so
//! it knows how many RSP clocks it takes and the exit pipeline for each
//! branch outcome. It never ends inside a pair. A block runs only
//! when all its clocks fit in the local window. Its effects reach only the
//! RSP's scalar and vector state and DMEM, which nothing else observes inside
//! the window.

use super::Rsp;
use crate::rsp_pipeline::{Pipeline, PipelineKey, vector_compute};
use crate::rsp_vector::VectorUnit;
use crate::sp_memory::{ImemGeneration, SpLocalMemory};
#[cfg(feature = "flat-runtime")]
pub use background::RspProgram;
#[cfg(feature = "flat-runtime")]
use background::{Background, Taken};
use pinch64_native::CompileError;
use pinch64_native::rsp::{
    Alu, Banks, Comparison, CompiledBlock, Condition, Control, Host, Logic, Operand, Operation,
    ProductKind, Transfer, TransferKind, Vector, VectorByte, VectorOp, Width,
};

#[cfg(feature = "flat-runtime")]
mod background;

/// Words a block may hold before it ends at the next word. A branch or
/// jump found at this bound still takes its delay slot along.
const MAX_WORDS: usize = 48;
/// Shorter runs stay in the interpreter, where a call would cost more.
/// Also the minimum window to bother looking up a block. A two-word
/// block can take just one clock when the words pair.
const MIN_WORDS: usize = 2;
/// Before each build, discard every entry and all code once entries plus
/// compiled code reach this many, to bound host memory.
const MAX_ENTRIES: usize = 4096;
/// Compile the larger vector plan only on the 2,048th actual run of the
/// same code. A fit check that fails or a new timing entry alone costs none.
const PROMOTION_RUNS: u16 = 2048;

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
    /// RSP clocks those runs covered.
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
    /// Words blocks ran through core handlers: vector work and COP2 moves.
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

/// Whether `words` has the shape of a block's covered words: each one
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

/// Successfully issued words on the CPU clock while tracking is enabled.
/// The four categories partition guest work. Pipeline waits, failed issues
/// and discarded run-ahead do not contribute to any of them.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RspIssueStats {
    /// Words lowered into generated segments, once per guest word.
    pub generated: u64,
    /// Vector instructions and COP2 moves run by ordinary handlers inside blocks.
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
    /// Continue at the next word.
    Sequential,
    /// A conditional branch to this PC.
    Branch(u16),
    /// An unconditional jump to this PC.
    Jump(u16),
    /// A jump to the recorded register value.
    Register,
}

/// A block's timing from one entry pipeline. Code is compiled the first
/// time the block fits in a window.
struct Timed {
    /// Leading entry words the code covers.
    covered: usize,
    /// RSP clocks from entry through the last issue, the same on both paths.
    clocks: u64,
    /// Complete pairs in the covered prefix, independent of promotion.
    pairs: u64,
    /// Indexed by the generated condition. Only conditional branches
    /// distinguish the outcomes. Register jumps supply their PC at run time.
    targets: [Option<u16>; 2],
    /// Compare each exit directly with the next block's entry. Both
    /// exits of an unconditional jump include the taken-slot wait.
    exits: [PipelineKey; 2],
    /// The position of its code in the PC slot's [`Blocks::code`], once
    /// compiled. Valid until [`Blocks::clear`], which drops this entry too.
    code: Option<usize>,
    /// How many plans had arrived when this one was last looked for.
    #[cfg(feature = "flat-runtime")]
    waiting: Option<usize>,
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
}

/// What a block's calls reach: the vector unit and SP memory.
struct BlockHost<'a> {
    vector: &'a mut VectorUnit,
    memory: &'a mut SpLocalMemory,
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
        }
    }
}

/// Code for the covered words at one PC, shared by every entry pipeline.
/// One generated function runs them, calling the core for each [`Call`].
struct Plan {
    code: CompiledBlock,
    calls: Vec<Call>,
    runs: u64,
    // One guest word can emit several operations, or none.
    has_scalar: bool,
    generated: usize,
    products: u8,
    sums: u8,
    selections: u8,
    logic: u8,
    moves: u8,
    transfers: u8,
}

// Each counter covers disjoint words in one block, including a possible slot.
const _: () = assert!(MAX_WORDS < u8::MAX as usize);

// Publication can fail for the entire host even for a valid plan.
// Keep the first refusal with this machine, outside the evictable cache.
#[derive(Default)]
struct Compilation {
    publication_failure: Option<String>,
    nanos: u64,
    #[cfg(feature = "flat-runtime")]
    background: Option<Background>,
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

/// Where the plan for a block is.
enum Found {
    /// At this position in the PC slot's [`Blocks::code`].
    At(usize),
    #[cfg(feature = "flat-runtime")]
    Waiting,
    Refused,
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
    ) -> &Plan {
        if self.until_promotion != 0 {
            self.until_promotion -= 1;
            if self.until_promotion == 0 {
                self.promote(pc, stats, compilation);
            }
        }
        self.plan.runs += 1;
        &self.plan
    }

    // Try just once. A refusal keeps the original callable plan.
    #[cold]
    fn promote(&mut self, pc: u16, stats: &mut RspBlockStats, compilation: &mut Compilation) {
        #[cfg(feature = "flat-runtime")]
        if let Some(background) = &mut compilation.background {
            background.ask(pc, &self.words, true);
            return;
        }
        if let Some(plan) = compilation.attempt(|| Plan::compile(pc, &self.words, true)) {
            self.replace(plan, stats);
        }
    }

    fn replace(&mut self, plan: Plan, stats: &mut RspBlockStats) {
        self.plan.add_work(stats, self.words.len());
        self.plan = plan;
        stats.compiled += 1;
        stats.promotions += 1;
    }
}

/// Entries and code by entry PC.
pub(crate) struct Blocks {
    compilation: Compilation,
    entries: Vec<Vec<Entry>>,
    code: Vec<Vec<Code>>,
    count: usize,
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
            code.plan.add_work(&mut stats, code.words.len());
        }
        stats
    }

    fn clear(&mut self) {
        self.totals = self.stats();
        self.entries.clear();
        self.code.clear();
        self.count = 0;
        #[cfg(feature = "flat-runtime")]
        if let Some(background) = &mut self.compilation.background {
            background.forget();
        }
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
    fn plan(&mut self, index: usize, pc: u16, words: &[u32]) -> Found {
        if let Some(found) = self.code[index]
            .iter()
            .position(|code| *code.words == *words)
        {
            return Found::At(found);
        }
        let plan = if let Some(plan) = self.prepared.remove(words) {
            self.prepared_counts.used += 1;
            plan
        } else {
            #[cfg(feature = "flat-runtime")]
            if let Some(background) = &mut self.compilation.background {
                match background.take(pc, words) {
                    Taken::Plan(plan) => {
                        self.totals.compiled += 1;
                        return self.add_code(index, words, *plan);
                    }
                    Taken::Refused => return Found::Refused,
                    Taken::Waiting => return Found::Waiting,
                }
            }
            let Some(plan) = self.compilation.attempt(|| Plan::compile(pc, words, false)) else {
                return Found::Refused;
            };
            self.totals.compiled += 1;
            if let Some(record) = &mut self.recorded
                && !words.iter().any(|&word| links(word))
                && record.seen.insert(words.into())
            {
                record.spans.push(words.into());
            }
            plan
        };
        self.add_code(index, words, plan)
    }

    fn add_code(&mut self, index: usize, words: &[u32], plan: Plan) -> Found {
        let until_promotion = if plan.calls.iter().any(|&call| match call {
            Call::Compute(_, word) => arithmetic(word).is_some(),
            Call::Transfer(word) => transfer(word).is_some(),
            Call::Move(word) => scalar_move(word).is_some(),
        }) {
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
        Found::At(self.code[index].len() - 1)
    }

    /// Compile on another thread from here on, and interpret a block until
    /// its plan arrives.
    #[cfg(feature = "flat-runtime")]
    pub(crate) fn compile_in_background(&mut self) -> std::io::Result<()> {
        if self.compilation.background.is_none() {
            self.compilation.background = Some(Background::start()?);
        }
        Ok(())
    }

    /// Compile the blocks of this program before one is reached, if there is
    /// a thread for it.
    #[cfg(feature = "flat-runtime")]
    pub(crate) fn expect_program(&mut self, program: RspProgram) {
        if let Some(background) = &self.compilation.background {
            background.expect(program);
        }
    }

    #[cfg(feature = "flat-runtime")]
    #[inline]
    fn receive(&mut self) {
        if let Some(background) = &mut self.compilation.background
            && background.has_answers()
        {
            for (pc, words, plan) in background.receive() {
                let code = self.code.get_mut(usize::from(pc >> 2));
                let mut code = code.into_iter().flatten();
                if let Some(code) = code.find(|code| code.words == words) {
                    code.replace(plan, &mut self.totals);
                }
            }
            if let Some(reason) = background.failure() {
                self.compilation.publication_failure.get_or_insert(reason);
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

/// Append what generated code does for `word` at `pc`, except the transfer of
/// control itself. A decision or register target comes before any link.
/// Returns whether that is all of it: if not, nothing is appended, and either
/// a core handler runs the word (`Some`) or only the core can (`None`).
#[cfg(feature = "flat-runtime")]
pub fn word_operations(word: u32, pc: u16, operations: &mut Vec<Operation>) -> Option<bool> {
    let before = operations.len();
    match decode(word, pc, operations) {
        Word::Plain | Word::Control(_) => return Some(true),
        Word::Interpreted => {}
        Word::Stop => {
            operations.truncate(before);
            return None;
        }
    }
    let operation = arithmetic(word)
        .map(Operation::Vector)
        .or_else(|| transfer(word).map(Operation::Transfer))
        .or_else(|| scalar_move(word));
    operations.extend(operation);
    Some(operation.is_some())
}

impl Plan {
    // Every run executes all covered words. Count it once, then expand
    // host work on inspection or before losing the plan. Committed issues
    // still need to follow lead rollback in execution order.
    fn add_work(&self, stats: &mut RspBlockStats, words: usize) {
        stats.runs += self.runs;
        stats.block_words += self.runs * words as u64;
        if self.has_scalar {
            stats.segment_calls += self.runs;
        }
        stats.product_words += self.runs * u64::from(self.products);
        stats.sum_words += self.runs * u64::from(self.sums);
        stats.select_words += self.runs * u64::from(self.selections);
        stats.logic_words += self.runs * u64::from(self.logic);
        stats.move_words += self.runs * u64::from(self.moves);
        stats.transfer_words += self.runs * u64::from(self.transfers);
        stats.interpreted += self.runs * self.calls.len() as u64;
    }

    fn compile(pc: u16, words: &[u32], promote: bool) -> Result<Self, CompileError> {
        let mut calls = Vec::new();
        let mut operations = Vec::new();
        let mut scalar = 0;
        let mut products = 0;
        let mut sums = 0;
        let mut selections = 0;
        let mut logic = 0;
        let mut moves = 0;
        let mut transfers = 0;
        let mut word_pc = pc;
        for &word in words {
            let before = operations.len();
            match decode(word, word_pc, &mut operations) {
                Word::Plain | Word::Control(_) => {
                    debug_assert!(operations.len() > before || word >> 26 == 2);
                    scalar += usize::from(operations.len() > before);
                }
                Word::Interpreted if promote && let Some(vector) = arithmetic(word) => {
                    match vector.op {
                        VectorOp::Product { .. } => products += 1,
                        VectorOp::Add
                        | VectorOp::Subtract
                        | VectorOp::AddCarry
                        | VectorOp::SubtractCarry => sums += 1,
                        VectorOp::Compare(_)
                        | VectorOp::ClipLow
                        | VectorOp::ClipHigh
                        | VectorOp::ClipReverse
                        | VectorOp::Merge => selections += 1,
                        VectorOp::Logic(_) => logic += 1,
                        VectorOp::Move | VectorOp::ReadAccumulator => moves += 1,
                    }
                    operations.push(Operation::Vector(vector));
                }
                Word::Interpreted if promote && let Some(op) = transfer(word) => {
                    operations.push(Operation::Transfer(op));
                    transfers += 1;
                }
                Word::Interpreted if promote && let Some(op) = scalar_move(word) => {
                    operations.push(op);
                    moves += 1;
                }
                Word::Interpreted => {
                    let rs = ((word >> 21) & 31) as u8;
                    let rt = ((word >> 16) & 31) as u8;
                    let (call, input, output) = if vector_compute(word) {
                        (Call::Compute(VectorUnit::function(word), word), 0, 0)
                    } else if matches!(word >> 26, 0x32 | 0x3a) {
                        (Call::Transfer(word), rs, 0)
                    } else if rs & 4 == 0 {
                        // MFC2 and CFC2 write RT.
                        (Call::Move(word), 0, rt)
                    } else {
                        (Call::Move(word), rt, 0)
                    };
                    operations.push(Operation::Call {
                        index: calls.len() as u32,
                        input,
                        output,
                    });
                    calls.push(call);
                }
                Word::Stop => unreachable!("a covered word"),
            }
            word_pc = sequential(word_pc);
        }
        // A block holds at least two words, and only J emits no operation.
        debug_assert!(!operations.is_empty());
        let code = CompiledBlock::compile(&operations)?;
        Ok(Self {
            code,
            calls,
            runs: 0,
            has_scalar: scalar > 0,
            generated: scalar
                + usize::from(products + sums + selections + logic + moves + transfers),
            products,
            sums,
            selections,
            logic,
            moves,
            transfers,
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
/// not single-stepped: COP2 moves and vector work, LWC2 and SWC2.
fn interpreted(word: u32) -> bool {
    let rs = (word >> 21) & 31;
    match word >> 26 {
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
        // Canonical MFC0 from SP_STATUS only.
        0x10 if rs == 0 && rd == 4 && word & 0x7ff == 0 => Operation::ReadStatus { output: rt },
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

/// Keep COP0 starts and BREAK away from the cache lookup. A status
/// read can still be part of a block or its slot. The local driver
/// also limits vector-compute starts to immediate block successors.
#[inline]
pub(super) fn may_start(word: u32) -> bool {
    word >> 26 != 0x10 && Rsp::local_word(word)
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

/// The words that a block at `pc` looks at, before timing shortens it.
struct Span {
    words: Vec<u32>,
    /// Trailing words that stopped the block, kept so that a later program
    /// that compiles further gets its own entry. They include the word after
    /// a sequential exit, which decides whether the last word pairs.
    stop_words: usize,
    exit: Exit,
    /// The word after the covered ones.
    after: u16,
}

fn span(read: impl Fn(u16) -> u32, mut pc: u16) -> Span {
    let mut words = Vec::new();
    let mut exit = Exit::Sequential;
    let mut stop_words = 0;
    let mut operations = Vec::new();
    while words.len() < MAX_WORDS {
        let word = read(pc);
        match decode(word, pc, &mut operations) {
            Word::Plain | Word::Interpreted => {
                words.push(word);
                pc = sequential(pc);
            }
            Word::Control(control) => {
                let slot_pc = sequential(pc);
                let slot = read(slot_pc);
                words.extend([word, slot]);
                if matches!(
                    decode(slot, slot_pc, &mut operations),
                    Word::Plain | Word::Interpreted
                ) {
                    pc = sequential(slot_pc);
                    exit = control;
                } else {
                    // Leave the branch, its uncovered slot, and the
                    // interpreter's refusal of a branch in a slot alone.
                    stop_words = 2;
                }
                break;
            }
            Word::Stop => {
                words.push(word);
                stop_words = 1;
                break;
            }
        }
    }
    if words.len() == MAX_WORDS && matches!(exit, Exit::Sequential) && stop_words == 0 {
        words.push(read(pc));
        stop_words = 1;
    }
    Span {
        words,
        stop_words,
        exit,
        after: pc,
    }
}

fn build(rsp: &Rsp, pipeline: &Pipeline) -> Entry {
    let Span {
        words,
        stop_words,
        exit,
        after: mut pc,
    } = span(|pc| rsp.memory.instruction(pc), rsp.pc);
    let mut covered = words.len() - stop_words;
    let has_slot = !matches!(exit, Exit::Sequential);
    let body = covered - usize::from(has_slot);
    let mut exit_pipeline = *pipeline;
    let mut clocks = 0;
    let mut pairs = 0;
    let mut word_pc = rsp.pc;
    for index in 0..body {
        let before = exit_pipeline;
        let next = words.get(index + 1).copied();
        let cost = issue(&mut exit_pipeline, words[index], word_pc, next, false);
        if exit_pipeline.owes_second() && index + 1 == body {
            // The last word pairs with one the block leaves out. Leave both
            // to the interpreter, which issues them in one clock.
            exit_pipeline = before;
            covered = index;
            pc = word_pc;
            break;
        }
        clocks += cost;
        pairs += u64::from(cost == 0);
        word_pc = sequential(word_pc);
    }
    let block = if covered < MIN_WORDS {
        None
    } else {
        let (targets, unconditional) = match exit {
            Exit::Sequential => ([Some(pc); 2], false),
            Exit::Branch(target) => ([Some(pc), Some(target)], false),
            Exit::Jump(target) => ([Some(target); 2], true),
            Exit::Register => ([None; 2], true),
        };
        let mut pipelines = [exit_pipeline; 2];
        if has_slot {
            let [otherwise, taken] = &mut pipelines;
            let slot = words[body];
            let slot_clocks = issue(otherwise, slot, word_pc, None, unconditional);
            debug_assert!(slot_clocks > 0);
            // The taken-slot idle advances history and affects pairing
            // at the target, but does not change the slot's own cost.
            let taken_clocks = issue(taken, slot, word_pc, None, true);
            debug_assert_eq!(slot_clocks, taken_clocks);
            clocks += slot_clocks;
        }
        Some(Timed {
            covered,
            clocks,
            pairs,
            targets,
            exits: pipelines.map(|pipeline| pipeline.key()),
            code: None,
            #[cfg(feature = "flat-runtime")]
            waiting: None,
        })
    };
    Entry {
        pipeline_key: pipeline.key(),
        words: words.into_boxed_slice(),
        held: rsp.memory.imem_generation(),
        block,
    }
}

impl Rsp {
    fn holds(&self, words: &[u32]) -> bool {
        let mut pc = self.pc;
        words.iter().all(|&word| {
            let held = self.memory.instruction(pc) == word;
            pc = sequential(pc);
            held
        })
    }

    /// Run the block at the PC and any ready successors that fit in
    /// `available`. Returns their total clocks. The caller established
    /// that no delay slot is pending and the window is local.
    pub(super) fn try_block(&mut self, blocks: &mut Blocks, available: u64) -> Option<u64> {
        debug_assert!(self.resume_pc.is_none() && !self.taken_slot);
        debug_assert!(!self.pipeline.owes_second());
        debug_assert!(may_start(self.memory.instruction(self.pc)));
        if !blocks.totals.enabled || available < MIN_WORDS as u64 {
            return None;
        }
        #[cfg(feature = "flat-runtime")]
        blocks.receive();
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
                blocks.entries[index].push(build(self, &self.pipeline));
                blocks.entries[index].len() - 1
            }
        };
        // Keep the most recent pipeline and IMEM match first. Only the code
        // indices are shared across entries, so no reference follows the move.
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
                #[cfg(feature = "flat-runtime")]
                if let Some(background) = &blocks.compilation.background {
                    // Nothing has arrived since this block last looked.
                    let received = Some(background.received());
                    let block = blocks.entries[index][0].block.as_mut()?;
                    if std::mem::replace(&mut block.waiting, received) == received {
                        return None;
                    }
                }
                let entry = &blocks.entries[index][0];
                let block = entry.block.as_ref()?;
                let words = entry.words[..block.covered].to_vec();
                let code = blocks.plan(index, self.pc, &words);
                let block = blocks.entries[index][0].block.as_mut()?;
                match code {
                    Found::At(code) => {
                        block.code = Some(code);
                        code
                    }
                    #[cfg(feature = "flat-runtime")]
                    Found::Waiting => return None,
                    Found::Refused => {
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
                calls: &plan.calls,
            };
            let outcome = plan.code.run(&mut self.registers, &mut host, status);
            let path = usize::from(outcome.taken);
            pc = block.targets[path].unwrap_or(outcome.target as u16 & Self::PC_MASK);
            if let Some(tracking) = &mut blocks.tracking {
                let issued = &mut tracking.counts;
                issued.generated += plan.generated as u64;
                issued.helpers += plan.calls.len() as u64;
                issued.jumps += (block.covered - plan.generated - plan.calls.len()) as u64;
                issued.pairs += block.pairs;
            }
            elapsed += block.clocks;
            let exit = block.exits[path];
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
