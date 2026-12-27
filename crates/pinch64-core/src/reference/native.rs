// SPDX-License-Identifier: GPL-3.0-or-later

use std::{num::NonZeroU32, time::Instant};

use pinch64_native::{CompileError, CompiledLoop, ExitSlot, Loop, LoopExit, Operation, SideExit};

use super::{OperatingMode, poll::Producer};
use crate::integer_ir::{Action, Binary, DataWidth, Expression, HiLoOperation, IntegerOp, Operand};
use crate::{Access, DelaySlot, GuestTime, Machine, RunRequest, VirtualAddress, cpu_stall, dcache};

// Both the caller and its separate leaf must fit in one bounded plan.
const MAX_LEAF_WORDS: usize = 20;
const MAX_INSTRUCTIONS: usize = 32;
const REGION_SLOTS: usize = 32;
mod block;
mod conditional;
mod fill;
mod indexed;
mod leaf;
mod stream;

/// Process-local generated code for the opt-in CPU diagnostic. No entry points
/// are serialized, and every call revalidates the live guest view.
#[derive(Default)]
pub struct NativeCpu {
    compilation: Compilation,
    blocks: block::Cache,
    regions: [Option<CachedRegion>; REGION_SLOTS],
    // Keep twelve displaced regions across collisions with loops
    // that cannot compile. All entries require the same live guards.
    displaced: [Option<CachedRegion>; 12],
    stats: NativeCpuStats,
}

#[derive(Default)]
enum Compilation {
    #[default]
    Demand,
    Stopped,
    PublicationFailed(String),
}

impl Compilation {
    fn enabled(&self) -> bool {
        matches!(self, Self::Demand)
    }

    fn attempt<T>(
        &mut self,
        stats: &mut NativeCpuStats,
        emit: impl FnOnce() -> Result<T, CompileError>,
    ) -> Option<T> {
        debug_assert!(self.enabled());
        stats.compilation_attempts += 1;
        let begin = Instant::now();
        let result = emit();
        stats.compilation_ns += begin.elapsed().as_nanos();
        match result {
            Ok(code) => {
                stats.compiled_regions += 1;
                Some(code)
            }
            Err(CompileError::Code(_)) => None,
            Err(CompileError::Publication(reason)) => {
                // Retrying a different plan cannot be relied on to change
                // host permissions. Already published code is still owned.
                *self = Self::PublicationFailed(reason);
                None
            }
        }
    }
}

// On this thread, iterations of loop regions, and of the regions that
// access one cached line. Generated tests use them to show that cases
// run regions rather than repeating blocks, which also count iterations.
#[cfg(test)]
thread_local! {
    pub(super) static REGION_ITERATIONS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    pub(super) static LINE_ITERATIONS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    // Block entries that ended in an alternate span.
    pub(super) static ALTERNATE_EXITS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    // Entries of blocks with spans that rejoin planned words, and of
    // those whose run retired more than its static count: a rejoined
    // loop pass or a merge from a longer side. Annulled slots subtract.
    pub(super) static REJOIN_ENTRIES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    pub(super) static COUNTED_REJOINS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[derive(Clone, Copy, Debug, Default)]
pub struct NativeCpuStats {
    /// Calls into generated code, including guards that immediately exit.
    pub entries: u64,
    /// Entries that return without committing any guest instruction.
    pub zero_retirement_entries: u64,
    pub iterations: u64,
    pub side_exits: u64,
    pub retired: u64,
    /// Distinct blocks from before the last restart that have since retired work.
    pub reused_blocks: u64,
    /// Subset of `retired` executed by those blocks on this timeline.
    pub reused_retired: u64,
    pub reference_retired: u64,
    pub byte_reads: u64,
    pub byte_writes: u64,
    pub halfword_reads: u64,
    pub halfword_writes: u64,
    pub reads: u64,
    pub writes: u64,
    pub doubleword_reads: u64,
    pub doubleword_writes: u64,
    /// Data cache lines that generated blocks filled on a miss.
    pub data_fills: u64,
    pub compiled_regions: u64,
    pub compiled_bytes: u64,
    /// CPU compiler calls, including unsuccessful attempts.
    pub compilation_attempts: u64,
    pub compilation_ns: u128,
    pub changed_code: u64,
    pub unsupported_region: u64,
    pub instruction_view: u64,
    pub data_guard: u64,
    pub observation_boundary: u64,
    pub compile_failure: u64,
}

impl NativeCpu {
    pub fn stats(&self) -> NativeCpuStats {
        self.stats
    }

    /// Stop compiling for the lifetime of this engine. Existing entries
    /// still require the same live guards. Misses use ordinary execution.
    /// RSP compilation is controlled separately.
    pub fn stop_compiling(&mut self) {
        if self.compilation.enabled() {
            self.compilation = Compilation::Stopped;
        }
    }

    /// Why the host refused publication, if it stopped new CPU compilation.
    pub fn publication_failure(&self) -> Option<&str> {
        match &self.compilation {
            Compilation::PublicationFailed(reason) => Some(reason),
            _ => None,
        }
    }

    pub(super) fn fallback_only(&self) -> bool {
        // Skip native dispatch on a cold, stopped engine. After a restart
        // there can be charged blocks even with fresh compilation stats.
        !self.compilation.enabled()
            && self.stats.compiled_regions == 0
            && !self.blocks.has_charges()
    }

    /// Start a new timeline after resetting the cartridge or successfully
    /// restoring a state in the same session. Only productive resident
    /// blocks survive, subject to the usual live guards.
    /// Loop plans, warmup counts and execution statistics start fresh.
    /// A manual stop or a publication failure remains in effect.
    pub fn restart(&mut self) {
        *self = Self {
            compilation: std::mem::take(&mut self.compilation),
            blocks: std::mem::take(&mut self.blocks).for_restart(),
            ..Self::default()
        };
    }

    pub(super) fn record_reference(&mut self, retired: u64) {
        self.stats.reference_retired += retired;
    }
}

struct CachedRegion {
    checked: Option<crate::icache::InstructionView>,
    start: VirtualAddress,
    end: VirtualAddress,
    words: Box<[u32]>,
    plan: Plan,
}

enum Plan {
    Ready(Box<Region>),
    Unsupported,
    CompileFailed,
}

struct Region {
    annul_head_slot: bool,
    data: RegionData,
    timing: AccessTiming,
    side_exits: Box<[(PrefixExit, AccessTiming)]>,
    code: CompiledLoop,
}

/// One path through the verified guest words. An access in the final slot
/// needs the actual successor, which may be outside the region.
#[derive(Clone, Copy, Default)]
struct AccessTiming {
    internal: u32,
    trailing: Option<Producer>,
}

impl AccessTiming {
    fn for_path(words: &[u32], cop0: &super::Cop0, data: &RegionData) -> Self {
        let cached_stores = matches!(data, RegionData::Line(_) | RegionData::Stream(_));
        let mut timing = Self::default();
        for &word in words {
            if let Some(producer) = timing.trailing {
                timing.internal += producer.internal_wait(word);
            }
            timing.trailing = match IntegerOp::lower(word, Some(cop0)) {
                Some(IntegerOp(Action::Load { output, .. })) if output != 0 => {
                    Some(Producer::Load(output))
                }
                Some(IntegerOp(Action::Store { .. })) if cached_stores => {
                    Some(Producer::CachedStore)
                }
                // Only straight-line integer regions lower MULT here.
                // Conditional table lookups charge their own selected path.
                Some(IntegerOp(Action::HiLo {
                    operation: HiLoOperation::MultiplyWord { .. },
                    ..
                })) if matches!(data, RegionData::None | RegionData::Line(_)) => {
                    timing.internal += cpu_stall::MULTIPLY_WORD;
                    None
                }
                _ => None,
            };
        }
        timing
    }
}

enum RegionData {
    None,
    Line(CacheLine),
    Scan(stream::Scan),
    CacheWalk {
        base: usize,
        next_line: Option<usize>,
        discard_hits: bool,
    },
    Conditional(conditional::Lookup),
    Stream(stream::Stream),
    Indexed(indexed::Indexed),
    Fill(fill::Fill),
    ReadOnly {
        inputs: Box<[ReadWord]>,
        /// One-based retirements of signed word divides on the full path.
        divides: Box<[u8]>,
    },
}

struct CacheLine {
    base: usize,
    displacement: i16,
    span: u8,
    reads: u8,
    writes: u8,
}

#[derive(Clone, Copy)]
struct ReadWord {
    base: usize,
    displacement: i16,
}

struct PrefixExit {
    annuls_slot: bool,
    retired: u8,
    reads: u8,
    target: VirtualAddress,
}

impl Machine {
    // A resident region may span VI reads. Tighten this bound before
    // entering code that can issue uncached stores.
    fn native_tick_limit(&self, request: &RunRequest) -> Option<u64> {
        debug_assert!(self.cpu_stall.is_none_or(|stall| stall.pending == 0));
        // A local RSP lead has already clocked the ticks through its
        // endpoint without DMA or external effects. Generated regions
        // never access SP memory or registers, or write DPC registers.
        let now = self.cpu.time;
        let leading = self.rsp_lead.ahead_of(now);
        // A preceding Count read may owe the first instruction a
        // forwarded operand before the retained register advances.
        if self
            .rsp
            .as_ref()
            .is_some_and(|rsp| rsp.dma_active() || (!leading && !rsp.cpu_clock_idle()))
            || self
                .cpu_stall
                .is_some_and(|stall| stall.count_writeback.is_some())
        {
            return None;
        }
        let cop0 = self.cop0.as_ref()?;
        let device_limit = self.device_deadlines.idle;
        let deadline = device_limit.min(cop0.next_timer_tick(now));
        let deadline = request
            .event_at
            .map_or(deadline, |at| deadline.min(at.ticks()));
        let ticks = deadline.saturating_sub(now.ticks().saturating_add(1));
        // Bound elapsed clocks, including interlocks, before checking
        // the retirement budget. Leave the next RSP issue to step().
        Some(if leading {
            ticks.min(self.rsp_lead.through() - now.ticks())
        } else {
            ticks
        })
    }

    fn leave_native_interlock(&mut self, producer: Producer) {
        let wait = match producer {
            Producer::CachedStore => self.store_interlock(self.cpu.pc),
            Producer::WordProduct => cpu_stall::MULTIPLY_WORD,
            Producer::Cop0Write => cpu_stall::COP0_WRITE,
            Producer::Load(_) | Producer::Lwc1(_) | Producer::Cop0(_) => self
                .cached_kernel_instruction(self.cpu.pc)
                .map_or(0, |word| producer.internal_wait(word)),
        };
        if wait != 0 {
            self.cpu_stall.as_mut().expect("timed").pending = wait;
        }
    }

    fn advance_native_time(&mut self, count: u64, stalls: u64) {
        let now = self.cpu.time;
        // Random advances only on retirement. Guest time also includes
        // stalls. The next due tick still uses step().
        self.cop0
            .as_mut()
            .expect("kernel profile")
            .advance_without_timer(now, count);
        self.cpu.time = GuestTime::from_ticks(now.ticks() + count + stalls);
        self.finish_idle_video();
        // Any retirement supersedes the previous FPR producer. A hot
        // block ending with a computation publishes its new producer next.
        if count != 0
            && let Some(stall) = self.cpu_stall.as_mut()
        {
            stall.cop1_result = None;
        }
        self.stall_accrued = 0;
    }

    fn prepare_native_region(
        &mut self,
        request: &RunRequest,
        available: u64,
        start: VirtualAddress,
        end: VirtualAddress,
        engine: &mut NativeCpu,
    ) -> Option<usize> {
        let caller_len = end.0.checked_sub(start.0)? / 4;
        let cop0 = self.cop0.as_ref()?;
        if !start.0.is_multiple_of(4) || cop0.address_mode().0 != OperatingMode::Kernel {
            engine.stats.instruction_view += 1;
            return None;
        }
        if available < caller_len
            || self.devices.is_some()
            || request
                .stop_at
                .is_some_and(|pc| (start.0..end.0).contains(&pc.0))
        {
            engine.stats.observation_boundary += 1;
            return None;
        }
        // A long backedge may start with a resident word lookup followed by
        // address arithmetic. Only inspect a bounded prefix, never its tail.
        let wide = caller_len > MAX_INSTRUCTIONS as u64;
        let caller_len = if wide {
            if self
                .cached_kernel_instruction(start)
                .is_none_or(|word| word >> 26 != 0x23)
            {
                engine.stats.unsupported_region += 1;
                return None;
            }
            2 * crate::icache::LINE_BYTES as u64 / 4
        } else {
            caller_len
        };
        let cache_slot = ((start.0 >> 2) as usize) % REGION_SLOTS;
        let region_slot = &mut engine.regions[cache_slot];
        let same_loop = |cached: &CachedRegion| cached.start == start && cached.end == end;
        // Only a direct KSEG0 caller with no separate leaf can reuse
        // the previous word check. A leaf has its own stop checks and
        // a mapped caller can change translation without a cache write.
        if let Some(cached) = region_slot.as_ref()
            && same_loop(cached)
            && cop0.cached_kseg0()
            && self
                .icache
                .as_ref()
                .is_some_and(|cache| cache.matches_view(cached.checked))
        {
            return Some(cache_slot);
        }
        let mut words = [0; MAX_INSTRUCTIONS];
        let (caller_words, leaf_words) = words.split_at_mut(caller_len as usize);
        if self.cached_kernel_words(start, caller_words).is_none() {
            engine.stats.instruction_view += 1;
            return None;
        }
        let mut leaf = None;
        if !wide && let Some(entry) = leaf::target(caller_words, start, cop0) {
            let fetch = |address| {
                Self::cached_kernel_physical(cop0, address, Access::Fetch)
                    .and_then(|physical| self.icache.as_ref()?.read(address, physical))
            };
            let capacity = leaf_words.len().min(MAX_LEAF_WORDS);
            match leaf::read_words(
                entry,
                start.0..end.0,
                request.stop_at,
                &mut leaf_words[..capacity],
                fetch,
            ) {
                Ok(count) => leaf = Some((entry, count)),
                Err(leaf::Refusal::InstructionView) => {
                    engine.stats.instruction_view += 1;
                    return None;
                }
                Err(leaf::Refusal::ObservationBoundary) => {
                    engine.stats.observation_boundary += 1;
                    return None;
                }
                Err(leaf::Refusal::Unsupported) => {
                    engine.stats.unsupported_region += 1;
                    return None;
                }
            }
        }
        let elapsed = caller_len + leaf.map_or(0, |(_, count)| count as u64);
        if available < elapsed {
            engine.stats.observation_boundary += 1;
            return None;
        }
        let words = &words[..elapsed as usize];
        if !region_slot.as_ref().is_some_and(same_loop)
            && let Some(hit) = engine
                .displaced
                .iter_mut()
                .find(|slot| slot.as_ref().is_some_and(same_loop))
        {
            std::mem::swap(region_slot, hit);
        }
        if let Some(cached) = region_slot.as_ref()
            && same_loop(cached)
            && *cached.words != *words
        {
            engine.stats.changed_code += 1;
            *region_slot = None;
        }
        if !region_slot.as_ref().is_some_and(same_loop) {
            if !engine.compilation.enabled() {
                return None;
            }
            let decoded = if wide {
                lookup_prefix(words, start, cop0, PrefixStart::CachedWord)
            } else if let Some((entry, _)) = leaf {
                let (caller, leaf) = words.split_at(caller_len as usize);
                leaf::decode(caller, start, leaf, entry, cop0)
            } else {
                decode_loop(words, start, end, cop0).or_else(|| {
                    lookup_prefix(
                        words,
                        start,
                        cop0,
                        PrefixStart::Registers {
                            minimum: crate::icache::LINE_BYTES / 4,
                        },
                    )
                })
            };
            let mut plan = decoded.map_or(Plan::Unsupported, |region| {
                region.compile(
                    &mut engine.compilation,
                    &mut engine.stats,
                    words,
                    cop0,
                    leaf.map(|_| caller_len as usize),
                )
            });
            // A split-coordinate lookup already has a full hit path. On
            // a miss the same live words can still form the first address.
            if let Plan::Ready(region) = &mut plan
                && let RegionData::Indexed(indexed) = &mut region.data
                && let Some(prefix) =
                    lookup_prefix(words, start, cop0, PrefixStart::Registers { minimum: 6 })
                && let Plan::Ready(prefix) = prefix.compile(
                    &mut engine.compilation,
                    &mut engine.stats,
                    words,
                    cop0,
                    None,
                )
            {
                debug_assert!(region.side_exits.is_empty());
                region.side_exits = prefix.side_exits;
                indexed.address = Some(Box::new(prefix.code));
            }
            if let Some(old) = region_slot.take()
                && matches!(old.plan, Plan::Ready(_))
            {
                // Promote the displaced code, dropping a declined plan
                // or empty slot first, otherwise the last spare.
                let last = engine
                    .displaced
                    .iter()
                    .position(|entry| {
                        !entry
                            .as_ref()
                            .is_some_and(|cached| matches!(cached.plan, Plan::Ready(_)))
                    })
                    .unwrap_or(engine.displaced.len() - 1);
                engine.displaced[..=last].rotate_right(1);
                engine.displaced[0] = Some(old);
            }
            *region_slot = Some(CachedRegion {
                checked: None,
                start,
                end,
                words: words.into(),
                plan,
            });
        }
        if leaf.is_none()
            && elapsed != 0
            && start.is_kseg0()
            && VirtualAddress(start.0 + 4 * (elapsed - 1)).is_kseg0()
        {
            region_slot.as_mut()?.checked = self.icache.as_mut()?.view();
        }
        Some(cache_slot)
    }

    pub(super) fn run_native_region(
        &mut self,
        request: &RunRequest,
        retired: u64,
        edge: DelaySlot,
        engine: &mut NativeCpu,
    ) -> Option<(u64, Option<DelaySlot>)> {
        let now = self.cpu.time;
        let Some(ticks) = self.native_tick_limit(request) else {
            engine.stats.observation_boundary += 1;
            return None;
        };
        let start = edge.resume_pc;
        let end = VirtualAddress(edge.branch_pc.0.checked_add(8)?);
        let available = ticks.min(request.instruction_budget - retired);
        let index = self.prepare_native_region(request, available, start, end, engine)?;
        let cached = engine.regions[index].as_ref().expect("examined region");
        let words = &cached.words;
        let elapsed = words.len() as u64;
        let cop0 = self.cop0.as_ref()?;
        let region = match &cached.plan {
            Plan::Ready(region) => region,
            Plan::Unsupported => {
                engine.stats.unsupported_region += 1;
                return None;
            }
            Plan::CompileFailed => {
                engine.stats.compile_failure += 1;
                return None;
            }
        };
        // KSEG1 stores invalidate row history. Do not move a read from
        // before a store to after it, even on a conditional path.
        let ticks = match &region.data {
            RegionData::Fill(_) | RegionData::Indexed(_) | RegionData::Conditional(_) => {
                // Uncached accesses bypass ordinary RDP footprint checks.
                // All other regions require resident instructions and never
                // transfer data to or from backing memory.
                if self.rdp_output_deferred() {
                    engine.stats.observation_boundary += 1;
                    return None;
                }
                ticks.min(
                    self.device_deadlines
                        .next
                        .saturating_sub(now.ticks().saturating_add(1)),
                )
            }
            RegionData::None
            | RegionData::Line(_)
            | RegionData::Scan(_)
            | RegionData::CacheWalk { .. }
            | RegionData::Stream(_)
            | RegionData::ReadOnly { .. } => ticks,
        };
        // A rejoining slot retires only when taken. On cartridge even a
        // discarded slot takes a clock, including on a non-rejoining path.
        let timed = self.cpu_stall.is_some();
        let timed_head = region.annul_head_slot && timed;
        let base_retired = elapsed - u64::from(region.annul_head_slot);
        let longest = base_retired + u64::from(region.code.rejoins() || timed_head);
        let Some(limit) =
            NonZeroU32::new((available.min(ticks) / longest).min(u64::from(u32::MAX)) as u32)
        else {
            engine.stats.observation_boundary += 1;
            return None;
        };
        let across = region
            .timing
            .trailing
            .map_or(0, |p| u64::from(p.internal_wait(words[0])));
        let access_cost = if timed {
            u64::from(region.timing.internal) + across
        } else {
            0
        };
        // Owed ticks count against the deadline, never the retirement budget.
        let with_stalls = |cost: u64| {
            let cost = cost + access_cost;
            if cost == 0 {
                Some(limit)
            } else {
                NonZeroU32::new((ticks / (longest + cost)).min(u64::from(limit.get())) as u32)
            }
        };
        let Some(limit) = with_stalls(0) else {
            engine.stats.observation_boundary += 1;
            return None;
        };
        let mut pending_indexed_slot = false;
        let mut skipped = 0;
        let mut skipped_stalls = 0;
        let mut stalls = 0;
        let progress = match &region.data {
            RegionData::Fill(fill) => {
                // Reserve the longest wait even for a taken slot store.
                let cost = if timed {
                    cpu_stall::StoreBuffer::MAX_WAIT * u64::from(fill.stores)
                } else {
                    0
                };
                let Some(bound) = with_stalls(cost) else {
                    engine.stats.observation_boundary += 1;
                    return None;
                };
                let Some((start, count)) = fill.destination(self, bound.get()) else {
                    engine.stats.data_guard += 1;
                    return None;
                };
                let progress = region.code.run(
                    &mut self.cpu.gpr,
                    &mut [0; dcache::LINE_BYTES],
                    0,
                    NonZeroU32::new(count).expect("an aligned store fits"),
                );
                if progress.iterations != 0 {
                    fill.commit(self, start, progress.iterations);
                }
                fill.count_writes(&mut engine.stats, progress.iterations);
                stalls = fill.post_stores(
                    self,
                    progress.iterations,
                    base_retired,
                    matches!(progress.exit, LoopExit::BackEdge),
                );
                progress
            }
            RegionData::Conditional(lookup) => {
                let cost = if timed {
                    u64::from(cpu_stall::MULTIPLY_WORD)
                } else {
                    0
                };
                // Reserve the longer path even if the lookup may be skipped.
                let buffered = lookup.buffered(self);
                let store = if buffered {
                    cpu_stall::StoreBuffer::MAX_WAIT
                } else {
                    0
                };
                let Some(bound) = with_stalls(cost + store) else {
                    engine.stats.observation_boundary += 1;
                    return None;
                };
                let mut tick = now.ticks();
                let mut run_row = |machine: &mut Machine| {
                    let (progress, loaded) = lookup.run(machine, &region.code)?;
                    if buffered {
                        // Both loads and the multiply precede SH. The path
                        // skipping the table only pays for LH feeding SUBU.
                        tick += if loaded {
                            base_retired + access_cost + cost
                        } else {
                            base_retired - conditional::SKIPPED
                                + u64::from(cpu_stall::READ_INTERLOCK)
                        };
                        let wait = machine.store_buffer.post(tick - lookup.store_tail, 2);
                        stalls += u64::from(wait);
                        tick += u64::from(wait);
                    }
                    Some((progress, loaded))
                };
                let Some((mut progress, loaded)) = run_row(self) else {
                    engine.stats.data_guard += 1;
                    return None;
                };
                // Hits and direct RDRAM stores cannot change the instruction
                // view. Recheck every data access, including the store's
                // timing class, before committing another iteration.
                let mut loads = u64::from(loaded);
                while progress.exit == LoopExit::BackEdge
                    && progress.iterations < bound.get()
                    && lookup.buffered(self) == buffered
                {
                    let Some((next, loaded)) = run_row(self) else {
                        engine.stats.data_guard += 1;
                        break;
                    };
                    progress.exit = next.exit;
                    progress.iterations += 1;
                    loads += u64::from(loaded);
                }
                let calls = u64::from(progress.iterations);
                stalls += cost * loads;
                skipped = conditional::SKIPPED * (calls - loads);
                if timed {
                    // LH feeds SUBU on every row. Only the other load
                    // (LHU before the common tail) can be skipped.
                    let table = access_cost - u64::from(cpu_stall::READ_INTERLOCK);
                    skipped_stalls = table * (calls - loads);
                }
                // The first entry is counted with the other regions below.
                engine.stats.entries += calls - 1;
                engine.stats.halfword_reads += calls + loads;
                engine.stats.halfword_writes += calls;
                progress
            }
            RegionData::Indexed(indexed) => {
                let Some(batch) =
                    indexed.run(self, &region.code, limit, base_retired + access_cost, ticks)
                else {
                    engine.stats.data_guard += 1;
                    return None;
                };
                match batch.end {
                    indexed::BatchEnd::Complete => {}
                    indexed::BatchEnd::LookupMiss => engine.stats.data_guard += 1,
                    indexed::BatchEnd::PendingSlot => pending_indexed_slot = true,
                }
                stalls = batch.waits;
                let calls = u64::from(batch.progress.iterations);
                let partial = matches!(batch.progress.exit, LoopExit::SideExit(_));
                engine.stats.entries += calls + u64::from(partial) - 1;
                engine.stats.byte_reads += calls * indexed.byte_reads();
                engine.stats.reads += calls;
                engine.stats.halfword_writes += calls - u64::from(pending_indexed_slot);
                batch.progress
            }
            RegionData::Stream(stream) => {
                let Some(mut progress) = stream.run(self, &region.code, limit) else {
                    engine.stats.data_guard += 1;
                    return None;
                };
                // The bound already covers interlocks and every observation
                // deadline. Cached stores cannot change the resident I-cache
                // view. Recheck both live data cursors on each generated call.
                while progress.exit == LoopExit::BackEdge
                    && let Some(left) = NonZeroU32::new(limit.get() - progress.iterations)
                    && let Some(next) = stream.run(self, &region.code, left)
                {
                    engine.stats.entries += 1;
                    progress.iterations += next.iterations;
                    progress.exit = next.exit;
                }
                stream.record(&mut engine.stats, u64::from(progress.iterations));
                progress
            }
            RegionData::Line(data) => {
                let address = VirtualAddress(
                    self.cpu.gpr[data.base].wrapping_add_signed(i64::from(data.displacement)),
                );
                let offset = (address.0 as u8) & (dcache::LINE_BYTES as u8 - 1);
                let access = if data.writes == 0 {
                    Access::Load
                } else {
                    Access::Store
                };
                let physical = Self::cached_kernel_physical(cop0, address, access);
                // The invariant base and one-line span keep all words in one TLB
                // page. Store translation checks Dirty as well as load permission.
                // Refuse faults or misses before committing the first instruction.
                let physical = physical.filter(|physical| {
                    offset.is_multiple_of(4)
                        && usize::from(offset + data.span) <= dcache::LINE_BYTES
                        && cop0.watch_lo & 3 == 0
                        && !self.mi_repeat_active()
                        && !self.mi_upper_active()
                        && self
                            .rdram_map()
                            .contains_cached_address(*physical, usize::from(data.span))
                });
                let Some(line) = physical.and_then(|p| self.dcache.as_mut()?.hit_mut(address, p))
                else {
                    engine.stats.data_guard += 1;
                    return None;
                };
                let progress = region.code.run_with_hi_lo(
                    &mut self.cpu.gpr,
                    [&mut self.hi_lo.hi, &mut self.hi_lo.lo],
                    line.native_bytes(data.writes != 0),
                    offset,
                    limit,
                );
                engine.stats.reads += u64::from(data.reads) * u64::from(progress.iterations);
                engine.stats.writes += u64::from(data.writes) * u64::from(progress.iterations);
                #[cfg(test)]
                LINE_ITERATIONS
                    .with(|total| total.set(total.get() + u64::from(progress.iterations)));
                progress
            }
            RegionData::Scan(scan) => {
                let Some(progress) = scan.run(self, &region.code, limit) else {
                    engine.stats.data_guard += 1;
                    return None;
                };
                // Every partial exit precedes the load.
                let reads = match scan {
                    stream::Scan::PreIncrementHalfword(_) => &mut engine.stats.halfword_reads,
                    stream::Scan::PostIncrementWord(_) => &mut engine.stats.reads,
                };
                *reads += u64::from(progress.iterations);
                progress
            }
            RegionData::CacheWalk {
                base,
                next_line,
                discard_hits,
            } => {
                let start = self.cpu.gpr[*base];
                // A separate cursor increments before CACHE. The ordinary
                // branch slot copies it to the base on every iteration.
                let stride = if let Some(cursor) = next_line {
                    if self.cpu.gpr[*cursor] != start {
                        engine.stats.data_guard += 1;
                        return None;
                    }
                    16
                } else {
                    4
                };
                let miss = u64::from(cpu_stall::DATA_LINE_ABSENT);
                let hit = u64::from(cpu_stall::DATA_LINE_PRESENT);
                let cost = match (timed, *discard_hits) {
                    (false, _) => 0,
                    (true, false) => miss,
                    (true, true) => hit,
                };
                let Some(limit) = with_stalls(cost) else {
                    engine.stats.observation_boundary += 1;
                    return None;
                };
                let Some(limit) = self.cache_walk_limit(start, limit, stride, *discard_hits) else {
                    engine.stats.data_guard += 1;
                    return None;
                };
                let progress =
                    region
                        .code
                        .run(&mut self.cpu.gpr, &mut [0; dcache::LINE_BYTES], 0, limit);
                if timed {
                    stalls = miss * u64::from(progress.iterations);
                }
                // Hit Invalidate D only clears validity. No instruction
                // in this walk can observe any intermediate cache state.
                // Commit only iterations that ran, including fallthrough.
                if *discard_hits && let Some(cache) = self.dcache.as_mut() {
                    for i in 0..progress.iterations {
                        let address = VirtualAddress(start + u64::from(i * stride));
                        let physical = address.direct_physical(true).expect("guarded KSEG0 page");
                        if let Some(line) = cache.hit_mut(address, physical) {
                            line.invalidate();
                            if timed {
                                stalls += hit - miss;
                            }
                        }
                    }
                }
                progress
            }
            RegionData::None => region.code.run_with_hi_lo(
                &mut self.cpu.gpr,
                [&mut self.hi_lo.hi, &mut self.hi_lo.lo],
                &mut [0; dcache::LINE_BYTES],
                0,
                limit,
            ),
            RegionData::ReadOnly { inputs, divides } => {
                let cost = if timed {
                    u64::from(cpu_stall::DIVIDE_WORD) * divides.len() as u64
                } else {
                    0
                };
                let Some(limit) = with_stalls(cost) else {
                    engine.stats.observation_boundary += 1;
                    return None;
                };
                let Some(progress) = self.run_read_only_leaf(inputs, &region.code, limit) else {
                    engine.stats.data_guard += 1;
                    return None;
                };
                engine.stats.reads += u64::from(progress.iterations) * inputs.len() as u64;
                stalls = cost * u64::from(progress.iterations);
                if let LoopExit::SideExit(index) = progress.exit
                    && let Some(stall) = self.cpu_stall.as_mut()
                {
                    // Only divides before the last retirement have elapsed.
                    // An exit to a trapping TEQ can end on DIV itself.
                    let (prefix, _) = &region.side_exits[usize::from(index)];
                    let retired = prefix.retired;
                    for &divide in divides {
                        if divide < retired {
                            stalls += u64::from(cpu_stall::DIVIDE_WORD);
                        } else if divide == retired {
                            stall.pending = cpu_stall::DIVIDE_WORD;
                        }
                    }
                }
                progress
            }
        };
        let iterations = u64::from(progress.iterations);
        let taken_slots = u64::from(progress.extra_slots);
        let mut count = base_retired * iterations + taken_slots - skipped;
        stalls += access_cost * iterations - skipped_stalls;
        let mut trailing = region.timing.trailing;
        if timed_head {
            // Exit zero stops at the head or commits its taken slot. Later
            // exits have passed the head, including any rejoining slot.
            let partial = matches!(progress.exit, LoopExit::SideExit(index) if index != 0);
            stalls += iterations + u64::from(partial) - taken_slots;
        }
        let mut observed_edge = None;
        self.cpu.pc = match progress.exit {
            LoopExit::BackEdge => {
                // Retry a stream after the slot wait. Its reservation may
                // have ended, or the next line may require ordinary access.
                if matches!(region.data, RegionData::Stream(_)) {
                    observed_edge = Some(edge);
                }
                start
            }
            LoopExit::Fallthrough => end,
            LoopExit::SideExit(index) => {
                let (prefix, timing) = &region.side_exits[usize::from(index)];
                if timed {
                    stalls += u64::from(timing.internal);
                }
                trailing = timing.trailing;
                if prefix.annuls_slot
                    && let Some(stall) = self.cpu_stall.as_mut()
                {
                    // A stop at fallthrough still observes the owed clock.
                    stall.pending = 1;
                }
                count += u64::from(prefix.retired);
                engine.stats.reads += u64::from(prefix.reads);
                engine.stats.side_exits += 1;
                // A conditional fill can return to an enclosing loop. Its
                // ordinary branch and slot both retired. Offer that edge
                // to the dispatcher just as a stepped slot would, after
                // the usual stop, event and instruction-view checks.
                if matches!(region.data, RegionData::Fill(_)) && prefix.target.0 < start.0 {
                    observed_edge = Some(DelaySlot {
                        branch_pc: VirtualAddress(start.0 + 4 * (u64::from(prefix.retired) - 2)),
                        resume_pc: prefix.target,
                    });
                }
                prefix.target
            }
        };
        // A final access has retired but its successor has not. Only
        // interlocks between completed iterations have already elapsed.
        if timed && let Some(producer) = trailing {
            if !matches!(progress.exit, LoopExit::SideExit(_)) {
                stalls -= across;
            }
            self.leave_native_interlock(producer);
        }
        if pending_indexed_slot {
            // The generated branch selects the successor, but its store
            // still has to execute on either outcome, including fallthrough.
            count -= 1;
            self.cpu.delay_slot = Some(DelaySlot {
                branch_pc: edge.branch_pc,
                resume_pc: self.cpu.pc,
            });
            self.cpu.pc = VirtualAddress(end.0 - 4);
        }
        debug_assert!(count + stalls <= ticks);
        self.advance_native_time(count, stalls);
        engine.stats.entries += 1;
        engine.stats.zero_retirement_entries += u64::from(count == 0);
        engine.stats.iterations += iterations;
        #[cfg(test)]
        REGION_ITERATIONS.with(|total| total.set(total.get() + iterations));
        engine.stats.retired += count;
        Some((count, observed_edge))
    }

    // Keep any hit that can write back or publish on the ordinary
    // instruction path. The word walk also stops on any hit.
    fn cache_walk_limit(
        &mut self,
        start: u64,
        limit: NonZeroU32,
        stride: u32,
        discard_hits: bool,
    ) -> Option<NonZeroU32> {
        if !start.is_multiple_of(u64::from(stride))
            || !self.cached_kseg0(VirtualAddress(start))
            || self.mi_repeat_active()
        {
            return None;
        }
        // Stay on one direct-mapped page so ADDIU remains linear.
        let bound = limit.get().min((4096 - (start as u32 & 4095)) / stride);
        if discard_hits {
            return NonZeroU32::new(bound);
        }
        let mut count = 0;
        while count < bound {
            let address = VirtualAddress(start + u64::from(count * stride));
            let physical = address.direct_physical(true)?;
            if self
                .dcache
                .as_mut()
                .and_then(|cache| cache.hit_mut(address, physical))
                .is_some()
            {
                break;
            }
            let remaining =
                dcache::LINE_BYTES as u32 - address.0 as u32 % dcache::LINE_BYTES as u32;
            count = bound.min(count + remaining / stride);
        }
        NonZeroU32::new(count)
    }
}

struct DecodedLoop {
    annul_head_slot: bool,
    operations: Vec<Operation>,
    condition: Expression,
    take_when_true: bool,
    data: RegionData,
    side_exits: Vec<(SideExit, PrefixExit)>,
}

impl DecodedLoop {
    fn compile(
        self,
        compilation: &mut Compilation,
        stats: &mut NativeCpuStats,
        words: &[u32],
        cop0: &super::Cop0,
        leaf_start: Option<usize>,
    ) -> Plan {
        let (delay_slot, body) = self.operations.split_last().expect("loop has a slot");
        let (side_exits, prefixes): (Vec<_>, Vec<_>) = self.side_exits.into_iter().unzip();
        // The caller has no loads. All but the closing branch pair
        // retire before the leaf, stored after the caller in the plan.
        // A paired likely head counts as one retirement on the continuing
        // path and never executes a memory slot there.
        let (path, before) = if let Some(caller_len) = leaf_start {
            (&words[caller_len..], caller_len - 2)
        } else if self.annul_head_slot {
            (&words[2..], 1)
        } else {
            (words, 0)
        };
        let timing = AccessTiming::for_path(path, cop0, &self.data);
        let prefixes = prefixes
            .into_iter()
            .enumerate()
            .map(|(index, prefix)| {
                let timing = if self.annul_head_slot && index == 0 {
                    AccessTiming::default()
                } else {
                    AccessTiming::for_path(
                        &path[..usize::from(prefix.retired) - before],
                        cop0,
                        &self.data,
                    )
                };
                (prefix, timing)
            })
            .collect();
        let compiled = compilation.attempt(stats, || {
            CompiledLoop::compile(Loop {
                body,
                condition: lower_expression(self.condition),
                take_when_true: self.take_when_true,
                delay_slot: *delay_slot,
                side_exits: &side_exits,
            })
        });
        let Some(code) = compiled else {
            return Plan::CompileFailed;
        };
        stats.compiled_bytes += code.code_bytes() as u64;
        Plan::Ready(Box::new(Region {
            annul_head_slot: self.annul_head_slot,
            data: self.data,
            timing,
            side_exits: prefixes,
            code,
        }))
    }
}

// Compile the cursor update, branch and slot. The host handles
// CACHE effects separately. All four guest instructions retire.
fn extract_cache_walk(ops: &mut Vec<IntegerOp>, slot: u32) -> Option<RegionData> {
    use Action::{Cache, Write};
    use Expression::{Binary as Bin, Value};
    use Operand::{Constant as C, Register as R};

    let [first, second, delay] = ops.as_slice() else {
        return None;
    };
    let (cache, increment, index) = if slot == 0 {
        (first, second, 0)
    } else {
        (second, first, 1)
    };
    let Cache {
        base: R(base),
        displacement: 0,
        operation: operation @ (0x11 | 0x15),
    } = cache.0
    else {
        return None;
    };
    let Write {
        output,
        expression: Bin(Binary::WordAdd, R(input), C(step)),
    } = increment.0
    else {
        return None;
    };
    if input != output {
        return None;
    }
    let next_line = match (index, step, &delay.0) {
        (0, 4, _) if input == base => None,
        (
            1,
            16,
            Write {
                output: dst,
                expression: Value(R(src)),
            },
        ) if input != base && *dst == base && *src == input => Some(input),
        _ => return None,
    };
    ops.remove(index);
    Some(RegionData::CacheWalk {
        base,
        next_line,
        discard_hits: next_line.is_some() && operation == 0x11,
    })
}

enum PrefixStart {
    Registers { minimum: usize },
    CachedWord,
}

/// Form the next lookup address, leaving that load to ordinary execution.
/// A leading LW uses the entry base only once, before any register writes.
fn lookup_prefix(
    words: &[u32],
    start: VirtualAddress,
    cop0: &super::Cop0,
    prefix: PrefixStart,
) -> Option<DecodedLoop> {
    let mut operations = Vec::new();
    let (minimum, data, reads) = match prefix {
        PrefixStart::Registers { minimum } => (minimum, RegionData::None, 0),
        PrefixStart::CachedWord => {
            let Action::Load {
                output,
                base: Operand::Register(base),
                displacement,
                width: DataWidth::Word,
                unsigned: false,
            } = IntegerOp::lower(*words.first()?, Some(cop0))?.0
            else {
                return None;
            };
            if output == 0 {
                return None;
            }
            operations.push(Operation::LoadWord { output, offset: 0 });
            let line = CacheLine {
                base,
                displacement,
                span: 4,
                reads: 1,
                writes: 0,
            };
            (crate::icache::LINE_BYTES / 4, RegionData::Line(line), 1)
        }
    };
    for &word in &words[operations.len()..] {
        match IntegerOp::lower(word, Some(cop0))?.0 {
            Action::Write { output, expression } => operations.push(Operation::Write {
                output,
                expression: lower_expression(expression),
            }),
            Action::Load { .. } => break,
            _ => return None,
        }
    }
    let count = operations.len();
    if count < minimum || count == words.len() {
        return None;
    }
    let always = Expression::Value(Operand::Constant(1));
    let exit = SideExit {
        operation: count - 1,
        condition: lower_expression(always),
        take_when_true: true,
        slot: ExitSlot::Always,
    };
    // The unconditional exit commits the final write. The loop's own
    // branch and slot are unreachable, so no whole iteration is counted.
    operations.push(Operation::Write {
        output: 0,
        expression: lower_expression(always),
    });
    Some(DecodedLoop {
        annul_head_slot: false,
        operations,
        condition: always,
        take_when_true: false,
        data,
        side_exits: vec![(
            exit,
            PrefixExit {
                annuls_slot: false,
                retired: count as u8,
                reads,
                target: VirtualAddress(start.0 + 4 * count as u64),
            },
        )],
    })
}

fn decode_loop(
    words: &[u32],
    start: VirtualAddress,
    end: VirtualAddress,
    cop0: &super::Cop0,
) -> Option<DecodedLoop> {
    let [body @ .., branch, slot] = words else {
        return None;
    };
    let Some(IntegerOp(Action::Branch {
        condition,
        take_when_true,
        likely,
        link: false,
        displacement,
    })) = IntegerOp::lower(*branch, Some(cop0))
    else {
        return None;
    };
    let target = end
        .0
        .wrapping_sub(4)
        .wrapping_add_signed(i64::from(displacement) * 4);
    if target != start.0 {
        return None;
    }

    let mut operations = body
        .iter()
        .chain([slot])
        .map(|word| IntegerOp::lower(*word, Some(cop0)))
        .collect::<Option<Vec<_>>>()?;
    let cache_miss = if likely {
        None
    } else {
        extract_cache_walk(&mut operations, *slot)
    };
    let mut side_exits = Vec::new();
    if !likely && let Some(update) = stream::Stream::update(&operations, condition, take_when_true)
    {
        return Some(update);
    }
    if !likely && indexed::starts_lookup(&operations) {
        return indexed::Indexed::decode(operations, condition, take_when_true);
    }
    if !likely && let Some(stream) = stream::Stream::decode(&operations, condition, take_when_true)
    {
        return Some(stream);
    }
    if !likely && let Action::Load { width, .. } = &operations[0].0 {
        if matches!(width, DataWidth::Word)
            && let Some(scan) = stream::Scan::word(&operations, condition, take_when_true)
        {
            return Some(scan);
        }
        match width {
            DataWidth::Byte if operations.len() == 7 => {
                return indexed::Indexed::decode(operations, condition, take_when_true);
            }
            DataWidth::Halfword
                if operations
                    .iter()
                    .any(|op| matches!(op.0, Action::Branch { .. })) =>
            {
                return conditional::Lookup::decode(operations, condition, take_when_true);
            }
            _ => {}
        }
    }
    // A taken likely head can commit a pure register slot on exit.
    // Other slots replay from the branch. On fallthrough the slot is
    // annulled, so neither path changes the loop's data guards.
    // A likely backedge can also end an ordinary straight-line body.
    let annul_head_slot = matches!(
        operations.first(),
        Some(IntegerOp(Action::Branch { likely: true, .. }))
    );
    if annul_head_slot {
        if body.len() < 2 {
            return None;
        }
        let IntegerOp(Action::Branch {
            condition,
            take_when_true,
            likely: true,
            link: false,
            displacement,
        }) = operations.remove(0)
        else {
            return None;
        };
        let (slot, retired, target) = if matches!(operations[0].0, Action::Write { .. }) {
            let target = (start.0 + 4).wrapping_add_signed(i64::from(displacement) * 4);
            (ExitSlot::ExitOnly, 2, VirtualAddress(target))
        } else {
            operations[0] = IntegerOp::lower(0, Some(cop0))?;
            (ExitSlot::ContinueOnly, 0, start)
        };
        side_exits.push((
            SideExit {
                operation: 0,
                condition: lower_expression(condition),
                take_when_true,
                slot,
            },
            PrefixExit {
                annuls_slot: false,
                retired,
                reads: 0,
                target,
            },
        ));
    }
    let mut conditional_fill = None;
    if let Some(index) = operations
        .iter()
        .position(|op| matches!(op.0, Action::Branch { .. }))
    {
        // Leave a real body instruction for the slot. The terminal branch
        // and its slot cannot serve as a nested branch's delay slot.
        if index + 2 >= operations.len() {
            return None;
        }
        let IntegerOp(Action::Branch {
            condition,
            take_when_true,
            likely: false,
            link: false,
            displacement,
        }) = operations.remove(index)
        else {
            return None;
        };
        let target = (start.0 + (index as u64 + 1 + u64::from(annul_head_slot)) * 4)
            .checked_add_signed(i64::from(displacement) * 4)?;
        if !likely && !annul_head_slot && !(start.0..end.0).contains(&target) {
            conditional_fill = fill::Fill::after_exit(&mut operations, index);
        }
        if target < end.0 && conditional_fill.is_none() {
            return None;
        }
        let branch = SideExit {
            operation: index,
            condition: lower_expression(condition),
            take_when_true,
            slot: ExitSlot::Always,
        };
        let prefix = PrefixExit {
            annuls_slot: false,
            retired: index as u8 + 2,
            reads: 0,
            target: VirtualAddress(target),
        };
        side_exits.push((branch, prefix));
    }
    if annul_head_slot && !likely {
        return stream::Scan::decode(operations, condition, take_when_true, side_exits);
    }
    let fill = if !side_exits.is_empty() {
        conditional_fill
    } else if likely {
        fill::Fill::likely_slot(&mut operations)
    } else {
        fill::Fill::extract(&mut operations)
    };
    let mut registers_written = 0u32;
    let mut base_register = None;
    let mut min_displacement = i16::MAX;
    let mut max_displacement = i16::MIN;
    let mut reads = 0;
    let mut writes = 0;
    let mut arithmetic = false;
    // Keep every multiply wait internal to a complete iteration. A multiply
    // in the branch slot would leave unfinished clocks at a budget exit.
    let straight = !likely && side_exits.is_empty() && fill.is_none() && cache_miss.is_none();
    // The first operation in a paired likely loop is exit-only or a no-op.
    for (index, op) in operations
        .iter()
        .enumerate()
        .skip(usize::from(annul_head_slot))
    {
        let (base, displacement) = match op.0 {
            Action::HiLo {
                operation: HiLoOperation::MultiplyWord { .. },
                ..
            } if straight && index + 1 < operations.len() => {
                arithmetic = true;
                continue;
            }
            Action::HiLo {
                operation: HiLoOperation::ReadHi | HiLoOperation::ReadLo,
                destination: output,
                ..
            } if straight => {
                arithmetic |= output != 0;
                registers_written |= 1 << output;
                continue;
            }
            Action::Write { output, .. } => {
                arithmetic |= output != 0;
                registers_written |= 1 << output;
                continue;
            }
            Action::Load {
                output,
                base: Operand::Register(base),
                displacement,
                width: DataWidth::Word,
                unsigned: false,
            } => {
                reads += 1;
                registers_written |= 1 << output;
                (base, displacement)
            }
            Action::Store {
                base: Operand::Register(base),
                displacement,
                width: DataWidth::Word,
                ..
            } => {
                writes += 1;
                (base, displacement)
            }
            _ => return None,
        };
        if *base_register.get_or_insert(base) != base || displacement.rem_euclid(4) != 0 {
            return None;
        }
        min_displacement = min_displacement.min(displacement);
        max_displacement = max_displacement.max(displacement);
    }
    if !arithmetic {
        return None;
    }
    // A displacement of one joins the annul path at the same PC. If
    // the slot changes the cached address, keep the original side exit
    // so the next load translates again with the new base.
    if annul_head_slot
        && side_exits[0].1.target.0 == start.0 + 8
        && let Action::Write { output, .. } = operations[0].0
        && base_register != Some(output)
    {
        side_exits[0].0.slot = ExitSlot::Rejoin;
    }
    let data = if let Some(walk) = cache_miss {
        walk
    } else if let Some(fill) = fill {
        RegionData::Fill(fill)
    } else if let Some(base) = base_register {
        let width = i32::from(max_displacement) - i32::from(min_displacement) + 4;
        if (likely && writes != 0)
            || (!likely && !side_exits.is_empty())
            || registers_written & (1 << base) != 0
            || width > dcache::LINE_BYTES as i32
        {
            return None;
        }
        RegionData::Line(CacheLine {
            base,
            displacement: min_displacement,
            span: width as u8,
            reads,
            writes,
        })
    } else {
        RegionData::None
    };
    let mut operations: Vec<_> = operations
        .into_iter()
        .map(|op| match op.0 {
            Action::Write { output, expression } => Operation::Write {
                output,
                expression: lower_expression(expression),
            },
            Action::Load {
                output,
                displacement,
                ..
            } => Operation::LoadWord {
                output,
                offset: (displacement - min_displacement) as u8,
            },
            Action::Store {
                source,
                displacement,
                ..
            } => Operation::StoreWord {
                source: lower_operand(source),
                offset: (displacement - min_displacement) as u8,
            },
            Action::HiLo {
                operation: HiLoOperation::MultiplyWord { signed },
                left,
                right,
                ..
            } => Operation::MultiplyWord {
                left: lower_operand(left),
                right: lower_operand(right),
                signed,
            },
            Action::HiLo {
                operation: HiLoOperation::ReadHi,
                destination: output,
                ..
            } => Operation::ReadHi { output },
            Action::HiLo {
                operation: HiLoOperation::ReadLo,
                destination: output,
                ..
            } => Operation::ReadLo { output },
            _ => unreachable!("validated loop operations"),
        })
        .collect();
    let (condition, take_when_true) = if likely {
        // Exit on fallthrough before the slot runs. The remaining path
        // always takes the backedge, after executing the real slot.
        side_exits.push((
            SideExit {
                operation: operations.len() - 1,
                condition: lower_expression(condition),
                take_when_true: !take_when_true,
                slot: ExitSlot::ContinueOnly,
            },
            PrefixExit {
                annuls_slot: true,
                retired: words.len() as u8 - 1 - u8::from(annul_head_slot),
                reads: 0,
                target: end,
            },
        ));
        operations.push(Operation::Write {
            output: 0,
            expression: lower_expression(Expression::Value(Operand::Constant(0))),
        });
        (Expression::Value(Operand::Constant(1)), true)
    } else {
        (condition, take_when_true)
    };
    for (exit, prefix) in &mut side_exits {
        let executed = exit.operation + usize::from(exit.slot != ExitSlot::ContinueOnly);
        prefix.reads = operations[..executed]
            .iter()
            .filter(|op| matches!(op, Operation::LoadWord { .. }))
            .count() as u8;
    }
    Some(DecodedLoop {
        annul_head_slot,
        operations,
        condition,
        take_when_true,
        data,
        side_exits,
    })
}

fn lower_operand(operand: Operand) -> pinch64_native::Operand {
    match operand {
        Operand::Constant(value) => pinch64_native::Operand::Immediate(value),
        Operand::Register(index) => pinch64_native::Operand::Register(index),
    }
}

fn lower_expression(expression: Expression) -> pinch64_native::Expression {
    use pinch64_native::{Binary as Native, Expression as NativeExpression};
    let (binary, left, right) = match expression {
        Expression::Value(value) => return NativeExpression::Value(lower_operand(value)),
        Expression::Binary(binary, left, right) => (binary, left, right),
    };
    let binary = match binary {
        Binary::Equal => Native::Equal,
        Binary::SignedLessThan => Native::SignedLessThan,
        Binary::UnsignedLessThan => Native::UnsignedLessThan,
        Binary::And => Native::And,
        Binary::Or => Native::Or,
        Binary::Xor => Native::Xor,
        Binary::Nor => Native::Nor,
        Binary::WordAdd => Native::WordAdd,
        Binary::WordSubtract => Native::WordSubtract,
        Binary::DoublewordAdd => Native::DoublewordAdd,
        Binary::DoublewordSubtract => Native::DoublewordSubtract,
        Binary::WordShiftLeft => Native::WordShiftLeft,
        Binary::WordShiftRightLogical => Native::WordShiftRightLogical,
        Binary::WordShiftRightArithmetic => Native::WordShiftRightArithmetic,
        Binary::DoublewordShiftLeft => Native::DoublewordShiftLeft,
        Binary::DoublewordShiftRightLogical => Native::DoublewordShiftRightLogical,
        Binary::DoublewordShiftRightArithmetic => Native::DoublewordShiftRightArithmetic,
    };
    NativeExpression::Binary(binary, lower_operand(left), lower_operand(right))
}

#[cfg(test)]
#[path = "native_tests.rs"]
mod tests;
