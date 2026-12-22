// SPDX-License-Identifier: GPL-3.0-or-later

//! Research hook for a coarser CPU runtime (feature `flat-runtime`).
//!
//! The guest keeps its own kernel. An external engine runs bounded bursts of
//! ordinary instructions over this machine's registers and RDRAM. Anything
//! it does not implement, including every device register, COP0 operation,
//! exception and unusual arithmetic case, returns to [`Machine::step`].
//! No recognition of guest code is involved.
//!
//! The declared contract differs from the reference one:
//! * no guest cache is modeled, so memory is coherent and CACHE does nothing;
//! * each burst instruction owes [`TICKS`] CPU ticks, paid after the burst
//!   through the ordinary stall path that clocks RSP, DMA and devices;
//! * the FPU Inexact flag is not maintained by the engine.
//!
//! All guest state stays in [`Machine`], so a snapshot needs no engine state.

use super::*;

/// CPU ticks per burst instruction, fixed for every title.
pub const TICKS: u32 = 2;
/// Most instructions the CPU runs before devices catch up.
pub const QUANTUM: i64 = 1024;
/// Ticks an idle CPU passes at once while the RSP is running.
const ACTIVE_IDLE: u64 = 256;
/// Ticks an idle CPU passes at once while only timed devices can wake it.
const QUIET_IDLE: u64 = 1 << 20;

const PAGES: usize = 1 << 20;
/// Page map flags beside the physical page base.
pub const NO_READ: u32 = 1;
pub const NO_WRITE: u32 = 2;
pub const UNFILLED: u32 = 4;

/// One burst's view of the machine. Every field is guest state except the
/// page map, which holds host translations.
pub struct FlatBurst<'a> {
    pub gpr: &'a mut [u64; 32],
    pub fpr: &'a mut [u64; 32],
    pub hi: &'a mut u64,
    pub lo: &'a mut u64,
    pub fcsr: &'a mut u32,
    pub ram: &'a mut [u8],
    /// Hidden RDRAM values and the written-page bitmap, kept as
    /// `hidden_rdram::transfer` does for each store.
    pub hidden: &'a mut [u8],
    pub written: &'a mut [u64],
    /// One entry per 4 KiB virtual page of the 32-bit address space.
    pub map: &'a mut [u32],
    /// The map entry of an [`UNFILLED`] page.
    pub fill: &'a mut dyn FnMut(u32) -> u32,
    pub pc: u64,
    /// `(branch_pc, resume_pc)` when the PC is a live delay slot at the end.
    pub slot: Option<(u64, u64)>,
    /// Instructions left. A final delay slot can pass zero.
    pub left: i64,
    pub cop1: bool,
    /// Nearest rounding with Inexact not enabled.
    pub fast_fp: bool,
    pub full_fpr: bool,
}

/// Why a burst ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FlatExit {
    Quantum,
    /// The instruction at the PC needs the reference step.
    Step,
    /// The PC names a branch to itself with an empty slot.
    Idle,
}

/// A CPU engine for [`Machine::set_flat_engine`].
pub trait FlatEngine: Send {
    fn burst(&mut self, burst: &mut FlatBurst<'_>) -> FlatExit;
    /// RDRAM pages (a bitmap) written since the last burst other than by it.
    fn pages_written(&mut self, pages: &[u64]);
    fn as_any(&mut self) -> &mut dyn std::any::Any;
}

/// Host attribution, not guest state.
#[derive(Clone, Copy, Debug)]
pub struct FlatStats {
    pub bursts: u64,
    pub burst_instructions: u64,
    pub steps: u64,
    /// Reference steps by primary opcode.
    pub step_opcodes: [u64; 64],
    pub idle_ticks: u64,
    /// Guest time at which the caches were dropped.
    pub engaged_at: Option<u64>,
}

impl Default for FlatStats {
    fn default() -> Self {
        Self {
            bursts: 0,
            burst_instructions: 0,
            steps: 0,
            step_opcodes: [0; 64],
            idle_ticks: 0,
            engaged_at: None,
        }
    }
}

pub(crate) struct Flat {
    engine: Option<Box<dyn FlatEngine>>,
    map: Box<[u32]>,
    mapped: Vec<u32>,
    pub(crate) engaged: bool,
    pub(crate) tlb_dirty: bool,
    /// Pages whose map entries now refuse loads and stores because deferred
    /// RDP output may depend on them.
    guarded: Vec<(u64, u64)>,
    any_guarded: bool,
    stats: FlatStats,
}

impl Flat {
    fn new(engine: Box<dyn FlatEngine>, ram_bytes: usize) -> Self {
        let mut map = vec![UNFILLED | NO_READ | NO_WRITE; PAGES].into_boxed_slice();
        for page in 0..0x20000 {
            let physical = page << 12;
            let entry = if physical < ram_bytes {
                physical as u32
            } else {
                NO_READ | NO_WRITE
            };
            map[0x80000 + page] = entry;
            map[0xa0000 + page] = entry;
        }
        Self {
            engine: Some(engine),
            map,
            mapped: Vec::new(),
            engaged: false,
            tlb_dirty: false,
            guarded: vec![(0, 0); (ram_bytes / 0x1000).div_ceil(64)],
            any_guarded: false,
            stats: FlatStats::default(),
        }
    }

    /// Follow the RDRAM pages that deferred RDP output guards. An access
    /// there takes the reference step, which publishes the output if needed.
    fn guard(&mut self, dp: Option<&crate::dp::Dpc>) {
        let deferred = dp.is_some_and(crate::dp::Dpc::output_deferred);
        if !deferred && !self.any_guarded {
            return;
        }
        self.any_guarded = deferred;
        let mut changed = false;
        for (index, held) in self.guarded.iter_mut().enumerate() {
            let wanted = dp.map_or((0, 0), |dp| dp.guarded_page_words(index));
            let mut bits = (held.0 ^ wanted.0) | (held.1 ^ wanted.1);
            *held = wanted;
            changed |= bits != 0;
            while bits != 0 {
                let bit = bits.isolate_lowest_one();
                let page = index * 64 + bits.trailing_zeros() as usize;
                bits ^= bit;
                let entry = (page as u32) << 12
                    | if wanted.0 & bit != 0 { NO_READ } else { 0 }
                    | if wanted.1 & bit != 0 { NO_WRITE } else { 0 };
                self.map[0x80000 + page] = entry;
                self.map[0xa0000 + page] = entry;
            }
        }
        if changed {
            self.forget_mapped();
        }
    }

    fn forget_mapped(&mut self) {
        for page in self.mapped.drain(..) {
            self.map[page as usize] = UNFILLED | NO_READ | NO_WRITE;
        }
    }
}

/// The map entry of a page outside KSEG0 and KSEG1.
fn fill(cop0: &Cop0, guarded: &[(u64, u64)], address: u32) -> u32 {
    let ram_bytes = guarded.len() * 64 * 0x1000;
    let address = VirtualAddress(address as i32 as u64);
    let page = |access| match cop0.tlb.translate(address, access) {
        Translation::Mapped(mapped) if (mapped.physical.0 as usize) < ram_bytes => {
            Some(mapped.physical.0 & !0xfff)
        }
        _ => None,
    };
    let guards = |base: u32| {
        let page = (base >> 12) as usize;
        let (read, write) = guarded[page / 64];
        (((read >> (page % 64)) as u32 & 1) * NO_READ)
            | (((write >> (page % 64)) as u32 & 1) * NO_WRITE)
    };
    match (page(Access::Load), page(Access::Store)) {
        (Some(base), Some(_)) => base | guards(base),
        (Some(base), None) => base | guards(base) | NO_WRITE,
        _ => NO_READ | NO_WRITE,
    }
}

impl Machine {
    /// Attach a research CPU engine. It takes over at the first instruction
    /// the guest runs from KSEG0 RDRAM above the exception vectors.
    pub fn set_flat_engine(&mut self, engine: Box<dyn FlatEngine>) {
        self.flat = Some(Box::new(Flat::new(engine, self.ram.len())));
    }

    pub fn has_flat_engine(&self) -> bool {
        self.flat.is_some()
    }

    pub fn flat_engine(&mut self) -> Option<(&mut dyn FlatEngine, FlatStats)> {
        let flat = self.flat.as_mut()?;
        Some((flat.engine.as_mut()?.as_mut(), flat.stats))
    }

    pub(crate) fn flat_engaged(&self) -> bool {
        self.flat.as_ref().is_some_and(|flat| flat.engaged)
    }

    /// Publish dirty data lines to RDRAM and drop both caches.
    fn engage_flat(&mut self) -> bool {
        if self.mi_repeat_active()
            || self.mi_upper_active()
            || self.rdp_output_deferred()
            || !self.rdram_map().is_identity(self.ram.len())
        {
            return false;
        }
        if let Some(cache) = self.dcache.take() {
            for (physical, bytes) in cache.dirty_lines() {
                let start = physical.0 as usize;
                let range = start..start + bytes.len();
                if range.end > self.ram.len() {
                    continue;
                }
                self.ram[range.clone()].copy_from_slice(&bytes);
                crate::hidden_rdram::transfer(self.hidden_rdram.as_mut(), &self.ram, range);
            }
        }
        self.icache = None;
        let now = self.cpu.time.ticks();
        let flat = self.flat.as_mut().expect("checked by the caller");
        flat.engaged = true;
        flat.stats.engaged_at = Some(now);
        true
    }

    /// Run one burst if every condition of the contract holds here. Returns
    /// the retired instructions, or `None` to use the reference step.
    pub(super) fn run_flat(&mut self, request: &RunRequest, retired: u64) -> Option<u64> {
        let pc = self.cpu.pc.0;
        let flat = self.flat.as_ref()?;
        if !flat.engaged
            && (!(0xffff_ffff_8000_0400..0xffff_ffff_8000_0000 + self.ram.len() as u64)
                .contains(&pc)
                || self.cpu.delay_slot.is_some()
                || !self.engage_flat())
        {
            return None;
        }
        let cop0 = self.cop0.as_ref()?;
        let stall = self.cpu_stall.as_mut()?;
        let ready = self.cpu.delay_slot.is_none()
            && request.stop_at.is_none()
            && stall.count_writeback.is_none()
            && !stall.invalidated_fetch
            && !stall.interrupt_delay
            && cop0.address_mode().0 == OperatingMode::Kernel
            && !cop0.error_level()
            && cop0.watch_lo & 3 == 0;
        if !ready || self.mi_repeat_active() || self.mi_upper_active() {
            self.count_flat_step(pc);
            return None;
        }
        let left = i64::try_from(request.instruction_budget - retired)
            .unwrap_or(i64::MAX)
            .min(QUANTUM);
        let mut flat = self.flat.take().expect("checked");
        if std::mem::take(&mut flat.tlb_dirty) {
            flat.forget_mapped();
        }
        flat.guard(self.dp.as_ref());
        let mut engine = flat.engine.take().expect("no nested burst");
        let cop0 = self.cop0.as_ref().expect("checked");
        let hidden = self
            .hidden_rdram
            .as_mut()
            .expect("the full console profile");
        if let Some(pages) = hidden.other_writes() {
            engine.pages_written(pages);
            hidden.clear_other_writes();
        }
        let (hidden, written) = hidden.values_and_pages();
        let (fpr, fcsr) = self.cop1.registers_and_fcsr();
        let cop1 = cop0.cop1_usable();
        let guarded = &flat.guarded;
        let mapped = &mut flat.mapped;
        let mut burst = FlatBurst {
            gpr: &mut self.cpu.gpr,
            fpr,
            hi: &mut self.hi_lo.hi,
            lo: &mut self.hi_lo.lo,
            ram: &mut self.ram,
            hidden,
            written,
            map: &mut flat.map,
            fill: &mut |address| {
                mapped.push(address >> 12);
                fill(cop0, guarded, address)
            },
            pc,
            slot: None,
            left,
            cop1,
            fast_fp: cop1 && *fcsr & (3 | 1 << 7) == 0,
            full_fpr: cop0.full_fpr_width(),
            fcsr,
        };
        let exit = engine.burst(&mut burst);
        let count = (left - burst.left) as u64;
        self.cpu.pc = VirtualAddress(burst.pc);
        self.cpu.delay_slot = burst.slot.map(|(branch, resume)| DelaySlot {
            branch_pc: VirtualAddress(branch),
            resume_pc: VirtualAddress(resume),
        });
        let mut owed = count as u32 * TICKS;
        flat.stats.bursts += 1;
        flat.stats.burst_instructions += count;
        if exit == FlatExit::Idle && count == 0 {
            // Nothing the CPU does can change what it waits for. Pass time
            // to the next device or timer edge, then test interrupts.
            let now = self.cpu.time;
            let ticks = if self.rsp_or_dma_active() {
                ACTIVE_IDLE
            } else {
                let timer = self.cop0.as_ref().expect("checked").next_timer_tick(now);
                self.device_deadlines
                    .next
                    .min(timer)
                    .saturating_sub(now.ticks())
                    .clamp(1, QUIET_IDLE)
            };
            owed = ticks as u32;
            flat.stats.idle_ticks += ticks;
        }
        flat.engine = Some(engine);
        self.flat = Some(flat);
        if owed == 0 {
            self.count_flat_step(pc);
            return None;
        }
        self.cop0.as_mut().expect("checked").tlb.advance_by(count);
        let stall = self.cpu_stall.as_mut().expect("checked");
        stall.cop1_result = None;
        stall.pending += owed;
        Some(count)
    }

    fn count_flat_step(&mut self, pc: u64) {
        let word = VirtualAddress(pc)
            .direct_physical(true)
            .and_then(|physical| self.ram.get(physical.0 as usize..)?.first_chunk::<4>())
            .map_or(0, |bytes| u32::from_be_bytes(*bytes));
        let flat = self.flat.as_mut().expect("engaged");
        flat.stats.steps += 1;
        flat.stats.step_opcodes[(word >> 26) as usize] += 1;
    }
}

/// A bare CPU over RDRAM, for comparing an engine with [`Machine::run`].
#[derive(Clone, Debug, PartialEq)]
pub struct FlatProbe {
    pub gpr: [u64; 32],
    pub fpr: [u64; 32],
    pub hi: u64,
    pub lo: u64,
    pub fcsr: u32,
    pub pc: u64,
    pub slot: Option<(u64, u64)>,
    pub ram: Vec<u8>,
}

impl FlatProbe {
    /// Run `instructions` with the reference CPU under the given COP0 Status.
    pub fn run_reference(&mut self, status: u32, instructions: u64) -> crate::RunReport {
        let mut machine = Machine::with_ram(VirtualAddress(self.pc), 0);
        machine.ram = std::mem::take(&mut self.ram).into_boxed_slice();
        machine.cop0 = Some(Cop0 {
            status,
            ..Cop0::default()
        });
        machine.cpu.gpr = self.gpr;
        machine.cpu.delay_slot = self.slot.map(|(branch, resume)| DelaySlot {
            branch_pc: VirtualAddress(branch),
            resume_pc: VirtualAddress(resume),
        });
        machine.hi_lo.hi = self.hi;
        machine.hi_lo.lo = self.lo;
        let (fpr, fcsr) = machine.cop1.registers_and_fcsr();
        (*fpr, *fcsr) = (self.fpr, self.fcsr);
        let report = machine.run(RunRequest {
            stop_at: None,
            instruction_budget: instructions,
            event_at: None,
        });
        self.ram = vec![0; machine.ram.len()];
        machine.read_rdram_for_host(&mut self.ram);
        self.gpr = machine.cpu.gpr;
        (self.hi, self.lo) = (machine.hi_lo.hi, machine.hi_lo.lo);
        let (fpr, fcsr) = machine.cop1.registers_and_fcsr();
        (self.fpr, self.fcsr) = (*fpr, *fcsr);
        self.pc = machine.cpu.pc.0;
        self.slot = machine
            .cpu
            .delay_slot
            .map(|slot| (slot.branch_pc.0, slot.resume_pc.0));
        report
    }
}
