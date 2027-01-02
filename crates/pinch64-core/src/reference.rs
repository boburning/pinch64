// SPDX-License-Identifier: GPL-3.0-or-later

use crate::cartridge::ParallelSave;
use crate::cop0::{Cop0, Cop0Move, OperatingMode, PendingWatch};
use crate::cop1::{
    Computation, Cop1Binary, Cop1Condition, Cop1MemoryOp, Cop1Transfer, Cop1TransferKind,
    Cop1Unary, TransferResult,
};
use crate::cpu_stall;
use crate::dcache::{self, DataLine};
use crate::hidden_rdram::Rdram;
use crate::icache::{InstructionCache, InstructionLine, LINE_BYTES};
use crate::integer_ir::HiLoOperation;
use crate::integer_ir::{
    CheckedArithmetic, Cop2Transfer, DataWidth, DoublewordShift, IntegerEffect, IntegerOp,
    LinkedTransfer, MergeTransfer, direct_jump_target, supported_cache_op,
};
use crate::m1::{Ai, Si};
use crate::mi::MipsInterface;
use crate::pi::Pi;
use crate::ri;
use crate::sp_memory::SpLocalMemory;
use crate::tlb::{TlbOperation, TranslatedAddress, Translation};
use crate::{
    Access, DelaySlot, ExecutionExit, IntegerIrReport, Machine, PhysicalAddress, RunReport,
    RunRequest, SoftwareException, TlbFault, VirtualAddress,
};
use std::ops::Range;

#[cfg(test)]
mod active_idle_tests;
#[cfg(test)]
mod count_wait_tests;
#[cfg(test)]
mod count_write_tests;
#[cfg(test)]
mod dma_stalls;
pub(crate) mod fast;
#[cfg(test)]
mod fp_tests;
mod idle;
#[cfg(test)]
mod integer_fault_tests;
#[cfg(test)]
mod interrupt_cache_tests;
#[cfg(test)]
mod likely_tests;
#[cfg(test)]
mod nop_prefix_tests;
mod poll;
#[cfg(test)]
mod poll_tests;
#[cfg(feature = "rdp-output-window")]
mod rdp_window;
mod resident;
mod rsp_lead;
#[cfg(test)]
mod rsp_lead_tests;
#[cfg(test)]
mod status_poll_tests;
mod store_loop;
#[cfg(test)]
mod sw_fetch_tests;
use idle::IdleLoop;
#[cfg(feature = "rdp-output-window")]
pub use rdp_window::RdpDrawProgress;
pub(crate) use rsp_lead::RspLead;

enum InstructionFlow {
    Sequential,
    DeferInterrupt,
    WaitForDmem,
    Delayed(DelaySlot),
    Redirect(VirtualAddress),
    GeneralException {
        code: u32,
        coprocessor_error: u32,
        exit: ExecutionExit,
    },
}

enum Step {
    Retired { used_ir: bool },
    Waiting,
}

#[derive(Default)]
struct Fetch {
    word: u32,
    replaced_line: Option<InstructionLine>,
    displaced_row: Option<ri::DisplacedRow>,
    /// Ticks that the fill took from the RDP.
    contended: u32,
}

const IDLE_BRANCH: u32 = 0x1000_ffff; // beq $zero, $zero, .

impl Machine {
    /// Execute covered instructions until the first requested stop or fault.
    pub fn run(&mut self, request: RunRequest) -> RunReport {
        self.run_engine::<false>(request).run
    }

    /// Run a request using integer IR where covered and reference execution otherwise.
    pub fn run_integer_ir(&mut self, request: RunRequest) -> IntegerIrReport {
        self.run_engine::<true>(request)
    }

    fn run_engine<const INTEGER_IR: bool>(&mut self, request: RunRequest) -> IntegerIrReport {
        let mut observed_edge = None;
        let mut store_loop_cache = store_loop::Cache::default();
        // Store tracking sees only stepped stores (see `code_record`).
        let tracking_stores = self
            .code_observer
            .as_ref()
            .is_some_and(|observer| observer.tracks_stores());
        // The retire record counts at the step (see `retire_record`).
        let counting_retired = self
            .code_observer
            .as_ref()
            .is_some_and(|observer| observer.retire.is_some());
        // A request changes none of what this depends on: when the exact engine
        // takes over within one, the host does not want the fast one.
        let awaits_fast = !INTEGER_IR && self.awaits_fast();
        let mut idle_probes = poll::Probes::default();
        let mut retired = 0;
        let mut ir_retired = 0;
        // The host may have changed devices between requests, and a restore
        // or an integer IR request may have left a stale idle hint.
        self.reschedule_devices();
        self.idle_hint = false;
        self.rdp_defer_active = self.rdp_deferral;
        // Integer IR stays a lockstep oracle and never leads.
        self.rsp_lead.open(!INTEGER_IR, request.event_at);
        if !self.rdp_defer_active {
            // A request with deferral disabled publishes prior output first.
            self.publish_rdp_output();
        }
        if self.fast.is_some() {
            if !self.rdp_output_pending()
                && self
                    .dp
                    .as_mut()
                    .is_some_and(crate::dp::Dpc::finish_applied_output)
            {
                // The rest of the tick of the step that submitted it. The
                // devices get there with the next sync, as after any step.
                self.advance_tick(self.cpu.time, true);
            }
            let exit;
            (exit, retired) = self.run_fast(&request, 0);
            if let Some(exit) = exit {
                return self.finish_cpu_request(exit, retired, 0);
            }
        }
        if let Err(exit) = self.resume_cpu_tick(&request) {
            return self.finish_cpu_request(exit, retired, 0);
        }
        let exit = loop {
            debug_assert!(
                !self
                    .rsp
                    .as_ref()
                    .is_some_and(crate::rsp::Rsp::cpu_clock_tick_pending)
            );
            if self.rdp_output_pending() {
                break ExecutionExit::RdpOutputPending;
            }
            if let Some(exit) = request.boundary(&self.cpu, retired) {
                break exit;
            }
            // Test the debt once before entering either stall path. Keep
            // integer IR stepping every tick as the oracle for the skip.
            if let Some(stall) = self.cpu_stall
                && stall.pending != 0
            {
                if !INTEGER_IR && stall.pending >= 2 {
                    match self.skip_stall_ticks(&request, stall.pending) {
                        Ok(false) => {}
                        Ok(true) => continue,
                        Err(exit) => break exit,
                    }
                }
                self.advance_cpu_stall();
                if let Err(exit) = self.advance_rsp_clock() {
                    break exit;
                }
                continue;
            }
            // A DMEM transaction in progress precedes interrupt delivery
            // and every new instruction, including idle entry.
            if let Some(read) = self.cpu_stall.and_then(|stall| stall.dmem_read) {
                match self.service_dmem_read::<INTEGER_IR>(read) {
                    Ok(Step::Waiting) => {}
                    Ok(Step::Retired { used_ir }) => {
                        retired += 1;
                        ir_retired += u64::from(used_ir);
                    }
                    Err(exit) => break exit,
                }
                if let Err(exit) = self.advance_rsp_clock() {
                    break exit;
                }
                continue;
            }
            if self.cop0.as_ref().is_some_and(Cop0::tlb_shut_down) {
                break ExecutionExit::TlbShutdown;
            }
            // A postponed watch is taken at the first boundary with EXL
            // clear, before that instruction issues. Step until then.
            // Like an interrupt, it waits out a displaced slot word.
            let displaced = self.displaced_slot();
            let watch_pending = match self.cop0.as_mut() {
                Some(cop0) if cop0.watch_pending.is_some() => {
                    if !cop0.exception_level()
                        && !displaced
                        && let Some(watch) = cop0.watch_pending.take()
                    {
                        cop0.enter_general_exception(&self.cpu, 23);
                        self.cpu.pc = cop0.general_vector();
                        self.flush_cpu_pipeline();
                        break ExecutionExit::WatchpointDelivered {
                            address: watch.address,
                            access: if watch.store {
                                Access::Store
                            } else {
                                Access::Load
                            },
                        };
                    }
                    true
                }
                _ => false,
            };
            // A newly unmasked request leaves one ordinary successor.
            // Keep it out of every batch, including a jump's resume PC.
            let deferred = self.cpu_stall.is_some_and(|s| s.interrupt_delay);
            // A displaced slot word also holds a ready interrupt back.
            let may_batch = !INTEGER_IR
                && !deferred
                && !displaced
                && !watch_pending
                && !tracking_stores
                && !awaits_fast;
            // Idle windows still pass at once. Everything that runs code
            // in a batch stays off, so each instruction passes the step.
            let may_run = may_batch && !counting_retired;
            // Evaluating every RCP source is costly; skip it when COP0 would
            // ignore the line anyway.
            let rcp_interrupt = self
                .cop0
                .as_ref()
                .is_none_or(Cop0::rcp_interrupt_observable)
                && if INTEGER_IR {
                    self.rcp_interrupt_requested()
                } else {
                    self.cached_rcp_interrupt_requested()
                };
            if let Some(cop0) = self.cop0.as_mut()
                && !deferred
                && !displaced
                && cop0.interrupt_ready(rcp_interrupt)
            {
                cop0.set_coprocessor_error(0);
                cop0.enter_general_exception(&self.cpu, 0);
                self.cpu.pc = cop0.general_vector();
                self.flush_cpu_pipeline();
                break ExecutionExit::InterruptDelivered;
            }
            if awaits_fast {
                if self.try_enter_fast() {
                    let exit;
                    (exit, retired) = self.run_fast(&request, retired);
                    if let Some(exit) = exit {
                        return self.finish_cpu_request(exit, retired, ir_retired);
                    }
                    continue;
                }
                if self.rdp_output_pending() {
                    continue;
                }
            }
            if may_batch && idle_probes.take_hint(self) {
                // Where the idle code stands as a window opens.
                let idle_pc = self.cpu.pc.0;
                // A leading RSP has already clocked a bounded window for
                // a status poll. Self-branches keep their projection path.
                if self.rsp_or_dma_active()
                    && (observed_edge.is_none() || !self.rsp_lead.ahead_of(self.cpu.time))
                {
                    let (count, exit) = self.retire_active_rsp_idle(&request, retired);
                    retired += count;
                    self.observe_idle_skip(idle_pc, count);
                    if let Some(exit) = exit {
                        break exit;
                    }
                    if count != 0 {
                        // RSP work can end between an idle branch and its
                        // slot. An earlier backedge no longer names entry.
                        observed_edge = None;
                        continue;
                    }
                } else {
                    let skipped = idle_probes.try_skip(self, &request, retired);
                    if skipped != 0 {
                        retired += skipped;
                        self.observe_idle_skip(idle_pc, skipped);
                        // A NOP prefix may end at a stop or inside the loop.
                        // The observed backedge then no longer describes entry.
                        observed_edge = None;
                        continue;
                    }
                }
            }
            // Consume the edge even when its target must step. A DMEM
            // wait can retire that target later, outside the step below.
            let batch_edge = observed_edge.take().filter(|_| may_run);
            if let Some(edge) = batch_edge
                && let Some(count) =
                    self.run_store_loop(&request, retired, edge, &mut store_loop_cache)
            {
                retired += count;
                continue;
            }
            // Integer IR keeps the single-step path.
            // While the fast engine waits, only code that it never takes
            // over runs in a batch.
            let run = if may_run {
                self.run_resident(&request, retired)
            } else if awaits_fast
                && !deferred
                && !displaced
                && !watch_pending
                && Self::precedes_fast(self.cpu.pc)
                && !self.runs_ram()
            {
                self.run_vectors(&request, retired)
            } else {
                None
            };
            if let Some(run) = run {
                retired += run.retired;
                let completed = match run.completed_slot {
                    Ok(slot) => slot,
                    Err(exit) => break exit,
                };
                observed_edge = completed.filter(|slot| slot.resume_pc.0 < slot.branch_pc.0);
                continue;
            }
            let prior_slot = self.cpu.delay_slot;
            match self.step::<INTEGER_IR, false>(None) {
                Ok(Step::Waiting) => continue,
                Ok(Step::Retired { used_ir }) => {
                    retired += 1;
                    ir_retired += u64::from(used_ir);
                    if !INTEGER_IR {
                        observed_edge = prior_slot.filter(|slot| {
                            self.cpu.delay_slot.is_none()
                                && self.cpu.pc == slot.resume_pc
                                && slot.resume_pc.0 < slot.branch_pc.0
                        });
                    }
                }
                Err(exit) => {
                    let (ExecutionExit::AddressError { address, access }, Some(cop0)) =
                        (exit, self.cop0.as_mut())
                    else {
                        break exit;
                    };
                    cop0.enter_address_error(&self.cpu, address, access);
                    self.cpu.pc = cop0.general_vector();
                    self.flush_cpu_pipeline();
                    break ExecutionExit::AddressErrorDelivered { address, access };
                }
            }
            if self.rdp_output_pending() {
                // The tick's tail waits for the host's RDP output.
                continue;
            }
            if let Err(exit) = self.advance_rsp_clock() {
                break exit;
            }
        };
        self.finish_cpu_request(exit, retired, ir_retired)
    }

    // Only the host can apply RDP output. A failed RSP tick always exits
    // the request, so a retry can only be needed here, never on an
    // ordinary retirement or stall backedge.
    fn resume_cpu_tick(&mut self, request: &RunRequest) -> Result<(), ExecutionExit> {
        if self.rdp_output_pending() {
            return Err(ExecutionExit::RdpOutputPending);
        }
        if self
            .dp
            .as_mut()
            .is_some_and(crate::dp::Dpc::finish_applied_output)
        {
            self.advance_tick(self.cpu.time, true);
            self.advance_rsp_clock()?;
            // The submitting store's tail can itself submit more work.
            if self.rdp_output_pending() {
                return Err(ExecutionExit::RdpOutputPending);
            }
        }
        if let Some(rsp) = &self.rsp {
            debug_assert!(!rsp.publication_owed() || rsp.cpu_clock_tick_pending());
            if !rsp.cpu_clock_tick_pending() {
                return Ok(());
            }
            // A move refused only for publication belongs to the tick
            // that reached the boundary. Other retries follow it.
            if !rsp.publication_owed()
                && let Some(exit) = request.boundary(&self.cpu, 0)
            {
                return Err(exit);
            }
            self.issue_rsp_tick()?;
        }
        Ok(())
    }

    fn finish_cpu_request(
        &mut self,
        exit: ExecutionExit,
        retired: u64,
        ir_retired: u64,
    ) -> IntegerIrReport {
        self.catch_up_rsp_lead(false);
        self.rsp_lead.close();
        self.return_rsp();
        // Other entry points do not check deferred output.
        self.rdp_defer_active = false;
        IntegerIrReport {
            run: RunReport { exit, retired },
            ir_retired,
        }
    }

    fn flush_cpu_pipeline(&mut self) {
        self.cpu.delay_slot = None;
        if let Some(stall) = self.cpu_stall.as_mut() {
            stall.cop1_result = None;
            stall.count_writeback = None;
            stall.invalidated_fetch = false;
            stall.interrupt_delay = false;
            stall.dmem_read = None;
        }
    }

    /// A held load has passed translation, alignment and watch checks.
    /// The CPU cannot change its operands or mapping during the wait.
    /// On the grant tick use ordinary load and retirement semantics, even
    /// if this request uses a different engine than the issuing one.
    #[cold]
    fn service_dmem_read<const INTEGER_IR: bool>(
        &mut self,
        read: cpu_stall::DmemRead,
    ) -> Result<Step, ExecutionExit> {
        if self
            .rsp
            .as_ref()
            .is_some_and(crate::rsp::Rsp::dma_holds_dmem)
        {
            self.advance_wait_tick();
            return Ok(Step::Waiting);
        }
        self.cpu_stall.as_mut().expect("held load").dmem_read = None;
        self.step::<INTEGER_IR, false>(Some(read))
    }

    fn step<const INTEGER_IR: bool, const DRAW_PENDING: bool>(
        &mut self,
        read: Option<cpu_stall::DmemRead>,
    ) -> Result<Step, ExecutionExit> {
        // A held load also comes through here on its grant tick. After
        // a restore that can be the first step on the new path.
        if !DRAW_PENDING && self.code_observer.is_some() {
            self.observe_step();
        }
        // A pending-draw step has no retire hook. The draw window stays
        // closed while a retire record is on (`can_extend_pending_draw`).
        debug_assert!(
            !DRAW_PENDING
                || self
                    .code_observer
                    .as_ref()
                    .is_none_or(|observer| observer.retire.is_none())
        );
        self.stall_accrued = 0;
        let time = self
            .cpu
            .time
            .checked_next()
            .ok_or(ExecutionExit::RetirementExhausted)?;
        let pc = self.cpu.pc;
        let prefetched = self.cpu_stall.is_some_and(|stall| stall.invalidated_fetch);
        // The held instruction might have been overwritten during DMA.
        // Its original fetch latency is still due at retirement.
        let fetch = if let Some(read) = read {
            self.stall_accrued = read.fetch_cost;
            Fetch {
                word: read.instruction,
                ..Fetch::default()
            }
        } else if prefetched {
            Fetch {
                word: self
                    .icache
                    .as_ref()
                    .and_then(|cache| cache.invalidated_word(pc))
                    .expect("pending word retained by Index Invalidate I"),
                ..Fetch::default()
            }
        } else {
            self.fetch_instruction(pc)?
        };
        let instruction = fetch.word;
        if instruction & 0xffe0_ffff == 0x4000_4800
            && !prefetched
            && self.cpu_stall.is_some()
            && self.cached_kseg0(pc)
            && self.wait_for_count_refill(fetch.replaced_line.is_some())?
        {
            return Ok(Step::Waiting);
        }
        let count_writeback = self.cpu_stall.and_then(|stall| stall.count_writeback);
        let mut used_ir = false;
        let flow = if INTEGER_IR && let Some(op) = IntegerOp::lower(instruction, self.cop0.as_ref())
        {
            used_ir = true;
            match op.execute(&mut self.cpu.gpr, pc) {
                IntegerEffect::Sequential => Ok(InstructionFlow::Sequential),
                IntegerEffect::SoftwareException(exception) => {
                    Ok(Self::software_exception(exception))
                }
                IntegerEffect::ConditionalTrap {
                    condition,
                    left,
                    right,
                } => Ok(Self::conditional_trap(condition, left, right)),
                IntegerEffect::CheckedArithmetic { output, value } => {
                    Ok(self.write_arithmetic_result(output, value))
                }
                IntegerEffect::Jump { target, link } => self.jump(
                    target,
                    link,
                    matches!(instruction >> 26, 0x02 | 0x03),
                    ExecutionExit::UnsupportedInstruction { word: instruction },
                ),
                IntegerEffect::Branch {
                    taken,
                    likely,
                    link,
                    displacement,
                } => self.conditional_branch_with_link(
                    taken,
                    likely,
                    i64::from(displacement),
                    link,
                    ExecutionExit::UnsupportedInstruction { word: instruction },
                ),
                IntegerEffect::Load {
                    output,
                    address,
                    width,
                    unsigned,
                } => self.execute_integer_load(address, width, unsigned, output),
                IntegerEffect::Store {
                    value,
                    address,
                    width,
                } => self
                    .store_integer_value(address, width, value)
                    .map(|()| InstructionFlow::Sequential),
                IntegerEffect::Linked {
                    register,
                    address,
                    transfer,
                } => self.execute_linked_transfer(address, register, transfer),
                IntegerEffect::MoveCop0 { gpr, transfer } => {
                    self.execute_cop0_move(instruction, gpr, transfer)
                }
                IntegerEffect::ExceptionReturn => {
                    self.execute_exception_return(ExecutionExit::UnsupportedInstruction {
                        word: instruction,
                    })
                }
                IntegerEffect::Tlb(operation) => self.execute_tlb_operation(
                    operation,
                    ExecutionExit::UnsupportedInstruction { word: instruction },
                ),
                IntegerEffect::Cop1Binary(operation) => {
                    let full = self
                        .cop0
                        .as_ref()
                        .expect("COP1 operations require COP0")
                        .full_fpr_width();
                    Ok(self.execute_cop1_binary(operation, full))
                }
                IntegerEffect::Cop1Unary(operation) => {
                    let full = self
                        .cop0
                        .as_ref()
                        .expect("COP1 operations require COP0")
                        .full_fpr_width();
                    Ok(self.execute_cop1_unary(operation, full))
                }
                IntegerEffect::Cop1Condition(operation) => self.execute_cop1_condition(
                    operation,
                    ExecutionExit::UnsupportedInstruction { word: instruction },
                ),
                IntegerEffect::HiLo {
                    operation,
                    destination,
                    left,
                    right,
                } => self.execute_hi_lo(
                    operation,
                    destination,
                    left,
                    right,
                    ExecutionExit::UnsupportedInstruction { word: instruction },
                ),
                IntegerEffect::Merge {
                    register,
                    address,
                    transfer,
                } => self.execute_merge(address, register, transfer),
                IntegerEffect::Cop1Transfer(transfer) => {
                    Ok(self.execute_cop1_transfer(instruction, transfer))
                }
                IntegerEffect::Cop2Transfer { register, transfer } => {
                    Ok(self.execute_cop2_transfer(instruction, register, transfer))
                }
                IntegerEffect::Cop1Memory {
                    operation,
                    register,
                    address,
                } => self.execute_cop1_memory(operation, register, address),
                IntegerEffect::Cache { address, operation } => self.execute_cache(
                    address,
                    operation,
                    ExecutionExit::UnsupportedInstruction { word: instruction },
                ),
            }
        } else {
            self.execute(instruction)
        };
        // Stop before the fetch's cache fill or RDRAM row change shows.
        if matches!(
            flow,
            Err(ExecutionExit::UnsupportedInstruction { .. }
                | ExecutionExit::UnsupportedAddress { .. }
                | ExecutionExit::RdpOutputPending)
        ) {
            if let Some(line) = fetch.replaced_line {
                self.icache
                    .as_mut()
                    .expect("cache filled at fetch")
                    .restore_line(pc, line);
            }
            if let Some(row) = fetch.displaced_row {
                self.ri.as_mut().expect("RI at fetch").restore_read_row(row);
            }
            self.refund_rdp(fetch.contended);
        }
        let flow = flow?;
        if matches!(flow, InstructionFlow::WaitForDmem) {
            let read = cpu_stall::DmemRead {
                instruction,
                fetch_cost: self.stall_accrued,
            };
            debug_assert!(read.valid());
            self.cpu_stall.as_mut().expect("timed load").dmem_read = Some(read);
            return Ok(Step::Waiting);
        }
        self.finish_instruction(instruction, flow, count_writeback, prefetched)?;
        self.cpu.time = time;
        if DRAW_PENDING || !self.rdp_output_pending() {
            self.advance_tick(time, true);
        }
        if !DRAW_PENDING && let Some(observer) = &mut self.code_observer {
            observer.retired(pc.0, instruction);
            if let Some(retire) = &mut observer.retire {
                let call = crate::retire_record::call_target(
                    pc.0,
                    instruction,
                    &self.cpu,
                    retire.link_before,
                );
                retire.retired(pc.0 as u32, instruction, call);
            }
        }
        Ok(Step::Retired { used_ir })
    }

    /// Apply flow or deliver the exception before charging a retirement.
    /// Single steps and resident runs carry the same slot, delayed Count
    /// writeback, COP1 producer and outstanding stall across a cut.
    #[inline(always)]
    fn finish_instruction(
        &mut self,
        instruction: u32,
        flow: InstructionFlow,
        count_writeback: Option<u8>,
        prefetched: bool,
    ) -> Result<(), ExecutionExit> {
        let next_pc = VirtualAddress(self.cpu.pc.0.wrapping_add(4));
        let (pc, delay_slot) = match flow {
            InstructionFlow::WaitForDmem => unreachable!("held load cannot retire"),
            InstructionFlow::Sequential | InstructionFlow::DeferInterrupt => {
                match self.cpu.delay_slot {
                    Some(slot) => {
                        self.completed_slot_hint(slot, instruction);
                        (slot.resume_pc, None)
                    }
                    None => (next_pc, None),
                }
            }
            // A transfer in a live slot owns that slot's resume address as
            // its own delay slot.
            InstructionFlow::Delayed(slot) => (
                self.cpu.delay_slot.map_or(next_pc, |prior| prior.resume_pc),
                Some(slot),
            ),
            InstructionFlow::Redirect(target) => {
                // ERET and an untaken likely branch discard the sequential
                // instruction. Charge its clock without fetching or retiring it.
                self.charge_stall(1);
                (target, None)
            }
            InstructionFlow::GeneralException {
                code,
                coprocessor_error,
                exit,
            } => {
                let cop0 = self
                    .cop0
                    .as_mut()
                    .expect("exception instructions require COP0");
                cop0.set_coprocessor_error(coprocessor_error);
                cop0.enter_general_exception(&self.cpu, code);
                self.cpu.pc = cop0.general_vector();
                self.flush_cpu_pipeline();
                if let Some(stall) = self.cpu_stall.as_mut() {
                    match exit {
                        ExecutionExit::Cop1UnusableDelivered
                        | ExecutionExit::Cop2UnusableDelivered
                        | ExecutionExit::SoftwareExceptionDelivered {
                            exception: SoftwareException::Syscall | SoftwareException::Breakpoint,
                        } => stall.pending = cpu_stall::EARLY_EXCEPTION,
                        ExecutionExit::ReservedInstructionDelivered { word }
                            if matches!(word >> 26, 0x1c..=0x1f) =>
                        {
                            stall.pending = cpu_stall::EARLY_EXCEPTION;
                        }
                        ExecutionExit::ArithmeticOverflowDelivered
                        | ExecutionExit::SoftwareExceptionDelivered {
                            exception: SoftwareException::Trap,
                        } => stall.pending = cpu_stall::INTEGER_FAULT,
                        // Preserve any latency set by the faulting computation.
                        _ => {}
                    }
                }
                return Err(exit);
            }
        };
        self.cpu.pc = pc;
        self.cpu.delay_slot = delay_slot;
        if let Some(stall) = self.cpu_stall.as_mut() {
            if let Some(register) = count_writeback {
                // The consumer has read the earlier operand. Only schedule this
                // for consumers that leave the MFC0 destination intact.
                let value = &mut self.cpu.gpr[usize::from(register)];
                *value = next_count_sample(*value);
                stall.count_writeback = None;
            }
            // Refused operations and publication retries keep the word.
            if prefetched {
                stall.invalidated_fetch = false;
            }
            stall.interrupt_delay = matches!(flow, InstructionFlow::DeferInterrupt);
            stall.retire(instruction, self.stall_accrued);
        }
        Ok(())
    }

    /// A stall tick issues no instruction or interrupt and still clocks the
    /// timers and DMA. The caller checks the boundary and clocks the RSP.
    fn advance_cpu_stall(&mut self) -> bool {
        let Some(stall) = self.cpu_stall.as_mut().filter(|stall| stall.pending > 0) else {
            return false;
        };
        stall.pending -= 1;
        self.advance_wait_tick();
        true
    }

    fn advance_wait_tick(&mut self) {
        let time = self.cpu.time.checked_next().expect("checked the next tick");
        self.cpu.time = time;
        self.advance_tick(time, false);
    }

    /// Clocks a CPU-clocked RSP for the tick at the current time. Its DPC moves
    /// can submit RDP commands, which the next loop iteration holds for.
    #[inline]
    fn advance_rsp_clock(&mut self) -> Result<bool, ExecutionExit> {
        if self.rsp_lead.covers(self.cpu.time)
            || !self
                .rsp
                .as_ref()
                .is_some_and(crate::rsp::Rsp::cpu_clock_active)
        {
            return Ok(false);
        }
        self.advance_active_rsp_clock()
    }

    // Keep cadence and bus setup off the halted RSP path.
    #[inline(never)]
    fn advance_active_rsp_clock(&mut self) -> Result<bool, ExecutionExit> {
        if crate::rsp::Rsp::cpu_clock_phase(self.cpu.time) {
            if self.start_rsp_lead() {
                return Ok(true);
            }
            self.issue_rsp_tick()?;
            return Ok(true);
        }
        Ok(false)
    }

    /// An ordinary RSP tick or its retry after a refusal.
    fn issue_rsp_tick(&mut self) -> Result<(), ExecutionExit> {
        let (rsp, mut dpc) = self.rsp_with_dpc().expect("active or pending RSP tick");
        let issued = rsp
            .cpu_clock_tick(&mut dpc)
            .map_err(|exit| self.rsp_exit(exit))?;
        self.rsp_blocks.record_tick(issued);
        Ok(())
    }

    /// Advances timers, devices and DMA to `time` after the instruction there,
    /// or through a stall tick, which retires nothing and leaves Random.
    #[inline(always)]
    fn advance_tick(&mut self, time: crate::GuestTime, retirement: bool) {
        if let Some(cop0) = self.cop0.as_mut() {
            cop0.advance(time, retirement);
        }
        if self.fast.is_some() {
            // The devices follow the RSP, which follows the CPU.
            return;
        }
        if time.ticks() < self.device_deadlines.next {
            debug_assert!(
                !self.any_device_due(time),
                "a device became due before its scheduled deadline at {time:?}"
            );
            // Diagnostic devices keep the deadline at zero.
            debug_assert!(self.devices.is_none());
            if self.rsp.as_ref().is_some_and(crate::rsp::Rsp::dma_active) {
                self.advance_sp_transfer(self.cpu.time);
            }
            return;
        }
        self.advance_devices(time);
    }

    /// SP can be active between scheduled device ticks. Even a countdown
    /// tick makes the RI read history unknown, just as on a full device tick.
    #[inline]
    fn advance_sp_transfer(&mut self, time: crate::GuestTime) {
        let ram_bytes = self.ram.len();
        let rsp = self.rsp.as_mut().expect("active SP DMA");
        debug_assert!(rsp.dma_active());
        rsp.advance_dma(
            time.ticks(),
            &mut self.ram,
            self.hidden_rdram.as_mut(),
            || {
                self.ri
                    .as_ref()
                    .map_or(crate::ri::RdramMap::Linear(ram_bytes), |ri| {
                        ri.memory_map(ram_bytes, time)
                    })
            },
            self.ai_observer.as_deref_mut(),
        );
        if let Some(ri) = &mut self.ri {
            ri.forget_read_rows();
        }
    }

    #[inline(never)]
    fn advance_devices(&mut self, time: crate::GuestTime) {
        if let Some(devices) = self.devices.as_mut() {
            devices.advance(time, &mut self.ram);
        }
        self.advance_dpc(time);
        // Most ticks change no device. Each `due` check is exact, so skipping
        // an advance that is not due, and the RI decode only those need,
        // leaves guest behavior unchanged.
        let ram_bytes = self.ram.len();
        let (ri, map_time) = (self.ri.as_ref(), self.cpu.time);
        let mut map = None;
        let mut layout = || {
            *map.get_or_insert_with(|| {
                ri.map_or(crate::ri::RdramMap::Linear(ram_bytes), |ri| {
                    ri.memory_map(ram_bytes, map_time)
                })
            })
        };
        let mut dma = false;
        if let Some(si) = self.cartridge_si.as_mut().filter(|si| si.due(time)) {
            dma |= si.rdram_span().is_some();
            if let (Some(fast), Some(span)) = (self.fast.as_mut(), si.rdram_span()) {
                fast.device_writes(span);
            }
            si.advance(time, &mut self.ram, self.hidden_rdram.as_mut(), layout());
        }
        if let Some(ai) = self.cartridge_ai.as_mut()
            && ai.due(time.ticks())
        {
            dma |= ai.rdram_spans()[0].is_some_and(|(_, bytes, _)| bytes != 0);
            if let Some(nonzero) = ai.advance(time.ticks(), &self.ram, layout())
                && let Some(observer) = self.ai_observer.as_mut()
            {
                observer.sampled(nonzero);
            }
        }
        let (lines, video_read) = self.vi.as_mut().map_or((0, None), |vi| {
            vi.advance(time.ticks(), self.cpu_stall.is_some())
        });
        if let Some(pi) = self.pi.as_mut()
            && pi.due(time, self.cartridge_save.as_ref())
        {
            dma |= !pi.dma_idle();
            if let (Some(fast), Some(span)) = (self.fast.as_mut(), pi.rdram_span()) {
                fast.device_writes(span);
            }
            let cartridge = self.cartridge.as_deref();
            let from_rom = pi.advance(
                time,
                Rdram {
                    data: &mut self.ram,
                    hidden: self.hidden_rdram.as_mut(),
                    repeat: None,
                },
                cartridge,
                self.cartridge_save.as_mut(),
                crate::pi::DevelopmentBoards {
                    is_viewer: self.is_viewer.as_mut(),
                    sc64: self.sc64.as_mut(),
                    disk_drive: self.disk_drive.as_mut(),
                },
                layout(),
            );
            if let Some((range, address)) = from_rom
                && let Some(cartridge) = cartridge
                && let Some(observer) = self.code_observer.as_mut()
            {
                let written = &self.ram[range.clone()];
                observer.copied_from_rom(time, range, address, written, cartridge);
            }
        }
        if let Some(drive) = self.disk_drive.as_mut()
            && drive.next_due().is_some_and(|due| due <= time.ticks())
        {
            drive.advance(time);
        }
        if let (Some(drive), Some(cop0)) = (&self.disk_drive, self.cop0.as_mut()) {
            cop0.set_cartridge_interrupt(drive.interrupt());
        }
        if let Some(rsp) = self.rsp.as_mut().filter(|rsp| rsp.dma_active()) {
            dma = true;
            rsp.advance_dma(
                time.ticks(),
                &mut self.ram,
                self.hidden_rdram.as_mut(),
                layout,
                self.ai_observer.as_deref_mut(),
            );
        }
        if let Some(ri) = &mut self.ri {
            if lines != 0 {
                ri.refresh_lines(lines);
            }
            // Other DMA on this tick leaves the bus order unknown.
            if dma {
                ri.forget_read_rows();
            } else if let Some(address) = video_read
                && (address.0 as usize) < ram_bytes
                && ri.memory_map(ram_bytes, map_time).is_identity(ram_bytes)
            {
                ri.video_read(address.0 as usize);
            }
        }
        self.device_deadlines = self.next_device_deadlines();
        self.scheduled_device_interrupts = None;
    }

    /// Only the VI service differs between ordinary ticks and intervals
    /// with no RDRAM traffic. Inspect the other devices once for both.
    fn next_device_deadlines(&mut self) -> crate::machine::DeviceDeadlines {
        if self.devices.is_some() {
            return crate::machine::DeviceDeadlines::default();
        }
        let due = [
            self.dp.as_ref().and_then(crate::dp::Dpc::next_due),
            self.cartridge_si.as_ref().and_then(Si::next_due),
            self.cartridge_ai.as_mut().and_then(Ai::next_due),
            self.pi
                .as_ref()
                .and_then(|pi| pi.next_due(self.cartridge_save.as_ref())),
            self.disk_drive
                .as_ref()
                .and_then(crate::disk_drive::DiskDrive::next_due),
        ]
        .into_iter()
        .flatten()
        .min()
        .unwrap_or(u64::MAX);
        crate::machine::DeviceDeadlines {
            next: self
                .vi
                .as_ref()
                .map_or(due, |vi| due.min(vi.next_service_tick())),
            idle: self
                .vi
                .as_ref()
                .map_or(due, |vi| due.min(vi.next_line_tick())),
        }
    }

    /// The committed interval ends before any line boundary or DMA.
    /// Consume its VI reads even if a request boundary stops us here.
    fn finish_idle_video(&mut self) {
        let now = self.cpu.time;
        if now.ticks() < self.device_deadlines.next {
            return;
        }
        let vi = self.vi.as_mut().expect("VI request during idle");
        debug_assert!(now.ticks() < vi.next_line_tick());
        let bytes = self.ram.len();
        let mut ri = self
            .ri
            .as_mut()
            .filter(|ri| ri.memory_map(bytes, now).is_identity(bytes));
        while let Some(address) = vi.take_read(now.ticks()) {
            if (address.0 as usize) < bytes
                && let Some(ri) = &mut ri
            {
                ri.video_read(address.0 as usize);
            }
        }
        // No other service could have advanced inside this interval.
        debug_assert!(now.ticks() < self.device_deadlines.idle);
        self.device_deadlines.next = vi.next_service_tick().min(self.device_deadlines.idle);
    }

    /// Whole idle iterations change time and Random. A timed poll can
    /// also replace one unobserved Count sample in a dirty cache line.
    /// A cached NOP prefix also advances PC, and a counting slot its
    /// register. Leave the first possible
    /// event to ordinary stepping. Polling stalls advance guest time
    /// without changing Random or consuming the retirement budget.
    #[cold]
    #[inline(never)]
    fn skip_idle_loop(&mut self, request: &RunRequest, retired_in_request: u64) -> u64 {
        let pc = self.cpu.pc;
        let now = self.cpu.time;
        let leading = self.rsp_lead.ahead_of(now);
        debug_assert!(!self.rsp_or_dma_active() || leading);
        // Recomputed after the latest full tick; zero means not yet known.
        if self.device_deadlines.next == 0
            || self.devices.is_some()
            || self.cpu.delay_slot.is_some()
            || self.rdp_output_pending()
            || request
                .stop_at
                .is_some_and(|stop| stop == pc || stop == VirtualAddress(pc.0.wrapping_add(4)))
        {
            return 0;
        }
        let device_limit = self.device_deadlines.idle;
        let Some(cop0) = self.cop0.as_ref() else {
            return 0;
        };
        // The first tick at which something other than time can change.
        let mut limit = device_limit.min(cop0.next_timer_tick(now));
        if let Some(at) = request.event_at {
            limit = limit.min(at.ticks());
        }
        // Leave the budget room for the step that follows.
        let budget_left = request
            .instruction_budget
            .saturating_sub(retired_in_request)
            .saturating_sub(1);
        let room = limit.saturating_sub(now.ticks() + 1);
        let available = room.min(budget_left);
        let mut stalls = 0;
        let mut counted = None;
        let (ticks, advance_pc) = if let Some(fixed) = self.fixed_status_poll_len(cop0, request) {
            let (width, port) = fixed;
            // The uncached LW interlocks the CPU. A local RSP lead
            // covers elapsed clocks, including the load's stall.
            let room = if leading {
                room.min(self.rsp_lead.through() - now.ticks())
            } else {
                room
            };
            let most = budget_left / width;
            let mut iterations = 0;
            if let Some(port) = port {
                // The register service depends on the RCP phase at each
                // LW, and the test consumes the result immediately.
                let mut elapsed = 0;
                while iterations < most {
                    let cost = u64::from(
                        port.word_read(now.ticks() + elapsed) + cpu_stall::READ_INTERLOCK,
                    );
                    if elapsed + width + cost > room {
                        break;
                    }
                    elapsed += width + cost;
                    stalls += cost;
                    iterations += 1;
                }
            } else {
                let cost = u64::from(cpu_stall::UNCACHED_ACCESS);
                iterations = (room / (width + cost)).min(most);
                stalls = iterations * cost;
            }
            (iterations * width, false)
        } else if !leading && let Some(idle) = self.cached_idle_loop(cop0, pc) {
            let iterations = (room / idle.period()).min(budget_left / 2);
            stalls = iterations * (idle.period() - 2);
            counted = Some(idle);
            (iterations * 2, false)
        } else if !leading && let Some(until) = self.count_wait_span(cop0, request) {
            // SUBU immediately consumes MFC0. Direct diagnostics have no
            // stall clock and continue to take five ticks per iteration.
            let cost = if self.cpu_stall.is_some() {
                u64::from(cpu_stall::READ_INTERLOCK)
            } else {
                0
            };
            let iterations = (room.min(until) / (5 + cost)).min(budget_left / 5);
            stalls = iterations * cost;
            (iterations * 5, false)
        } else if let Some(poll) = self.cached_poll_cost(request, available) {
            let (issued, waits) = poll.repeat(self);
            stalls = waits;
            (issued, false)
        } else if leading {
            return 0;
        } else {
            (self.cached_nop_prefix(cop0, request, available), true)
        };
        if ticks < 4 {
            return 0;
        }
        if advance_pc {
            self.cpu.pc = VirtualAddress(pc.0 + 4 * ticks);
        }
        if let Some(idle) = counted {
            idle.retire_slots(self, 0, ticks);
        }
        self.cop0
            .as_mut()
            .expect("checked")
            .advance_without_timer(now, ticks);
        self.cpu.time = crate::GuestTime::from_ticks(now.ticks() + ticks + stalls);
        self.finish_idle_video();
        self.idle_ticks_skipped += ticks;
        self.stall_ticks_skipped += stalls;
        // `due` is monotonic, so the window's last tick covers all of it.
        debug_assert!(
            !self.any_device_due(self.cpu.time),
            "a device became due inside a skipped idle loop"
        );
        ticks
    }

    /// Some busy polls pad the loop head with NOPs. The branch distance
    /// only hints when to look. Require live instruction hits for every word.
    fn cached_nop_prefix(&self, cop0: &Cop0, request: &RunRequest, available: u64) -> u64 {
        let pc = self.cpu.pc;
        if cop0.address_mode().0 != OperatingMode::Kernel || !pc.0.is_multiple_of(4) {
            return 0;
        }
        let Some(cache) = self.icache.as_ref() else {
            return 0;
        };
        let mut count = 0;
        while count < available.min(64) {
            let address = VirtualAddress(pc.0.wrapping_add(count * 4));
            if request.stop_at == Some(address) || !address.is_kseg0() {
                break;
            }
            let Some(physical) = Self::cached_kernel_physical(cop0, address, Access::Fetch) else {
                break;
            };
            if cache.read(address, physical) != Some(0) {
                break;
            }
            count += 1;
        }
        count
    }

    /// Service an interval of CPU debt before Compare or another device
    /// is due, at most through the requested event. With active SP DMA
    /// step each beat and RSP issue in order. Otherwise advance a local
    /// RSP prefix as for idle loops, stopping before nonlocal operations.
    /// A failed RSP instruction keeps its issue tick owed.
    fn skip_stall_ticks(
        &mut self,
        request: &RunRequest,
        pending: u32,
    ) -> Result<bool, ExecutionExit> {
        debug_assert!(pending >= 2);
        // Recomputed after the latest full tick; zero means not yet known.
        if self.device_deadlines.next == 0 {
            return Ok(false);
        }
        let local_rsp = self.rsp_or_dma_active();
        let leading = self.rsp_lead.ahead_of(self.cpu.time);
        let now = self.cpu.time;
        // Stall ticks leave Random, so only the timer limits COP0.
        let mut limit = self.device_deadlines.next.min(
            self.cop0
                .as_ref()
                .map_or(u64::MAX, |cop0| cop0.next_timer_tick(now)),
        );
        if let Some(at) = request.event_at {
            // A stall tick may end at the event; the next boundary stops there.
            limit = limit.min(at.ticks().saturating_add(1));
        }
        let mut ticks = limit
            .saturating_sub(now.ticks() + 1)
            .min(u64::from(pending));
        if ticks < 2 {
            return Ok(false);
        }
        let mut exit = None;
        if leading {
            // The RSP already clocked these ticks.
            ticks = ticks.min(self.rsp_lead.through() - now.ticks());
        } else if local_rsp {
            debug_assert!(!self.rsp_lead.ahead_of(now));
            let rsp = self.rsp.as_mut().expect("checked active RSP or DMA");
            if rsp.dma_active() {
                self.service_sp_dma(ticks, None)?;
                return Ok(true);
            }
            if !rsp.local_clock_ready() {
                return Ok(false);
            }
            (ticks, exit) = rsp.run_local_clocks(now, ticks, &mut self.rsp_blocks);
            if ticks == 0 {
                debug_assert!(exit.is_none(), "a local RSP fault consumes its tick");
                return Ok(false);
            }
        }
        self.cpu.time = crate::GuestTime::from_ticks(now.ticks() + ticks);
        if let Some(stall) = self.cpu_stall.as_mut() {
            stall.pending -= ticks as u32;
        }
        self.stall_ticks_skipped += ticks;
        // `due` is monotonic, so the window's last tick covers all of it.
        debug_assert!(
            !self.any_device_due(self.cpu.time),
            "a device became due inside skipped stall ticks"
        );
        exit.map_or(Ok(true), Err)
    }

    /// The CPU is stalled or in an admitted cached idle loop. Advance DMA
    /// before RSP issue, including on a tick that replaces the word at its
    /// PC. Finish the last beat or a nonlocal issue on the ordinary path.
    /// Return whether the caller needs to check for external RSP effects.
    #[inline(never)]
    fn service_sp_dma(
        &mut self,
        ticks: u64,
        idle: Option<(IdleLoop, u64)>,
    ) -> Result<bool, ExecutionExit> {
        let now = self.cpu.time.ticks();
        let mut elapsed = 0;
        let (mut next, mut step) = crate::rsp::Rsp::clock_offsets(self.cpu.time);
        let mut issued = 0;
        let mut pairs = 0;
        let mut finish_rsp_tick = false;
        let mut fault = None;
        let ram_bytes = self.ram.len();
        // No CPU or other device can establish a new row in this window.
        // Clearing once has the same effect as clearing on every DMA tick.
        if let Some(ri) = &mut self.ri {
            ri.forget_read_rows();
        }
        let rsp = self.rsp.as_mut().expect("active SP DMA");
        debug_assert!(rsp.dma_active() && !rsp.cpu_clock_tick_pending());
        let layout = |time| {
            self.ri
                .as_ref()
                .map_or(crate::ri::RdramMap::Linear(ram_bytes), |ri| {
                    ri.memory_map(ram_bytes, time)
                })
        };
        while elapsed < ticks {
            elapsed += 1;
            let time = crate::GuestTime::from_ticks(now + elapsed);
            rsp.advance_dma(
                time.ticks(),
                &mut self.ram,
                self.hidden_rdram.as_mut(),
                || layout(time),
                self.ai_observer.as_deref_mut(),
            );
            if !rsp.dma_active() {
                finish_rsp_tick = true;
                break;
            }
            if elapsed != next || !rsp.cpu_clock_active() {
                continue;
            }
            match rsp.issue_local(&mut next, &mut step, ticks) {
                None => {
                    finish_rsp_tick = true;
                    break;
                }
                Some(Ok(issue)) => {
                    issued += issue.words;
                    if issue.poll {
                        // A whole poll includes this tick. Never consume
                        // the tick of the next read or cross a request cut.
                        debug_assert!(next - 1 <= ticks);
                        elapsed += rsp.advance_poll_dma(
                            next - elapsed - 1,
                            Rdram {
                                data: &mut self.ram,
                                hidden: self.hidden_rdram.as_mut(),
                                repeat: None,
                            },
                            || layout(time),
                            self.ai_observer.as_deref_mut(),
                        );
                    } else {
                        // A two-word busy-poll lap uses separate clocks.
                        pairs += u64::from(issue.words == 2);
                    }
                }
                Some(Err(exit)) => {
                    fault = Some(exit);
                    break;
                }
            }
        }
        // Publish the serviced prefix even on an error. These ticks each
        // ran the transfer clock, so none count as skipped stall ticks.
        if let Some((idle, prior)) = idle {
            idle.advance_cpu(self, prior, elapsed);
        } else {
            self.cpu.time = crate::GuestTime::from_ticks(now + elapsed);
            self.cpu_stall.as_mut().expect("entered stalled").pending -= elapsed as u32;
        }
        self.rsp_blocks.record_outside(issued, pairs);
        debug_assert!(!self.any_device_due(self.cpu.time));
        if let Some(exit) = fault {
            return Err(self.rsp_exit(exit));
        }
        if finish_rsp_tick {
            return self.advance_rsp_clock();
        }
        Ok(false)
    }

    fn rsp_or_dma_active(&self) -> bool {
        self.rsp
            .as_ref()
            .is_some_and(|rsp| !rsp.cpu_clock_idle() || rsp.dma_active())
    }

    /// Recognize MFC0 r,Count / SUBU r,r,start / SLTU r,r,bound /
    /// BNE r,zero,-4 / NOP. Recheck live I-cache hits and the complete
    /// register invariant even when resuming after an external stop.
    fn count_wait_span(&self, cop0: &Cop0, request: &RunRequest) -> Option<u64> {
        let pc = self.cpu.pc;
        if cop0.address_mode().0 != OperatingMode::Kernel
            || !pc.0.is_multiple_of(4)
            || !cop0.cached_kseg0()
        {
            return None;
        }
        let icache = self.icache.as_ref()?;
        let word = |offset| {
            let address = VirtualAddress(pc.0.wrapping_add(offset));
            if !address.is_kseg0() || request.stop_at == Some(address) {
                return None;
            }
            icache.read(address, address.direct_physical(true)?)
        };
        let mfc0 = word(0)?;
        let r = (mfc0 >> 16) & 31;
        if mfc0 != (0x4000_4800 | (r << 16)) || r == 0 || self.cpu.gpr[r as usize] != 1 {
            return None;
        }
        let operand = |instruction: u32, function| {
            let rt = (instruction >> 16) & 31;
            (rt != r && instruction == ((r << 21) | (rt << 16) | (r << 11) | function))
                .then_some(self.cpu.gpr[rt as usize])
        };
        let start = operand(word(4)?, 0x23)? as u32;
        let bound = operand(word(8)?, 0x2b)?;
        if word(12)? != (0x1400_fffc | (r << 21)) || word(16)? != 0 {
            return None;
        }
        // SUBU sign-extends; below this bound every successful unsigned
        // comparison lies in the nonnegative half, even across Count wrap.
        let now = self.cpu.time;
        let elapsed = u64::from(cop0.read_word(9, now, false)?.wrapping_sub(start));
        if bound > i32::MAX as u64 || elapsed >= bound {
            return None;
        }
        // Finish by the first failing value on the current Count phase,
        // with r still one and PC back at MFC0.
        Some(cop0.ticks_until_count(now, bound - elapsed))
    }

    /// Return the instructions per iteration for a stable status poll.
    /// LW AI_STATUS / BLTZ r,-2 / NOP, or
    /// LW status / ANDI r,r,3 / BNE r,zero,-3 / NOP or cached LD.
    /// Or LW VI_CURRENT / XORI r,r,line / BNE r,zero,-3 / NOP.
    /// These registers are side-effect free and stay constant until
    /// the scheduled device deadline. Require the whole register file to
    /// be unchanged after each iteration, including the delay-slot load.
    fn fixed_status_poll_len(
        &self,
        cop0: &Cop0,
        request: &RunRequest,
    ) -> Option<(u64, Option<cpu_stall::RcpReadPort>)> {
        let pc = self.cpu.pc;
        if self.cpu_stall.is_none()
            || cop0.address_mode().0 != OperatingMode::Kernel
            || !pc.0.is_multiple_of(4)
            || !cop0.cached_kseg0()
            || cop0.watch_lo & 3 != 0
            || self.mi_repeat_active()
            || self.mi_upper_active()
        {
            return None;
        }
        let word = |offset| {
            let address = VirtualAddress(pc.0.wrapping_add(offset));
            if !address.is_kseg0() || request.stop_at == Some(address) {
                return None;
            }
            self.icache
                .as_ref()?
                .read(address, address.direct_physical(true)?)
        };
        let load = word(0)?;
        let r = (load >> 16) & 31;
        if load >> 26 != 0x23 || r == 0 || (load >> 21) & 31 == r {
            return None;
        }
        let address = |op: u32| {
            VirtualAddress(
                self.cpu.gpr[((op >> 21) & 31) as usize].wrapping_add_signed(i64::from(op as i16)),
            )
        };
        let test = word(4)?;
        let operands = r << 21 | r << 16;
        let physical = address(load).kseg1_physical();
        if physical == Some(PhysicalAddress(0x0450_000c)) {
            // LW sign-extends the full FIFO bit. Sample again after
            // each AI deadline, even if the interrupt is masked.
            let status = self.cartridge_ai.as_ref()?.read(0x0c)?;
            return (test == 0x0400_fffe | (r << 21)
                && word(8) == Some(0)
                && (status as i32) < 0
                && sign_extend_word(status) == self.cpu.gpr[r as usize])
                .then_some((3, self.rcp_register_word(PhysicalAddress(0x0450_000c), 4)));
        }
        if word(8) != Some(0x1400_fffd | r << 21) {
            return None;
        }
        if physical == Some(PhysicalAddress(0x0440_0010)) {
            // VI_CURRENT is a half-line count with field parity in bit 0.
            // The next VI line bounds the skip even with interrupts masked.
            return (test & 0xffff_0000 == 0x3800_0000 | operands
                && word(12) == Some(0)
                && self.vi.as_ref().is_some_and(|vi| {
                    let result = vi.read(4) ^ (test & 0xffff);
                    result != 0 && u64::from(result) == self.cpu.gpr[r as usize]
                }))
            .then_some((4, self.rcp_register_word(PhysicalAddress(0x0440_0010), 4)));
        }
        if test != 0x3000_0003 | operands {
            return None;
        }
        let status = match physical {
            Some(p @ PhysicalAddress(0x0460_0010)) if self.pi.is_some() => {
                self.pi.as_ref().and_then(|pi| pi.read_word(p))
            }
            Some(PhysicalAddress(0x0480_0018)) => {
                self.cartridge_si.as_ref().and_then(|si| si.read(0x18))
            }
            _ => None,
        };
        if !status.is_some_and(|s| s & 3 != 0 && u64::from(s & 3) == self.cpu.gpr[r as usize]) {
            return None;
        }
        match word(12) {
            Some(0) => true,
            Some(slot) if slot >> 26 == 0x37 => {
                // The fixed cost covers only the status read. Even an
                // unchanged LD result can interlock with the next LW.
                let output = ((slot >> 16) & 31) as usize;
                if cpu_stall::GprRead::Load.interlocks(load, output) {
                    return None;
                }
                let stack = address(slot);
                if !stack.is_kseg0() || !stack.0.is_multiple_of(8) {
                    return None;
                }
                let p = stack.direct_physical(true)?;
                self.rdram_map().range(p, 8).is_some()
                    && self
                        .dcache
                        .as_ref()
                        .and_then(|cache| cache.hit(stack, p))
                        .is_some_and(|line| {
                            u64::from_be_bytes(line.read(p)) == self.cpu.gpr[output]
                        })
            }
            _ => false,
        }
        .then_some((4, physical.and_then(|p| self.rcp_register_word(p, 4))))
    }

    /// Retire the two idle CPU instructions without fetching or decoding them.
    /// The caller has handled owed ticks, CPU stalls and pending interrupts.
    #[inline(never)]
    fn retire_active_rsp_idle(
        &mut self,
        request: &RunRequest,
        retired_in_request: u64,
    ) -> (u64, Option<ExecutionExit>) {
        const MAX_TICKS: u64 = 4096;
        let branch = self.cpu.pc;
        let slot = VirtualAddress(branch.0.wrapping_add(4));
        if self.devices.is_some()
            || request
                .stop_at
                .is_some_and(|stop| stop == branch || stop == slot)
        {
            return (0, None);
        }
        let Some(cop0) = self.cop0.as_ref() else {
            return (0, None);
        };
        let Some(idle) = self.cached_idle_loop(cop0, branch) else {
            return (0, None);
        };
        let now = self.cpu.time;
        let rcp_interrupt_observable = cop0.rcp_interrupt_observable();
        let mut limit = self.device_deadlines.next.min(cop0.next_timer_tick(now));
        if let Some(at) = request.event_at {
            limit = limit.min(at.ticks());
        }
        // The run loop handles the next device, timer or request deadline.
        // A clock cap at the remaining budget is conservative when a load
        // interlocks and cannot consume a stall beyond the last retirement.
        let ticks = limit
            .saturating_sub(now.ticks())
            .saturating_sub(1)
            .min(request.instruction_budget - retired_in_request)
            .min(MAX_TICKS);
        if ticks == 0 {
            return (0, None);
        }

        self.idle_hint = true;
        self.stall_accrued = 0;
        let mut elapsed = 0;
        while elapsed < ticks {
            let remaining = ticks - elapsed;
            if self.rsp_lead.ahead_of(self.cpu.time) {
                // A leading RSP already clocked these ticks: pass them as
                // projection would. A lead can also start inside the window.
                elapsed += self.pass_rsp_lead_idle(remaining, elapsed, idle);
                if elapsed == ticks {
                    return (idle.retired(elapsed), None);
                }
            } else if remaining >= 3 {
                let (projected, exit) = self.project_idle_rsp_clocks(remaining, elapsed, idle);
                elapsed += projected;
                if exit.is_some() || elapsed == ticks {
                    return (idle.retired(elapsed), exit);
                }
            }

            let issue = if ticks - elapsed >= 2
                && self.rsp.as_ref().is_some_and(crate::rsp::Rsp::dma_active)
            {
                let issue = self.service_sp_dma(ticks - elapsed, Some((idle, elapsed)));
                elapsed = self.cpu.time.ticks() - now.ticks();
                issue
            } else {
                elapsed += 1;
                idle.retire_slots(self, elapsed - 1, elapsed);
                let retirement = idle.set_phase(self, elapsed);
                let time = crate::GuestTime::from_ticks(now.ticks() + elapsed);
                self.cpu.time = time;
                self.advance_tick(time, retirement);
                self.advance_rsp_clock()
            };
            // RSP issue can assert an IRQ or schedule an earlier DP edge,
            // even when the renderer needs no immediate publication. End
            // this window before projecting past a newly scheduled device.
            match issue {
                Err(exit) => return (idle.retired(elapsed), Some(exit)),
                Ok(true)
                    if self.device_deadlines.next < limit
                        || self.rdp_output_pending()
                        || rcp_interrupt_observable && self.rcp_interrupt_requested() =>
                {
                    return (idle.retired(elapsed), None);
                }
                Ok(_) => {}
            }
            if !self.rsp_or_dma_active() {
                return (idle.retired(elapsed), None);
            }
        }
        (idle.retired(elapsed), None)
    }

    /// Pass idle CPU ticks that a leading RSP has already clocked, inside an
    /// already-admitted idle window, up to `limit`.
    fn pass_rsp_lead_idle(&mut self, limit: u64, elapsed: u64, idle: IdleLoop) -> u64 {
        let now = self.cpu.time;
        let passed = (self.rsp_lead.through() - now.ticks()).min(limit);
        idle.advance(self, elapsed, passed);
        passed
    }

    /// Commit a local RSP prefix inside an already-admitted idle window.
    /// The caller bounded the window before every device, timer and request
    /// deadline; until the first external RSP operation, nobody can observe
    /// the individual idle CPU retirements.
    fn project_idle_rsp_clocks(
        &mut self,
        limit: u64,
        elapsed: u64,
        idle: IdleLoop,
    ) -> (u64, Option<ExecutionExit>) {
        // A lead that started inside this window already clocked its ticks.
        if self.rsp_lead.ahead_of(self.cpu.time) {
            return (0, None);
        }
        let Some(rsp) = self.rsp.as_mut().filter(|rsp| rsp.local_clock_ready()) else {
            return (0, None);
        };
        let now = self.cpu.time;
        let (projected, exit) = rsp.run_local_clocks(now, limit, &mut self.rsp_blocks);
        if projected != 0 {
            // Pending draws can enter this window straight
            // after a COP1 producer, without retiring an idle hint first.
            if let Some(stall) = self.cpu_stall.as_mut() {
                stall.cop1_result = None;
            }
            idle.advance(self, elapsed, projected);
        }
        (projected, exit)
    }

    /// Resolve a cached address in kernel mode without guest side effects.
    /// Supports cached KSEG0 and, with 32-bit addressing and ERL clear,
    /// valid cached mappings in KUSEG, KSSEG and KSEG3. The caller checks
    /// alignment and access conditions other than translation.
    fn cached_kernel_physical(
        cop0: &Cop0,
        address: VirtualAddress,
        access: Access,
    ) -> Option<PhysicalAddress> {
        // `access_address` translates compatibility KSEG0 and KSEG1 first.
        if address.is_kseg0() {
            return cop0
                .cached_kseg0()
                .then(|| address.direct_physical(true))
                .flatten();
        }
        if address.kseg1_physical().is_some()
            || cop0.address_mode().1
            || cop0.error_level()
            || !address.is_sign_extended_32()
        {
            return None;
        }
        match cop0.tlb.translate(address, access) {
            Translation::Mapped(TranslatedAddress {
                physical,
                cached: true,
            }) => Some(physical),
            _ => None,
        }
    }

    /// Any CPU access that can reprogram DP, SI, AI, VI or PI calls this, so
    /// the next tick recomputes the device deadline.
    fn reschedule_devices(&mut self) {
        self.device_deadlines = Default::default();
        self.scheduled_device_interrupts = None;
    }

    /// Debug check of the device deadline: whether any skipped advance is due.
    fn any_device_due(&mut self, time: crate::GuestTime) -> bool {
        self.dp
            .as_ref()
            .and_then(crate::dp::Dpc::next_due)
            .is_some_and(|due| due <= time.ticks())
            || self.cartridge_si.as_ref().is_some_and(|si| si.due(time))
            || self
                .cartridge_ai
                .as_mut()
                .is_some_and(|ai| ai.due(time.ticks()))
            || self
                .vi
                .as_ref()
                .is_some_and(|vi| vi.next_service_tick() <= time.ticks())
            || self
                .pi
                .as_ref()
                .is_some_and(|pi| pi.due(time, self.cartridge_save.as_ref()))
            || self
                .disk_drive
                .as_ref()
                .and_then(crate::disk_drive::DiskDrive::next_due)
                .is_some_and(|due| due <= time.ticks())
    }

    /// Mirror the 64DD's interrupt line in Cause bit 11 (libultra's `CAUSE_IP4`).
    fn sync_cartridge_interrupt(&mut self) {
        if let (Some(drive), Some(cop0)) = (&self.disk_drive, self.cop0.as_mut()) {
            cop0.set_cartridge_interrupt(drive.interrupt());
        }
    }

    // MIPS IV Instruction Set, rev. 3.2, Appendix A. Evaluate any fallible
    // operand checks and memory access before writing the destination.
    #[inline(always)]
    fn execute(&mut self, instruction: u32) -> Result<InstructionFlow, ExecutionExit> {
        if register_alu(&mut self.cpu.gpr, instruction, self.cop0.is_some()) {
            Ok(InstructionFlow::Sequential)
        } else {
            self.execute_remaining(instruction)
        }
    }

    // Called only after register_alu declines the word without effects.
    fn execute_remaining(&mut self, instruction: u32) -> Result<InstructionFlow, ExecutionExit> {
        let opcode = instruction >> 26;
        let rs = ((instruction >> 21) & 31) as usize;
        let rt = ((instruction >> 16) & 31) as usize;
        let immediate = instruction as u16;
        let signed = i64::from(immediate as i16);
        let base = self.cpu.gpr[rs];
        let target = self.cpu.gpr[rt];
        let address = VirtualAddress(base.wrapping_add_signed(signed));
        let unsupported = ExecutionExit::UnsupportedInstruction { word: instruction };

        if let Some(cop0) = &self.cop0 {
            if matches!(opcode, 0x10 | 0x2f) && !cop0.cop0_usable() {
                return Ok(InstructionFlow::GeneralException {
                    code: 11,
                    coprocessor_error: 0,
                    exit: ExecutionExit::Cop0UnusableDelivered,
                });
            }
            if matches!(
                opcode,
                0x18..=0x1b | 0x27 | 0x2c | 0x2d | 0x34 | 0x37 | 0x3c | 0x3f
            ) && cop0.restrict_doubleword_operations()
            {
                return Ok(Self::reserved_instruction(instruction));
            }
        }

        let value = match opcode {
            0 => {
                return self.special(instruction, rs, base, target);
            }
            0x01 if matches!(rt, 8..=12 | 14) && self.cop0.is_some() => {
                return Ok(Self::conditional_trap(rt & 7, base, signed as u64));
            }
            0x01 => {
                let taken = match rt {
                    0x00 | 0x02 | 0x10 | 0x12 => (base as i64) < 0, // BLTZ family
                    0x01 | 0x03 | 0x11 | 0x13 => (base as i64) >= 0, // BGEZ family
                    4..=7 | 13 | 15 | 20..=31 if self.cop0.is_some() => {
                        return Ok(Self::reserved_instruction(instruction));
                    }
                    _ => return Err(unsupported),
                };
                let link = rt & 0x10 != 0;
                // Pinned VR4300 BGEZAL samples its input before linking, even with RA as rs.
                if link && rs == 31 && (rt != 0x11 || self.cop0.is_none()) {
                    return Err(unsupported);
                }
                return self.conditional_branch_with_link(
                    taken,
                    rt & 2 != 0,
                    signed,
                    link,
                    unsupported,
                );
            }
            0x02 | 0x03 => {
                let target = direct_jump_target(self.cpu.pc, instruction & 0x03ff_ffff);
                return self.jump(target, (opcode == 0x03).then_some(31), true, unsupported);
            }
            0x04 => return self.conditional_branch(base == target, false, signed, unsupported),
            0x05 => return self.conditional_branch(base != target, false, signed, unsupported),
            0x06 if rt == 0 || self.cop0.is_some() => {
                return self.conditional_branch(base as i64 <= 0, false, signed, unsupported);
            }
            0x07 if rt == 0 || self.cop0.is_some() => {
                return self.conditional_branch(base as i64 > 0, false, signed, unsupported);
            }
            0x08 if self.cop0.is_some() => {
                let value = CheckedArithmetic::WordAdd.evaluate(base, signed as u64);
                return Ok(self.write_arithmetic_result(rt, value));
            }
            0x10 => return self.cop0_instruction(instruction, rt, unsupported),
            0x11 | 0x31 | 0x35 | 0x39 | 0x3d => {
                let cop0 = self.cop0.as_ref().ok_or(unsupported)?;
                if !cop0.cop1_usable() {
                    return Ok(InstructionFlow::GeneralException {
                        code: 11,
                        coprocessor_error: 1,
                        exit: ExecutionExit::Cop1UnusableDelivered,
                    });
                }
                if opcode == 0x11 {
                    if let Some(transfer) = Cop1Transfer::decode(instruction) {
                        return Ok(self.execute_cop1_transfer(instruction, transfer));
                    }
                    return self.cop1_instruction(
                        instruction,
                        rt,
                        cop0.full_fpr_width(),
                        unsupported,
                    );
                }
                let operation =
                    Cop1MemoryOp::decode(opcode).expect("decoded COP1 memory operation");
                return self.execute_cop1_memory(operation, rt, address);
            }
            0x12 | 0x32 | 0x36 | 0x3a | 0x3e => {
                return self.cop2_instruction(instruction, rt, unsupported);
            }
            0x14 => return self.conditional_branch(base == target, true, signed, unsupported),
            0x15 => return self.conditional_branch(base != target, true, signed, unsupported),
            0x16 if rt == 0 || self.cop0.is_some() => {
                return self.conditional_branch(base as i64 <= 0, true, signed, unsupported);
            }
            0x17 if rt == 0 || self.cop0.is_some() => {
                return self.conditional_branch(base as i64 > 0, true, signed, unsupported);
            }
            0x18 if self.cop0.is_some() => {
                let value = CheckedArithmetic::DoublewordAdd.evaluate(base, signed as u64);
                return Ok(self.write_arithmetic_result(rt, value));
            }
            0x19 if self.cop0.is_some() => base.wrapping_add_signed(signed),
            0x1a | 0x1b | 0x22 | 0x26 | 0x2a | 0x2c..=0x2e if self.cop0.is_some() => {
                let transfer = MergeTransfer::decode(opcode).expect("decoded merge instruction");
                return self.execute_merge(address, rt, transfer);
            }
            0x20 | 0x24 => {
                return self.execute_integer_load(address, DataWidth::Byte, opcode == 0x24, rt);
            }
            0x21 | 0x25 => {
                return self.execute_integer_load(address, DataWidth::Halfword, opcode == 0x25, rt);
            }
            0x23 | 0x27 => {
                return self.execute_integer_load(address, DataWidth::Word, opcode == 0x27, rt);
            }
            0x37 => return self.execute_integer_load(address, DataWidth::Doubleword, false, rt),
            0x28 | 0x29 | 0x2b | 0x3f => {
                let width = DataWidth::store(opcode).expect("decoded store");
                self.store_integer_value(address, width, target)?;
                return Ok(InstructionFlow::Sequential);
            }
            0x2f if self.cop0.is_some() && supported_cache_op(rt) => {
                return self.execute_cache(address, rt, unsupported);
            }
            0x30 | 0x34 | 0x38 | 0x3c if self.cop0.is_some() => {
                let transfer = LinkedTransfer::decode(opcode).expect("decoded linked instruction");
                return self.execute_linked_transfer(address, rt, transfer);
            }
            0x13 | 0x1c..=0x1f | 0x33 | 0x3b if self.cop0.is_some() => {
                return Ok(Self::reserved_instruction(instruction));
            }
            _ => return Err(unsupported),
        };
        self.write_register(rt, value);
        Ok(InstructionFlow::Sequential)
    }

    fn immediate_mi_interrupt_sources(&self) -> u8 {
        let mut sources = 0;
        if self
            .rsp
            .as_ref()
            .is_some_and(crate::rsp::Rsp::interrupt_pending)
        {
            sources |= MipsInterface::SP_INTERRUPT;
        }
        if self
            .dp
            .as_ref()
            .is_some_and(crate::dp::Dpc::interrupt_pending)
        {
            sources |= MipsInterface::DP_INTERRUPT;
        }
        sources
    }

    fn scheduled_mi_interrupt_sources(&self) -> u8 {
        let mut sources = 0;
        if self
            .pi
            .as_ref()
            .is_some_and(crate::pi::Pi::interrupt_pending)
        {
            sources |= MipsInterface::PI_INTERRUPT;
        }
        if self
            .cartridge_si
            .as_ref()
            .is_some_and(Si::interrupt_pending)
        {
            sources |= MipsInterface::SI_INTERRUPT;
        }
        if self
            .cartridge_ai
            .as_ref()
            .is_some_and(Ai::interrupt_pending)
        {
            sources |= MipsInterface::AI_INTERRUPT;
        }
        if self
            .vi
            .as_ref()
            .is_some_and(crate::vi::Vi::interrupt_pending)
        {
            sources |= MipsInterface::VI_INTERRUPT;
        }
        sources
    }

    fn mi_interrupt_sources(&self) -> u8 {
        self.immediate_mi_interrupt_sources() | self.scheduled_mi_interrupt_sources()
    }

    pub(crate) fn rcp_interrupt_requested(&self) -> bool {
        self.mi
            .as_ref()
            .is_some_and(|mi| mi.interrupt_requested(self.mi_interrupt_sources()))
    }

    fn cached_rcp_interrupt_requested(&mut self) -> bool {
        let Some(mi) = self.mi.as_ref() else {
            return false;
        };
        let scheduled = match self.scheduled_device_interrupts {
            Some(sources) => sources,
            None => {
                let sources = self.scheduled_mi_interrupt_sources();
                self.scheduled_device_interrupts = Some(sources);
                sources
            }
        };
        debug_assert_eq!(scheduled, self.scheduled_mi_interrupt_sources());
        mi.interrupt_requested(scheduled | self.immediate_mi_interrupt_sources())
    }

    fn mi_repeat_active(&self) -> bool {
        self.mi.as_ref().is_some_and(MipsInterface::repeating)
    }

    /// The fast engine's coherent memory takes cached accesses as uncached
    /// ones. They keep bypassing the MI Upper and Repeat modes.
    fn fast_cached(&self, address: VirtualAddress) -> bool {
        self.fast.is_some()
            && self.cop0.as_ref().is_some_and(|cop0| {
                if address.is_kseg0() {
                    cop0.cached_kseg0()
                } else {
                    address.kseg1_physical().is_none()
                        && matches!(
                            cop0.tlb.translate(address, Access::Load),
                            Translation::Mapped(TranslatedAddress { cached: true, .. })
                        )
                }
            })
    }

    fn mi_upper_active(&self) -> bool {
        self.mi.as_ref().is_some_and(MipsInterface::upper)
    }

    /// The instruction after a delay slot is at the branch's resume PC.
    fn successor_pc(&self) -> VirtualAddress {
        self.cpu.delay_slot.map_or_else(
            || VirtualAddress(self.cpu.pc.0.wrapping_add(4)),
            |slot| slot.resume_pc,
        )
    }

    fn interlocked_consumer(&self, source: cpu_stall::GprRead, gpr: usize) -> Option<u32> {
        if self.cpu_stall.is_none() || gpr == 0 {
            return None;
        }
        self.cached_kernel_instruction(self.successor_pc())
            .filter(|&word| source.interlocks(word, gpr))
    }

    /// Look through a resident instruction without a data access, exception
    /// delivery or TLB side effects.
    fn cached_transfer_target(&self, word: u32) -> Option<(VirtualAddress, PhysicalAddress)> {
        let opcode = word >> 26;
        let (access, alignment) = cpu_stall::data_transfer(opcode)?;
        let cop0 = self.cop0.as_ref()?;
        if (Cop1MemoryOp::decode(opcode).is_some() && !cop0.cop1_usable())
            || (matches!(opcode, 0x38 | 0x3c) && !cop0.ll_bit)
        {
            return None;
        }
        let rs = (word as usize >> 21) & 31;
        let mut base = self.cpu.gpr[rs];
        // SW still consumes the issue sample. The next data access
        // follows its retirement, including any pending Count update.
        if self
            .cpu_stall
            .is_some_and(|stall| stall.count_writeback == Some(rs as u8))
        {
            base = next_count_sample(base);
        }
        let address = VirtualAddress(base.wrapping_add_signed(i64::from(word as i16)));
        if !address.0.is_multiple_of(alignment) {
            return None;
        }
        let physical = Self::cached_kernel_physical(cop0, address, access)?;
        (!cop0.watch_matches(physical, access)).then_some((address, physical))
    }

    fn store_interlock(&self, pc: VirtualAddress) -> u32 {
        if self
            .cached_kernel_instruction(pc)
            .and_then(|word| self.cached_transfer_target(word))
            .is_some()
        {
            cpu_stall::DATA_CACHE_BUSY
        } else {
            0
        }
    }

    /// The Accu64 IRB1 spill is an independent SW to another resident
    /// line. A line at the same index would be gone after this fill.
    fn refill_before_store(&self, demand: VirtualAddress) -> bool {
        let Some(store) = self.cached_kernel_instruction(self.successor_pc()) else {
            return false;
        };
        if store >> 26 != 0x2b {
            return false;
        }
        let Some(load) = self.cached_kernel_instruction(self.cpu.pc) else {
            return false;
        };
        let rt = (load as usize >> 16) & 31;
        if load >> 26 != 0x23 || cpu_stall::GprRead::Load.interlocks(store, rt) {
            return false;
        }
        self.resident_store_address(store)
            .is_some_and(|address| !dcache::DataCache::same_index(demand, address))
    }

    fn resident_store_address(&self, store: u32) -> Option<VirtualAddress> {
        let (address, physical) = self.cached_transfer_target(store)?;
        if ri::in_register_aperture(physical) {
            return None;
        }
        self.dcache.as_ref()?.hit(address, physical)?;
        Some(address)
    }

    fn charge_store_interlock(&mut self) {
        if self.cpu_stall.is_some() {
            self.stall_accrued += self.store_interlock(self.successor_pc());
        }
    }

    fn charge_load_interlock(&mut self, gpr: usize) {
        if self
            .interlocked_consumer(cpu_stall::GprRead::Load, gpr)
            .is_some()
        {
            self.charge_stall(cpu_stall::READ_INTERLOCK);
        }
    }

    /// Copy resident instructions without fetching or changing cache state.
    /// A failed read leaves any earlier lines in the destination unused.
    fn cached_kernel_words(
        &self,
        mut address: VirtualAddress,
        mut remaining: &mut [u32],
    ) -> Option<()> {
        let cop0 = self.cop0.as_ref()?;
        if cop0.address_mode().0 != OperatingMode::Kernel || !address.0.is_multiple_of(4) {
            return None;
        }
        let cache = self.icache.as_ref()?;
        // A 32-byte I-cache line cannot cross a translation boundary.
        // Recheck each live virtual index and physical tag on every entry.
        while !remaining.is_empty() {
            let physical = Self::cached_kernel_physical(cop0, address, Access::Fetch)?;
            let line = cache.line_bytes(address, physical)?;
            let offset = address.0 as usize % crate::icache::LINE_BYTES;
            let (instructions, _) = line[offset..].as_chunks::<4>();
            let (part, rest) = remaining.split_at_mut(remaining.len().min(instructions.len()));
            for (word, bytes) in part.iter_mut().zip(instructions) {
                *word = u32::from_be_bytes(*bytes);
            }
            address.0 = address.0.checked_add(part.len() as u64 * 4)?;
            remaining = rest;
        }
        Some(())
    }

    /// Never fetch, fill a line or touch the bus during timing inspection.
    fn cached_kernel_instruction(&self, pc: VirtualAddress) -> Option<u32> {
        let cop0 = self.cop0.as_ref()?;
        if cop0.address_mode().0 != OperatingMode::Kernel || !pc.0.is_multiple_of(4) {
            return None;
        }
        let physical = Self::cached_kernel_physical(cop0, pc, Access::Fetch)?;
        self.icache.as_ref()?.read(pc, physical)
    }

    /// UCP1 and CTR1 put a cold successor's service in the Count value
    /// itself. Restrict lookahead to an aligned, direct, cached RAM fetch
    /// that can leave the current instruction resident for a retry.
    fn count_refill_target(&self) -> Option<VirtualAddress> {
        let next = self.successor_pc();
        if !self.cpu.pc.is_kseg0()
            || InstructionCache::same_index(self.cpu.pc, next)
            || !next.0.is_multiple_of(4)
            || !next.is_kseg0()
            || self.cached_kernel_instruction(next).is_some()
        {
            return None;
        }
        let physical = next.direct_physical(true)?;
        self.instruction_line_range(next, physical, Access::Fetch)
            .ok()?;
        Some(next)
    }

    /// Service the read's own miss first (NEC §§4.6.3 and 4.6.9).
    /// A successor miss uses the same publication barrier and fill. In
    /// either case keep PC, slot, Random and destination unchanged. The
    /// live lines and remaining wait suffice to resume in any engine.
    fn wait_for_count_refill(&mut self, missed: bool) -> Result<bool, ExecutionExit> {
        if !missed {
            let Some(target) = self.count_refill_target() else {
                return Ok(false);
            };
            self.fetch_instruction(target)?;
        }
        debug_assert!(cpu_stall::instruction_fill(self.stall_accrued));
        self.cpu_stall.as_mut().expect("timed Count").pending = self.stall_accrued;
        Ok(true)
    }

    fn execute_cop0_move(
        &mut self,
        instruction: u32,
        gpr: usize,
        transfer: Cop0Move,
    ) -> Result<InstructionFlow, ExecutionExit> {
        let unsupported = ExecutionExit::UnsupportedInstruction { word: instruction };
        if transfer.write && transfer.register == 10 {
            self.fast_mapping_changed();
        }
        let affects_interrupts =
            transfer.write && matches!(transfer.register, 12 | 13) && self.cpu_stall.is_some();
        let rcp_interrupt =
            (!transfer.write || affects_interrupts) && self.rcp_interrupt_requested();
        let cop0 = self.cop0.as_mut().ok_or(unsupported)?;
        let time = self.cpu.time;
        if transfer.doubleword && cop0.restrict_doubleword_operations() {
            return Ok(Self::reserved_instruction(instruction));
        }
        if transfer.write {
            let source = self.cpu.gpr[gpr];
            let can_unmask = affects_interrupts && !cop0.interrupt_ready(rcp_interrupt);
            let cartridge_count = transfer.register == 9 && self.cpu_stall.is_some();
            let accepted = if cartridge_count {
                cop0.write_cartridge_count(source as u32, time);
                true
            } else if transfer.doubleword {
                cop0.write_doubleword(transfer.register, source, time)
            } else {
                cop0.write_word(transfer.register, source, time)
            };
            if !accepted {
                return Err(unsupported);
            }
            cop0.write_latch = source;
            // SYE1 (pending MI.SP) and nemu64-test's software interrupt
            // hazards. A second write that leaves the same request enabled
            // must not grant another instruction.
            let defer = can_unmask && cop0.interrupt_ready(rcp_interrupt);
            if !cartridge_count {
                self.charge_stall(cpu_stall::COP0_WRITE);
            }
            if defer {
                return Ok(InstructionFlow::DeferInterrupt);
            }
        } else {
            let value = if transfer.doubleword {
                cop0.read_doubleword(transfer.register, time, rcp_interrupt)
            } else {
                cop0.read_word(transfer.register, time, rcp_interrupt)
                    .map(sign_extend_word)
            }
            .ok_or(unsupported)?;
            let count = !transfer.doubleword && transfer.register == 9;
            let count_advances = count && cop0.ticks_until_count(time, 1) == 1;
            let source = if count {
                cpu_stall::GprRead::Count
            } else {
                cpu_stall::GprRead::Cop0
            };
            self.write_register(gpr, value);
            if let Some(word) = self.interlocked_consumer(source, gpr)
                && (word >> 26 != 0x2b || self.resident_store_address(word).is_some())
            {
                self.charge_stall(cpu_stall::READ_INTERLOCK);
                // Accu64 #1361 and CTR1. The immediate consumer sees the
                // issue sample. A surviving Count reflects the next tick.
                let output = match word >> 26 {
                    0 => word >> 11, // rd
                    0x2b => 0,       // SW reads rt without replacing it
                    _ => word >> 16, // rt
                } & 31;
                if count_advances && output != gpr as u32 {
                    self.cpu_stall.as_mut().expect("timed read").count_writeback = Some(gpr as u8);
                }
            }
        }
        Ok(InstructionFlow::Sequential)
    }

    fn cop0_instruction(
        &mut self,
        instruction: u32,
        rt: usize,
        unsupported: ExecutionExit,
    ) -> Result<InstructionFlow, ExecutionExit> {
        if let Some(transfer) = Cop0Move::decode(instruction) {
            return self.execute_cop0_move(instruction, rt, transfer);
        }
        self.cop0.as_ref().ok_or(unsupported)?;
        if instruction & 0x0200_0000 != 0 {
            let operation = instruction & Cop0::CO_FUNCTION_MASK;
            if let Some(operation) = TlbOperation::decode(operation) {
                return self.execute_tlb_operation(operation, unsupported);
            }
            return match operation {
                Cop0::RFE => Ok(Self::reserved_instruction(instruction)),
                Cop0::ERET => self.execute_exception_return(unsupported),
                _ => Ok(InstructionFlow::Sequential),
            };
        }
        if Cop0::control_nop(instruction) {
            return Ok(InstructionFlow::Sequential);
        }
        match (instruction >> 21) & 31 {
            3 | 7 | 9..=15 => return Ok(Self::reserved_instruction(instruction)),
            _ => {}
        }
        Err(unsupported)
    }

    fn execute_tlb_operation(
        &mut self,
        operation: TlbOperation,
        unsupported: ExecutionExit,
    ) -> Result<InstructionFlow, ExecutionExit> {
        self.fast_mapping_changed();
        self.cop0
            .as_mut()
            .expect("TLB instructions require COP0")
            .tlb
            .execute(operation)
            .then_some(InstructionFlow::Sequential)
            .ok_or(unsupported)
    }

    fn execute_exception_return(
        &mut self,
        unsupported: ExecutionExit,
    ) -> Result<InstructionFlow, ExecutionExit> {
        // In the slot of a BEQ, taken or not, or a J, nemu64-test 2084333
        // continues at EPC. Other transfers there are inferred. No evidence
        // covers a displaced slot.
        if self.displaced_slot() {
            return Err(unsupported);
        }
        let cop0 = self.cop0.as_mut().expect("ERET requires COP0");
        Ok(InstructionFlow::Redirect(cop0.exception_return()))
    }

    fn cop2_instruction(
        &mut self,
        instruction: u32,
        rt: usize,
        unsupported: ExecutionExit,
    ) -> Result<InstructionFlow, ExecutionExit> {
        let cop0 = self.cop0.as_ref().ok_or(unsupported)?;
        if !cop0.cop2_usable() {
            return Ok(InstructionFlow::GeneralException {
                code: 11,
                coprocessor_error: 2,
                exit: ExecutionExit::Cop2UnusableDelivered,
            });
        }

        if let Some(transfer) = Cop2Transfer::decode(instruction) {
            return Ok(self.execute_cop2_transfer(instruction, rt, transfer));
        }
        match instruction & Cop2Transfer::FIXED_FIELDS {
            0x4860_0000 | 0x48e0_0000 => Ok(InstructionFlow::GeneralException {
                code: 10,
                coprocessor_error: 2,
                exit: ExecutionExit::ReservedInstructionDelivered { word: instruction },
            }),
            _ => Err(unsupported),
        }
    }

    fn execute_cop2_transfer(
        &mut self,
        instruction: u32,
        register: usize,
        transfer: Cop2Transfer,
    ) -> InstructionFlow {
        let cop0 = self.cop0.as_ref().expect("COP2 transfers require COP0");
        if transfer.doubleword() && cop0.restrict_doubleword_operations() {
            return Self::reserved_instruction(instruction);
        }
        match transfer {
            Cop2Transfer::ReadWord => {
                self.write_register(register, sign_extend_word(self.cop2_latch as u32));
            }
            Cop2Transfer::ReadDoubleword => self.write_register(register, self.cop2_latch),
            Cop2Transfer::WriteWord | Cop2Transfer::WriteDoubleword => {
                self.cop2_latch = self.cpu.gpr[register];
            }
        }
        InstructionFlow::Sequential
    }

    fn execute_cop1_binary(&mut self, operation: Cop1Binary, full: bool) -> InstructionFlow {
        let result = operation.execute(&mut self.cop1, full);
        self.finish_computation(result)
    }

    fn execute_cop1_unary(&mut self, operation: Cop1Unary, full: bool) -> InstructionFlow {
        let result = operation.execute(&mut self.cop1, full);
        self.finish_computation(result)
    }

    fn finish_computation(&mut self, result: Computation) -> InstructionFlow {
        match result {
            Computation::Exception { clocks } => self.computation_exception(clocks),
            Computation::Complete { clocks } => {
                self.charge_stall(clocks - 1);
                InstructionFlow::Sequential
            }
        }
    }

    fn execute_cop1_transfer(
        &mut self,
        instruction: u32,
        transfer: Cop1Transfer,
    ) -> InstructionFlow {
        let cop0 = self.cop0.as_ref().expect("COP1 requires COP0");
        if matches!(
            transfer.kind,
            Cop1TransferKind::ReadDoubleword | Cop1TransferKind::WriteDoubleword
        ) && cop0.restrict_doubleword_operations()
        {
            return Self::reserved_instruction(instruction);
        }
        let full = cop0.full_fpr_width();
        let gpr = transfer.gpr;
        match transfer.execute(&mut self.cop1, full, self.cpu.gpr[gpr]) {
            TransferResult::Read(value) => self.write_register(gpr, value),
            TransferResult::Written => {}
            TransferResult::Exception => {
                // The pinned CTC1 cycle probes observe the following move's
                // coprocessor in Cause.CE. Inspect only a resident word,
                // without issuing the move or triggering a second fault.
                let ce = if self.cpu_stall.is_some() && self.cpu.delay_slot.is_none() {
                    match self
                        .cached_kernel_instruction(self.successor_pc())
                        .map(|word| word & 0xffe0_07ff)
                    {
                        Some(0x4400_0000) => 1,                       // MFC1
                        Some(0x4800_0000) if cop0.cop2_usable() => 2, // MFC2
                        _ => 0,
                    }
                } else {
                    0
                };
                return Self::floating_point_exception(ce);
            }
        }
        InstructionFlow::Sequential
    }

    fn execute_cop1_condition(
        &mut self,
        operation: Cop1Condition,
        unsupported: ExecutionExit,
    ) -> Result<InstructionFlow, ExecutionExit> {
        match operation {
            Cop1Condition::Branch {
                take_when_true,
                likely,
                displacement,
            } => self.conditional_branch(
                self.cop1.condition() == take_when_true,
                likely,
                i64::from(displacement),
                unsupported,
            ),
            Cop1Condition::Compare(op) => {
                let full = self
                    .cop0
                    .as_ref()
                    .expect("COP1 operations require COP0")
                    .full_fpr_width();
                let result = op.execute(&mut self.cop1, full).ok_or(unsupported)?;
                Ok(self.finish_computation(result))
            }
        }
    }

    fn cop1_instruction(
        &mut self,
        instruction: u32,
        rt: usize,
        full: bool,
        unsupported: ExecutionExit,
    ) -> Result<InstructionFlow, ExecutionExit> {
        if let Some(operation) = Cop1Binary::decode(instruction) {
            return Ok(self.execute_cop1_binary(operation, full));
        }
        if let Some(operation) = Cop1Condition::decode(instruction) {
            return self.execute_cop1_condition(operation, unsupported);
        }
        if let Some(operation) = Cop1Unary::decode(instruction) {
            return Ok(self.execute_cop1_unary(operation, full));
        }

        // Preserve fail-atomic stops for unsupported forms of valid operations.
        let function = instruction & 63;
        // Undefined functions trap one clock sooner than recognizable
        // arithmetic and conversions with an invalid integer source format.
        let clocks = match (instruction >> 21) & 31 {
            16 | 17 | 20 | 21 if !matches!(function, 0..=15 | 0x20 | 0x21 | 0x24 | 0x25 | 0x30..=0x3f) => {
                Some(1)
            }
            20 | 21 if matches!(function, 0..=15 | 0x24 | 0x25) => Some(2),
            // No timing evidence here for reserved selectors or W/L comparisons.
            20 | 21 if function >= 0x30 => None,
            3 | 7 | 9..=15 | 18..=19 | 22..=31 => None,
            8 if rt > 3 => None,
            _ => return Err(unsupported),
        };
        self.cop1.signal_unimplemented();
        Ok(match clocks {
            Some(clocks) => self.computation_exception(clocks),
            None => Self::floating_point_exception(0),
        })
    }

    fn finish_lwc1(&mut self, ft: usize, full: bool, value: u32, cached: bool) {
        self.cop1.write_word(ft, full, value);
        if cached
            && self.cpu_stall.is_some()
            && self
                .cached_kernel_instruction(self.successor_pc())
                .is_some_and(|word| cpu_stall::lwc1_interlocks(word, ft))
        {
            self.stall_accrued += cpu_stall::READ_INTERLOCK;
        }
    }

    fn execute_cop1_memory(
        &mut self,
        operation: Cop1MemoryOp,
        ft: usize,
        address: VirtualAddress,
    ) -> Result<InstructionFlow, ExecutionExit> {
        let full = self
            .cop0
            .as_ref()
            .expect("COP1 requires COP0")
            .full_fpr_width();
        match operation {
            Cop1MemoryOp::LoadWord => {
                let mapped = self.data_address(address, 4, Access::Load)?;
                if self.wait_for_dmem(&mapped) {
                    return Ok(InstructionFlow::WaitForDmem);
                }
                let cached = mapped.cached;
                let word = self.read_word(address, mapped)?;
                self.finish_lwc1(ft, full, word, cached);
            }
            Cop1MemoryOp::LoadDoubleword => {
                let mapped = self.data_address(address, 8, Access::Load)?;
                let doubleword = u64::from_be_bytes(self.read_data(address, mapped)?);
                self.cop1.write_doubleword(ft, full, doubleword);
            }
            Cop1MemoryOp::StoreWord => self.write_word(address, self.cop1.read_word(ft, full))?,
            Cop1MemoryOp::StoreDoubleword => {
                self.write_doubleword(address, self.cop1.read_doubleword(ft, full))?;
            }
        }
        Ok(InstructionFlow::Sequential)
    }

    fn special(
        &mut self,
        instruction: u32,
        rs: usize,
        left: u64,
        right: u64,
    ) -> Result<InstructionFlow, ExecutionExit> {
        // The word that decodes, without the fields its operation ignores.
        let word = if self.cop0.is_some() {
            crate::integer_ir::plain_special(instruction)
        } else {
            instruction
        };
        if word != instruction && register_alu(&mut self.cpu.gpr, word, true) {
            return Ok(InstructionFlow::Sequential);
        }
        let rd = ((instruction >> 11) & 31) as usize;
        let shift = (word >> 6) & 31;
        let funct = instruction & 63;
        let unsupported = ExecutionExit::UnsupportedInstruction { word: instruction };
        if matches!(
            funct,
            0x14 | 0x16 | 0x17 | 0x1c..=0x1f | 0x2c..=0x2f | 0x38 | 0x3a | 0x3b | 0x3c | 0x3e | 0x3f
        ) && self
            .cop0
            .as_ref()
            .is_some_and(Cop0::restrict_doubleword_operations)
        {
            return Ok(Self::reserved_instruction(instruction));
        }
        let value = match funct {
            0x08 if word & 0x001f_ffc0 == 0 => {
                return self.jump(VirtualAddress(left), None, false, unsupported);
            }
            0x09 if word & 0x001f_07c0 == 0 && (rs != rd || self.cop0.is_some()) => {
                return self.jump(VirtualAddress(left), Some(rd), false, unsupported);
            }
            0x0c if self.cop0.is_some() => {
                return Ok(Self::software_exception(SoftwareException::Syscall));
            }
            0x0d if self.cop0.is_some() => {
                return Ok(Self::software_exception(SoftwareException::Breakpoint));
            }
            0x0f if self.cop0.is_some() && crate::integer_ir::sync_encoding(word) => {
                // NEC SYNC: the VR4300 already orders its CPU accesses.
                return Ok(InstructionFlow::Sequential);
            }
            0x10..=0x13 | 0x18..=0x1f if self.cop0.is_some() => {
                let operation = HiLoOperation::decode(word).ok_or(unsupported)?;
                return self.execute_hi_lo(operation, rd, left, right, unsupported);
            }
            0x20 | 0x22 | 0x2c | 0x2e if shift == 0 && self.cop0.is_some() => {
                let operation =
                    CheckedArithmetic::decode_special(funct).expect("decoded checked arithmetic");
                return Ok(self.write_arithmetic_result(rd, operation.evaluate(left, right)));
            }
            0x2d if shift == 0 && self.cop0.is_some() => left.wrapping_add(right),
            0x2f if shift == 0 && self.cop0.is_some() => left.wrapping_sub(right),
            0x30..=0x34 | 0x36 if self.cop0.is_some() => {
                return Ok(Self::conditional_trap((funct & 7) as usize, left, right));
            }
            0x14 | 0x16 | 0x17 | 0x38 | 0x3a | 0x3b | 0x3c | 0x3e | 0x3f => {
                DoublewordShift::decode(word, self.cop0.is_some())
                    .ok_or(unsupported)?
                    .evaluate(right, &self.cpu.gpr)
            }
            1 | 5 | 0x0a | 0x0b | 0x0e | 0x15 | 0x28 | 0x29 | 0x35 | 0x37 | 0x39 | 0x3d
                if self.cop0.is_some() =>
            {
                return Ok(Self::reserved_instruction(instruction));
            }
            _ => return Err(unsupported),
        };
        self.write_register(rd, value);
        Ok(InstructionFlow::Sequential)
    }

    fn execute_hi_lo(
        &mut self,
        operation: HiLoOperation,
        rd: usize,
        left: u64,
        right: u64,
        unsupported: ExecutionExit,
    ) -> Result<InstructionFlow, ExecutionExit> {
        match operation {
            HiLoOperation::ReadHi => self.write_register(rd, self.hi_lo.hi),
            HiLoOperation::ReadLo => self.write_register(rd, self.hi_lo.lo),
            HiLoOperation::WriteHi => self.hi_lo.hi = left,
            HiLoOperation::WriteLo => self.hi_lo.lo = left,
            HiLoOperation::MultiplyWord { signed } => {
                [self.hi_lo.hi, self.hi_lo.lo] = word_product(left, right, signed);
                self.charge_stall(cpu_stall::MULTIPLY_WORD);
            }
            HiLoOperation::MultiplyDoubleword { signed } => {
                let product = if signed {
                    (i128::from(left as i64) * i128::from(right as i64)) as u128
                } else {
                    u128::from(left) * u128::from(right)
                };
                self.hi_lo.hi = (product >> 64) as u64;
                self.hi_lo.lo = product as u64;
                self.charge_stall(cpu_stall::MULTIPLY_DOUBLEWORD);
            }
            HiLoOperation::Divide { word, signed } => {
                let (quotient, remainder) = match (word, signed) {
                    (true, true) => divide_signed_word(left as i32, right).ok_or(unsupported)?,
                    (true, false) => divide(u64::from(left as u32), u64::from(right as u32), false),
                    (false, _) => divide(left, right, signed),
                };
                if word {
                    self.hi_lo.lo = sign_extend_word(quotient as u32);
                    self.hi_lo.hi = sign_extend_word(remainder as u32);
                    self.charge_stall(cpu_stall::DIVIDE_WORD);
                } else {
                    self.hi_lo.lo = quotient;
                    self.hi_lo.hi = remainder;
                    self.charge_stall(cpu_stall::DIVIDE_DOUBLEWORD);
                }
            }
        }
        Ok(InstructionFlow::Sequential)
    }

    fn completed_slot_hint(&mut self, slot: DelaySlot, instruction: u32) {
        // Probe self-branches, status and Count waits, short
        // callers and padded loops. The slot is only a hint.
        self.idle_hint = match slot.branch_pc.0.wrapping_sub(slot.resume_pc.0) {
            // A two-word JAL and slot return to this branch.
            // Avoid probing ordinary load/update/store loops.
            8 if instruction >> 26 == 0x2b => {
                self.cpu.gpr[31] == slot.branch_pc.0
                    && self
                        .cached_kernel_instruction(slot.resume_pc)
                        .is_some_and(|word| word >> 26 == 0x03)
            }
            8 => instruction == 0 || instruction >> 26 == 0x37,
            4 => {
                instruction == 0
                    && self
                        .cached_kernel_instruction(slot.resume_pc)
                        .is_some_and(|word| word >> 26 == 0x23)
            }
            // NOP, an interlocked LW, or a register counting itself.
            0 => {
                instruction == 0
                    || instruction >> 26 == 0x23
                    || idle::counts_itself(instruction)
                        // A conditional countdown loop is not idle.
                        && self
                            .cached_kernel_instruction(slot.branch_pc)
                            .is_some_and(|word| {
                                word == IDLE_BRANCH || idle::is_self_jump(word, slot.branch_pc)
                            })
            }
            12 => instruction == 0,
            // A short caller usually returns straight to its branch.
            // During a local RSP lead also try callers that test the
            // returned status before branching. The link is only a hint.
            16..=88 => {
                let link = self.cpu.gpr[31];
                instruction >> 26 == 0
                    && (link == slot.branch_pc.0
                        || (slot.resume_pc.0..slot.branch_pc.0).contains(&link)
                            && self.rsp_lead.ahead_of(self.cpu.time))
            }
            // A long poll can end with a register move as well
            // as a NOP. SPECIAL leaves no Count or FPR forwarding.
            92..=504 => instruction >> 26 == 0,
            _ => false,
        };
    }

    fn conditional_branch_with_link(
        &mut self,
        taken: bool,
        likely: bool,
        offset: i64,
        link: bool,
        unsupported: ExecutionExit,
    ) -> Result<InstructionFlow, ExecutionExit> {
        let link_address = self.slot_address().wrapping_add(4);
        let flow = self.conditional_branch(taken, likely, offset, unsupported)?;
        if link {
            self.write_register(31, link_address);
        }
        Ok(flow)
    }

    fn conditional_branch(
        &mut self,
        taken: bool,
        likely: bool,
        offset: i64,
        unsupported: ExecutionExit,
    ) -> Result<InstructionFlow, ExecutionExit> {
        let slot_address = self.slot_address();
        let fall_through = slot_address.wrapping_add(4);
        let resume_pc = if taken {
            slot_address.wrapping_add_signed(offset * 4)
        } else {
            fall_through
        };
        let slot = self.delay_slot(resume_pc, unsupported)?;
        if likely && !taken {
            Ok(InstructionFlow::Redirect(VirtualAddress(fall_through)))
        } else {
            Ok(InstructionFlow::Delayed(slot))
        }
    }

    fn jump(
        &mut self,
        target: VirtualAddress,
        link: Option<usize>,
        direct: bool,
        unsupported: ExecutionExit,
    ) -> Result<InstructionFlow, ExecutionExit> {
        let slot_address = self.slot_address();
        // Which address supplies a nested J or JAL's region bits is
        // unmeasured. Stop when the outer target and the next PC differ.
        if direct && (slot_address ^ self.cpu.pc.0.wrapping_add(4)) >> 28 != 0 {
            return Err(unsupported);
        }
        let slot = self.delay_slot(target.0, unsupported)?;
        if let Some(register) = link {
            self.write_register(register, slot_address.wrapping_add(4));
        }
        Ok(InstructionFlow::Delayed(slot))
    }

    /// The address of the delay slot a transfer at PC would own. In a
    /// taken transfer's slot it is that transfer's target: Accu64 165a09e
    /// row 2320 (docs/qualification/nemu-completion.md, silicon controls)
    /// shows a taken inner jump or branch executing the first
    /// outer-target instruction before redirecting, a relative inner
    /// branch taking the outer target as its PC base and an inner link
    /// naming the outer target plus four. In nemu64-test 2084333 an
    /// untaken likely inner branch annuls that instruction instead.
    fn slot_address(&self) -> u64 {
        self.cpu
            .delay_slot
            .map_or(self.cpu.pc.0.wrapping_add(4), |slot| slot.resume_pc.0)
    }

    /// Whether the instruction at PC runs as a nested transfer's delay
    /// slot away from that transfer. A synchronous exception there
    /// sets BD and saves the nested transfer's PC in EPC (nemu64-test
    /// 2084333, SYSCALL and BREAK). An interrupt is unmeasured, so it waits
    /// for the next PC.
    pub(crate) fn displaced_slot(&self) -> bool {
        self.cpu
            .delay_slot
            .is_some_and(|slot| slot.branch_pc.0.wrapping_add(4) != self.cpu.pc.0)
    }

    fn delay_slot(
        &self,
        resume_pc: u64,
        unsupported: ExecutionExit,
    ) -> Result<DelaySlot, ExecutionExit> {
        // A third transfer in a displaced slot stays unsupported: no
        // evidence covers it.
        if self.cpu.delay_slot.is_some() && (self.cop0.is_none() || self.displaced_slot()) {
            return Err(unsupported);
        }
        Ok(DelaySlot {
            branch_pc: self.cpu.pc,
            resume_pc: VirtualAddress(resume_pc),
        })
    }

    fn wait_for_dmem(&self, mapped: &TranslatedAddress) -> bool {
        !mapped.cached
            && SpLocalMemory::in_cpu_aperture(mapped.physical)
            && mapped.physical.0 & 0x1000 == 0
            && self.cpu_stall.is_some()
            && self
                .rsp
                .as_ref()
                .is_some_and(crate::rsp::Rsp::dma_holds_dmem)
    }

    fn execute_integer_load(
        &mut self,
        address: VirtualAddress,
        width: DataWidth,
        unsigned: bool,
        output: usize,
    ) -> Result<InstructionFlow, ExecutionExit> {
        let bytes = match width {
            DataWidth::Byte => 1,
            DataWidth::Halfword => 2,
            DataWidth::Word => 4,
            DataWidth::Doubleword => 8,
        };
        let mapped = self.data_address(address, bytes, Access::Load)?;
        if bytes <= 4
            && self.wait_for_dmem(&mapped)
            && (bytes == 4 || self.uses_rcp_word_lanes(mapped.physical))
        {
            return Ok(InstructionFlow::WaitForDmem);
        }
        let cached = mapped.cached;
        let physical = mapped.physical;
        let value = match width {
            DataWidth::Byte => {
                let [byte] = self.read_data(address, mapped)?;
                if unsigned {
                    u64::from(byte)
                } else {
                    byte as i8 as i64 as u64
                }
            }
            DataWidth::Halfword => {
                let halfword = u16::from_be_bytes(self.read_data(address, mapped)?);
                if unsigned {
                    u64::from(halfword)
                } else {
                    halfword as i16 as i64 as u64
                }
            }
            DataWidth::Word => {
                let word = self.read_word(address, mapped)?;
                if unsigned {
                    u64::from(word)
                } else {
                    sign_extend_word(word)
                }
            }
            DataWidth::Doubleword => u64::from_be_bytes(self.read_data(address, mapped)?),
        };
        if cached
            || self.idle_rdram_word(physical, bytes)
            || self.rcp_register_word(physical, bytes).is_some()
            || SpLocalMemory::in_cpu_aperture(physical)
        {
            self.charge_load_interlock(output);
        }
        self.write_register(output, value);
        Ok(InstructionFlow::Sequential)
    }

    fn store_integer_value(
        &mut self,
        address: VirtualAddress,
        width: DataWidth,
        value: u64,
    ) -> Result<(), ExecutionExit> {
        match width {
            DataWidth::Byte => self.write_data::<1>(address, value),
            DataWidth::Halfword => self.write_data::<2>(address, value),
            DataWidth::Word => self.write_word(address, value as u32),
            DataWidth::Doubleword => self.write_doubleword(address, value),
        }
    }

    fn write_register(&mut self, index: usize, value: u64) {
        write_gpr(&mut self.cpu.gpr, index, value);
    }

    fn computation_exception(&mut self, clocks: u32) -> InstructionFlow {
        if let Some(stall) = self.cpu_stall.as_mut() {
            // The fault does not retire. The first handler instruction
            // waits for execution and the remaining exception entry clocks.
            stall.pending = clocks + 4;
        }
        Self::floating_point_exception(0)
    }

    fn floating_point_exception(coprocessor_error: u32) -> InstructionFlow {
        InstructionFlow::GeneralException {
            code: 15,
            coprocessor_error,
            exit: ExecutionExit::FloatingPointExceptionDelivered,
        }
    }

    fn write_arithmetic_result(&mut self, index: usize, value: Option<u64>) -> InstructionFlow {
        if let Some(value) = value {
            self.write_register(index, value);
            InstructionFlow::Sequential
        } else {
            InstructionFlow::GeneralException {
                code: 12,
                coprocessor_error: 0,
                exit: ExecutionExit::ArithmeticOverflowDelivered,
            }
        }
    }

    fn conditional_trap(condition: usize, left: u64, right: u64) -> InstructionFlow {
        let take = match condition {
            0 => (left as i64) >= (right as i64),
            1 => left >= right,
            2 => (left as i64) < (right as i64),
            3 => left < right,
            4 => left == right,
            6 => left != right,
            _ => unreachable!("decoded trap condition"),
        };
        if take {
            Self::software_exception(SoftwareException::Trap)
        } else {
            InstructionFlow::Sequential
        }
    }

    fn software_exception(exception: SoftwareException) -> InstructionFlow {
        let code = match exception {
            SoftwareException::Syscall => 8,
            SoftwareException::Breakpoint => 9,
            SoftwareException::Trap => 13,
        };
        InstructionFlow::GeneralException {
            code,
            coprocessor_error: 0,
            exit: ExecutionExit::SoftwareExceptionDelivered { exception },
        }
    }

    fn reserved_instruction(word: u32) -> InstructionFlow {
        InstructionFlow::GeneralException {
            code: 10,
            coprocessor_error: 0,
            exit: ExecutionExit::ReservedInstructionDelivered { word },
        }
    }

    /// Wait for earlier explicit writebacks and add this answered one.
    fn post_writeback(&mut self, layout: crate::ri::RdramMap) {
        if self.cpu_stall.is_some() && layout.is_identity(self.ram.len()) {
            self.stall_accrued += self.index_writeback.post(self.cpu.time.ticks());
            self.contend_rdp(crate::dp::contention::WRITE_BACK);
        }
    }

    fn execute_cache(
        &mut self,
        address: VirtualAddress,
        operation: usize,
        unsupported: ExecutionExit,
    ) -> Result<InstructionFlow, ExecutionExit> {
        if self.fast.is_some() {
            // Address errors and TLB misses still apply. The only lines are
            // the records of this engine.
            let physical = self.access_address(address, 4, Access::Load)?.physical;
            if let Some(fast) = &mut self.fast {
                fast.cache_step(address.0, physical.0, operation);
                if matches!(operation, 4 | 5) {
                    let cop0 = self.cop0.as_mut();
                    cop0.expect("cache operation requires COP0").tag_lo =
                        fast.index_tag(address.0, operation);
                    self.charge_stall(cpu_stall::index_tag(operation));
                }
            }
            return Ok(InstructionFlow::Sequential);
        }
        let TranslatedAddress { physical, cached } =
            self.access_address(address, 4, Access::Load)?;
        let repeating = self.mi_repeat_active();
        // Nothing settles instruction-cache transfers during Repeat.
        if repeating && matches!(operation, 0x14 | 0x18) {
            return Err(unsupported);
        }
        let layout = self.rdram_map();
        if !cached {
            // With 32-bit addressing the TLB maps an address in XKPHYS.
            let xkphys = address.0 >> 62 == 2
                && self.cop0.as_ref().is_some_and(|cop0| cop0.address_mode().1);
            let direct_data_index =
                operation == 1 && (address.direct_physical(true).is_some() || xkphys);
            let kseg1_instruction_cache =
                matches!(operation, 0 | 4 | 8 | 0x10 | 0x14) && address.kseg1_physical().is_some();
            // Match the physical tag through the direct uncached alias.
            // Keep other D-cache hits and non-RDRAM targets out of scope.
            let kseg1_data_writeback = operation == 0x19
                && address.kseg1_physical().is_some()
                && layout.range(physical, 4).is_some();
            // The split-page guest uses both index invalidations through
            // uncached RDRAM mappings. The operand still selects a virtual index.
            let supported = direct_data_index
                || kseg1_data_writeback
                || kseg1_instruction_cache
                || (matches!(operation, 0 | 1) && layout.range(physical, 4).is_some());
            if !supported {
                return Err(unsupported);
            }
        }
        let transfer = self.cache_operation_access(address, physical, operation);
        if self.rdp_output_deferred()
            && let Some((range, access)) = &transfer
        {
            if repeating {
                self.publish_before_any()?;
            } else {
                self.publish_before_access(range, *access)?;
            }
        }
        if operation == 0x19
            && address.is_kseg0()
            && let Some((range, Access::Store)) = &transfer
        {
            self.overlap_instruction_fill(PhysicalAddress(range.start as u32), false)?;
        }
        match operation {
            0 => {
                let pc = self.cpu.pc;
                if self.cpu.delay_slot.is_none()
                    && self.cached_kseg0(pc)
                    && InstructionCache::same_index(pc, address)
                    && !(pc.0 + 4).is_multiple_of(LINE_BYTES as u64)
                    && let Some(stall) = &mut self.cpu_stall
                {
                    stall.invalidated_fetch = true;
                }
                self.icache
                    .get_or_insert_with(Box::default)
                    .write_indexed_tag(address, physical.0 >> 12, false);
                self.charge_stall(cpu_stall::INSTRUCTION_INDEX_INVALIDATE);
            }
            0x10 => {
                let held = (self.icache.as_mut())
                    .is_some_and(|cache| cache.hit_invalidate(address, physical));
                self.charge_stall(if held {
                    cpu_stall::INSTRUCTION_LINE_INVALIDATE
                } else {
                    cpu_stall::INSTRUCTION_HIT_OPERATION
                });
            }
            1 => {
                let mut stall = cpu_stall::DATA_LINE_ABSENT;
                if let Some(cache) = &mut self.dcache {
                    let dirty = cache.dirty_at_index(address).is_some();
                    let unanswered;
                    (stall, unanswered) = cache
                        .index_write_back_invalidate(
                            address,
                            physical,
                            &mut Rdram {
                                data: &mut self.ram,
                                hidden: self.hidden_rdram.as_mut(),
                                repeat: self.mi.as_mut(),
                            },
                            layout,
                        )
                        .ok_or(unsupported)?;
                    if unanswered {
                        self.record_unacknowledged();
                    } else if dirty {
                        self.post_writeback(layout);
                    }
                }
                self.charge_stall(stall);
            }
            4 | 5 => {
                let tag_lo = if operation == 4 {
                    self.icache
                        .as_ref()
                        .map_or(0, |cache| cache.read_indexed_tag(address))
                } else {
                    self.dcache
                        .as_ref()
                        .map_or(0, |cache| cache.read_indexed_tag(address))
                };
                self.cop0
                    .as_mut()
                    .expect("cache operation requires COP0")
                    .tag_lo = tag_lo;
                self.charge_stall(cpu_stall::index_tag(operation));
            }
            8 | 9 => {
                let tag_lo = self
                    .cop0
                    .as_ref()
                    .expect("cache operation requires COP0")
                    .tag_lo;
                // Index Store Tag uses PState bit 1 as validity on both caches.
                let valid = tag_lo & 0x80 != 0;
                let tag = (tag_lo >> 8) & 0x000f_ffff;
                if operation == 8 {
                    self.icache
                        .get_or_insert_with(Box::default)
                        .write_indexed_tag(address, tag, valid);
                } else {
                    self.dcache
                        .get_or_insert_with(dcache::DataCache::allocate)
                        .write_indexed_tag(address, tag, valid);
                }
                self.charge_stall(cpu_stall::index_tag(operation));
            }
            0x0d => {
                self.data_line_range(address, physical, Access::Store)?;
                let (stall, unanswered) = self
                    .dcache
                    .get_or_insert_with(dcache::DataCache::allocate)
                    .create_dirty_exclusive(
                        address,
                        physical,
                        &mut Rdram {
                            data: &mut self.ram,
                            hidden: self.hidden_rdram.as_mut(),
                            repeat: self.mi.as_mut(),
                        },
                        layout,
                    )
                    .ok_or(unsupported)?;
                self.charge_stall(stall);
                if unanswered {
                    self.record_unacknowledged();
                }
            }
            0x14 => {
                let range = self.instruction_line_range(address, physical, Access::Load)?;
                let mut data = [0; LINE_BYTES];
                layout.copy_read(&self.ram, range.clone(), &mut data);
                if let Some(observer) = self.code_observer.as_mut() {
                    let source = self.cartridge.as_deref().map(|image| (range, image));
                    observer.filled(self.cpu.time, physical, data, source);
                }
                self.icache
                    .get_or_insert_with(Box::default)
                    .fill(address, physical, data);
                self.charge_stall(cpu_stall::EXPLICIT_INSTRUCTION_FILL);
            }
            0x18 => {
                if let Some(data) = self
                    .icache
                    .as_ref()
                    .and_then(|cache| cache.line_bytes(address, physical))
                {
                    let range = self.instruction_line_range(address, physical, Access::Store)?;
                    self.ram[range.clone()].copy_from_slice(data);
                    crate::hidden_rdram::transfer(self.hidden_rdram.as_mut(), &self.ram, range);
                }
                self.charge_stall(cpu_stall::INSTRUCTION_HIT_OPERATION);
            }
            _ => {
                let mut stall = cpu_stall::DATA_LINE_ABSENT;
                if let Some(cache) = &mut self.dcache {
                    let dirty = operation != 0x11 && cache.dirty_hit(address, physical).is_some();
                    let unanswered;
                    (stall, unanswered) = cache
                        .hit_operation(
                            address,
                            physical,
                            operation != 0x11,
                            operation != 0x19,
                            &mut Rdram {
                                data: &mut self.ram,
                                hidden: self.hidden_rdram.as_mut(),
                                repeat: self.mi.as_mut(),
                            },
                            layout,
                        )
                        .ok_or(unsupported)?;
                    if unanswered {
                        self.record_unacknowledged();
                    } else if dirty {
                        self.post_writeback(layout);
                    }
                }
                self.charge_stall(stall);
            }
        }
        if let Some((range, _)) = transfer
            && let Some(ri) = &mut self.ri
        {
            if repeating {
                ri.forget_read_rows();
            } else {
                ri.forget_read_row(range.start);
            }
        }
        Ok(InstructionFlow::Sequential)
    }

    /// The backing transfer, if any, for both deferred RDP publication
    /// before a CACHE instruction and row history on success.
    fn cache_operation_access(
        &self,
        address: VirtualAddress,
        physical: PhysicalAddress,
        operation: usize,
    ) -> Option<(Range<usize>, Access)> {
        let layout = self.rdram_map();
        let data_line =
            |at: PhysicalAddress| layout.range(PhysicalAddress(at.0 & !15), dcache::LINE_BYTES);
        let dcache = self.dcache.as_deref();
        match operation {
            1 => dcache
                .and_then(|cache| cache.dirty_at_index(address))
                .and_then(data_line)
                .map(|range| (range, Access::Store)),
            0x0d => dcache
                .and_then(|cache| cache.victim(address, physical))
                .and_then(data_line)
                .map(|range| (range, Access::Store)),
            0x14 => self
                .instruction_line_range(address, physical, Access::Load)
                .ok()
                .map(|range| (range, Access::Load)),
            0x18 => self
                .icache
                .as_ref()
                .and_then(|cache| cache.line_bytes(address, physical))
                .and_then(|_| {
                    self.instruction_line_range(address, physical, Access::Store)
                        .ok()
                })
                .map(|range| (range, Access::Store)),
            0 | 4 | 5 | 8 | 9 | 0x10 | 0x11 => None,
            _ => dcache
                .and_then(|cache| cache.dirty_hit(address, physical))
                .and_then(data_line)
                .map(|range| (range, Access::Store)),
        }
    }

    /// Stop before a register write starts device DMA over RDRAM that
    /// deferred RDP output touches, or changes how RDRAM is decoded.
    #[cold]
    fn publish_before_register_write(
        &mut self,
        physical: PhysicalAddress,
        value: u32,
    ) -> Result<(), ExecutionExit> {
        // RI registers, and RDRAM chip registers through the RI.
        if (0x03f0_0000..0x0400_0000).contains(&physical.0)
            || (0x0470_0000..0x0480_0000).contains(&physical.0)
        {
            return self.publish_before_any();
        }
        let span = self
            .rsp
            .as_ref()
            .and_then(|rsp| rsp.requested_dma_span(physical, value))
            .or_else(|| {
                self.pi
                    .as_ref()
                    .and_then(|pi| pi.requested_span(physical, value))
            })
            .or_else(|| {
                let register = Si::register(physical)?;
                self.cartridge_si.as_ref()?.requested_span(
                    register,
                    value,
                    self.cpu_stall.is_some(),
                )
            })
            .or_else(|| {
                let register = Ai::register(physical)?;
                self.cartridge_ai.as_ref()?.requested_span(register, value)
            });
        if let Some(span) = span
            && self.dp.as_mut().is_some_and(|dp| dp.refuse_dma(span))
        {
            self.dp.as_mut().expect("refused").take_publish_request();
            return Err(ExecutionExit::RdpOutputPending);
        }
        Ok(())
    }

    /// [`Machine::publish_before`] for a CPU load, fetch or store.
    #[inline]
    fn publish_before_access(
        &mut self,
        range: &Range<usize>,
        access: Access,
    ) -> Result<(), ExecutionExit> {
        let access = if access == Access::Store {
            crate::rdp_footprint::Access::Write
        } else {
            crate::rdp_footprint::Access::Read
        };
        self.publish_before(range, access)
    }

    fn cached_kseg0(&self, address: VirtualAddress) -> bool {
        if self.fast.is_some() {
            return false;
        }
        address.is_kseg0() && self.cop0.as_ref().is_some_and(Cop0::cached_kseg0)
    }

    #[inline(always)]
    fn fetch_instruction(&mut self, address: VirtualAddress) -> Result<Fetch, ExecutionExit> {
        // Aligned kernel KSEG0 bypasses the TLB and never reverses
        // byte lanes. A resident line needs no bus access or stall.
        if address.0.is_multiple_of(4)
            && self.cached_kseg0(address)
            && self
                .cop0
                .as_ref()
                .is_some_and(|cp0| cp0.operating_mode() == OperatingMode::Kernel)
            && let Some(physical) = address.direct_physical(true)
            && let Some(word) = self
                .icache
                .as_ref()
                .and_then(|cache| cache.read(address, physical))
        {
            return Ok(Fetch {
                word,
                ..Fetch::default()
            });
        }
        self.fetch_translated_instruction(address)
    }

    fn fetch_translated_instruction(
        &mut self,
        address: VirtualAddress,
    ) -> Result<Fetch, ExecutionExit> {
        let access = Access::Fetch;
        let mapped = self.access_address(address, 4, access)?;
        let TranslatedAddress { physical, cached } =
            self.memory_lane(address, mapped, 4, access)?;
        if !cached {
            let coherent = self.fast.is_some() && self.rdram_range(physical, 4).is_some();
            if !coherent {
                self.charge_base_read(physical);
            }
            let word = self.read_uncached_word(address, physical, access)?;
            let displaced_row = self
                .rdram_range(physical, 4)
                .and_then(|range| self.ri.as_mut()?.forget_read_row(range.start));
            return Ok(Fetch {
                word,
                displaced_row,
                ..Fetch::default()
            });
        }
        if let Some(word) = self
            .icache
            .as_ref()
            .and_then(|cache| cache.read(address, physical))
        {
            return Ok(Fetch {
                word,
                ..Fetch::default()
            });
        }
        let range = self.instruction_line_range(address, physical, access)?;
        self.publish_before_access(&range, Access::Load)?;
        self.charge_stall(cpu_stall::INSTRUCTION_LINE_FILL + self.fill_wait());
        let displaced_row = self
            .ri
            .as_mut()
            .and_then(|ri| ri.forget_read_row(range.start));
        let mut data = [0; LINE_BYTES];
        self.rdram_map()
            .copy_read(&self.ram, range.clone(), &mut data);
        let word = InstructionCache::instruction(&data, physical);
        if let Some(observer) = self.code_observer.as_mut() {
            let source = self
                .cartridge
                .as_deref()
                .map(|image| (range.clone(), image));
            observer.filled(self.cpu.time, physical, data, source);
        }
        let previous = self
            .icache
            .get_or_insert_with(Box::default)
            .fill(address, physical, data);
        Ok(Fetch {
            word,
            replaced_line: Some(previous),
            displaced_row,
            contended: self.contend_rdp(crate::dp::contention::INSTRUCTION_FILL),
        })
    }

    /// A cache transfer at the current time takes `ticks` from the RDP's
    /// work, if any is in progress. Returns what it took.
    #[inline]
    fn contend_rdp(&mut self, ticks: u32) -> u32 {
        let now = self.cpu.time.ticks();
        self.dp.as_mut().map_or(0, |dp| dp.contend(now, ticks))
    }

    /// What a cache line fill at the current time waits for the RDP.
    #[inline]
    fn fill_wait(&self) -> u32 {
        let now = self.cpu.time.ticks();
        self.dp.as_ref().map_or(0, |dp| dp.fill_wait(now))
    }

    fn refund_rdp(&mut self, ticks: u32) {
        if let Some(dp) = self.dp.as_mut() {
            dp.refund(ticks);
        }
    }

    fn instruction_line_range(
        &self,
        address: VirtualAddress,
        physical: PhysicalAddress,
        access: Access,
    ) -> Result<Range<usize>, ExecutionExit> {
        if self.mi_repeat_active() {
            return Err(ExecutionExit::UnsupportedAddress { address, access });
        }
        let start = PhysicalAddress(physical.0 & !(LINE_BYTES as u32 - 1));
        self.rdram_range(start, LINE_BYTES)
            .ok_or(ExecutionExit::UnsupportedAddress { address, access })
    }

    fn read_word(
        &mut self,
        address: VirtualAddress,
        mapped: TranslatedAddress,
    ) -> Result<u32, ExecutionExit> {
        let access = Access::Load;
        let TranslatedAddress { physical, cached } = mapped;
        if cached {
            let line = self.cached_data_line(address, physical, access)?;
            let bytes = line.read(physical);
            self.observe_load(physical, &bytes);
            return Ok(u32::from_be_bytes(bytes));
        }
        self.read_uncached_word(address, physical, access)
    }

    fn record_unacknowledged(&mut self) {
        self.ri
            .as_mut()
            .expect("only the RI chip map leaves an access unanswered")
            .record_unacknowledged();
    }

    fn read_uncached_word(
        &mut self,
        address: VirtualAddress,
        physical: PhysicalAddress,
        access: Access,
    ) -> Result<u32, ExecutionExit> {
        self.catch_up_rsp_lead_before(physical, false);
        let layout = self.rdram_map();
        if let Some(range) = layout.range(physical, 4) {
            // Loads leave Repeat armed. Nothing settles a fetch.
            if (self.mi_upper_active() || access == Access::Fetch && self.mi_repeat_active())
                && !self.fast_cached(address)
            {
                return Err(ExecutionExit::UnsupportedAddress { address, access });
            }
            self.publish_before_access(&range, Access::Load)?;
            if access == Access::Load && self.cpu_stall.is_some() {
                let now = self.cpu.time.ticks();
                if self.store_buffer.idle(now) {
                    let row = self
                        .ri
                        .as_mut()
                        .and_then(|ri| ri.read_fill(physical, range.start));
                    self.stall_accrued += cpu_stall::rdram_word_read(row);
                } else {
                    self.stall_accrued +=
                        cpu_stall::UNCACHED_ACCESS + self.store_buffer.read_wait(now);
                    if let Some(ri) = &mut self.ri {
                        ri.forget_read_row(range.start);
                    }
                }
            }
            let mut bytes = [0; 4];
            layout.copy_read(&self.ram, range, &mut bytes);
            if access == Access::Load {
                self.observe_load(physical, &bytes);
            }
            return Ok(u32::from_be_bytes(bytes));
        }
        // Register reads borrow SI, AI, VI and PI immutably, so they cannot
        // move the device deadline. The RI and RSP changes on these paths do
        // not feed `next_device_deadlines`.
        if access == Access::Load
            && layout.unanswered(physical, 4)
            && !self.mi_repeat_active()
            && !self.mi_upper_active()
        {
            self.record_unacknowledged();
            return Ok(0);
        }
        let cartridge_word = if access == Access::Fetch {
            if self
                .pi
                .as_ref()
                .is_some_and(|pi| pi.rom_fetch_blocked(physical))
            {
                return Err(ExecutionExit::UnsupportedAddress { address, access });
            }
            self.cartridge
                .as_ref()
                .and_then(|rom| rom.read_word(physical))
        } else {
            self.read_cartridge_data_word(physical)
        };
        if let Some(word) = cartridge_word {
            return Ok(word);
        }
        if access == Access::Load
            && let Some(word) = self.read_pi_open_bus(physical)
        {
            return Ok(word);
        }
        if let Some(rom) = &self.pif_rom
            && let Some(offset) = physical.0.checked_sub(0x1fc0_0000)
            && let Some(word) = rom.get(offset as usize..offset as usize + 4)
        {
            return Ok(u32::from_be_bytes(
                word.try_into().expect("checked PIF ROM word"),
            ));
        }
        if access == Access::Load
            && let Some(value) = self
                .mi
                .as_ref()
                .and_then(|mi| mi.read_word(physical, self.mi_interrupt_sources()))
        {
            return Ok(value);
        }
        if let Some(value) = self
            .rsp
            .as_ref()
            .and_then(|rsp| rsp.read_local_word(physical))
        {
            if access == Access::Load {
                self.observe_sp_load(physical, value);
            } else {
                self.observe_sp_device_access();
            }
            // Charge the base read only once the port grants the load.
            // Fetches have no measured data-port hold.
            self.charge_stall(if access == Access::Load {
                let now = self.cpu.time.ticks();
                let turnaround = match &self.rsp {
                    Some(rsp) if physical.0 & 0x1000 == 0 => rsp.dmem_turnaround(now),
                    _ => 0,
                };
                // Only the RCP phase prices the read; avoid now + turnaround.
                let start = now % 3 + u64::from(turnaround);
                turnaround + cpu_stall::RcpReadPort::SpLocal.word_read(start)
            } else if self.rsp_or_dma_active() {
                cpu_stall::UNCACHED_ACCESS
            } else {
                cpu_stall::SP_LOCAL_FETCH
            });
            return Ok(value);
        }
        if access == Access::Load
            && let Some(value) = self.rsp.as_mut().and_then(|rsp| rsp.read_reg(physical))
        {
            self.observe_sp_device_access();
            return Ok(value);
        }
        if access == Access::Load
            && let Some(value) = self.pi.as_ref().and_then(|pi| pi.read_word(physical))
        {
            return Ok(value);
        }
        if access == Access::Load
            && let Some(dp) = &self.dp
            && let Some(register) = crate::dp::Dpc::register(physical.0)
            && let Some(value) = dp.read(register, self.cpu.time)
        {
            return Ok(value);
        }
        if access == Access::Load
            && let Some(ri) = &self.ri
            && let Some(value) = ri.read_word(physical).or_else(|| {
                if self.mi_repeat_active() {
                    return None;
                }
                ri.read_chip_word(physical, self.mi_upper_active())
            })
        {
            return Ok(value);
        }
        if access == Access::Load
            && let Some(ai) = self.cartridge_ai.as_ref()
            && let Some(value) = Ai::register(physical).and_then(|register| ai.read(register))
        {
            return Ok(value);
        }
        if access == Access::Load
            && let Some(vi) = self.vi.as_ref()
            && let Some(register) = crate::vi::Vi::register(physical)
        {
            return Ok(vi.read(register));
        }
        if access == Access::Load
            && let Some(si) = self.cartridge_si.as_ref()
        {
            if let Some(value) = Si::register(physical).and_then(|register| si.read(register)) {
                return Ok(value);
            }
            if let Some((value, wait)) =
                si.read_pif_word(physical, self.cpu.time, self.cpu_stall.is_some())
            {
                // The mapped load already paid the uncached interlock.
                // Bus ownership delays service independently.
                self.charge_stall(wait + (cpu_stall::PIF_RAM_LOAD - cpu_stall::UNCACHED_ACCESS));
                return Ok(value);
            }
        }
        if access == Access::Load
            && let Some(value) = self
                .devices
                .as_ref()
                .and_then(|d| d.read(physical.0, self.cpu.time))
        {
            return Ok(value);
        }
        Err(ExecutionExit::UnsupportedAddress { address, access })
    }

    /// SP addresses answer in word lanes wherever an RSP exists, as on a
    /// machine without a cartridge such as the code replay machine. Other
    /// on-chip registers need the cartridge machine's devices.
    fn uses_rcp_word_lanes(&self, physical: PhysicalAddress) -> bool {
        let sp = SpLocalMemory::in_cpu_aperture(physical)
            || crate::rsp::Rsp::register_address(physical).is_some();
        if sp {
            self.rsp.is_some()
        } else {
            self.pi.is_some() && matches!(physical.0 >> 20, 0x43 | 0x45..=0x48)
        }
    }

    fn write_word(&mut self, address: VirtualAddress, value: u32) -> Result<(), ExecutionExit> {
        let access = Access::Store;
        let mapped = self.data_address(address, 4, access)?;
        let TranslatedAddress { physical, cached } = mapped;
        let layout = self.rdram_map();
        if cached || layout.range(physical, 4).is_some() || layout.unanswered(physical, 4) {
            return self.write_scalar_ram::<4>(address, mapped, u64::from(value));
        }
        self.write_uncached_word(address, physical, value)
    }

    fn write_uncached_word(
        &mut self,
        address: VirtualAddress,
        physical: PhysicalAddress,
        value: u32,
    ) -> Result<(), ExecutionExit> {
        self.write_uncached_lanes(address, physical, value, 4)
    }

    fn write_uncached_lanes(
        &mut self,
        address: VirtualAddress,
        physical: PhysicalAddress,
        value: u32,
        width: usize,
    ) -> Result<(), ExecutionExit> {
        use crate::rsp::Rsp;
        self.catch_up_rsp_lead_before(physical, true);
        let access = Access::Store;
        // Narrow and doubleword stores also drive a word on SysAD.
        // The measured short command is a CPU word store only. A complete
        // SWL or SWR is taken to be the same command.
        let posted = width == 4
            && self.cpu_stall.is_some()
            && self.rsp.is_some()
            && Rsp::register_address(physical) == Some(Rsp::SP_STATUS);
        if !posted {
            self.charge_stall(cpu_stall::UNCACHED_ACCESS);
        }
        if self.rdp_output_deferred() {
            self.publish_before_register_write(physical, value)?;
        }
        self.reschedule_devices();
        let rsp_dma = self
            .rsp
            .as_ref()
            .is_some_and(|rsp| rsp.requested_dma_span(physical, value).is_some());
        if let (Some(mi), Some(ri)) = (self.mi.as_mut(), self.ri.as_mut()) {
            if ri.write_broadcast_delay(physical, value, mi.repeat_length()) {
                mi.consume_repeat();
                return Ok(());
            }
            if let Some(length) = mi.repeat_length() {
                if ri.repeat_changes_nothing(physical, length) {
                    mi.consume_repeat();
                    return Ok(());
                }
            } else if ri.write_chip_word(physical, value) {
                return Ok(());
            }
        }
        #[cfg(feature = "graphics-tasks")]
        let halted = self.rsp.as_ref().is_some_and(Rsp::halted);
        if let Some(rsp) = self.rsp.as_mut()
            && (rsp.write_local_word(physical, value) || rsp.write_reg(physical, value))
        {
            #[cfg(feature = "graphics-tasks")]
            if halted && !rsp.halted() {
                self.graphics_task_started();
            }
            self.observe_sp_device_access();
            if rsp_dma {
                let now = self.cpu.time.ticks();
                if let Some(dp) = self.dp.as_mut() {
                    dp.contend_dma(now, value);
                }
            }
            if posted {
                self.sp_status_write.post(self.cpu.time.ticks());
            }
            return Ok(());
        }
        let layout = self.rdram_map();
        let load = if self.code_observer.is_some() {
            self.pi
                .as_ref()
                .and_then(|pi| pi.requested_cartridge_load(physical, value, self.cpu.time))
        } else {
            None
        };
        if let Some(pi) = self.pi.as_mut()
            && pi.write_word(
                physical,
                value,
                self.cpu.time,
                layout,
                crate::pi::CartridgeBus {
                    rom: self.cartridge.as_deref(),
                    save: self.cartridge_save.as_ref(),
                    has_is_viewer: self.is_viewer.is_some(),
                    sc64: self.sc64.as_ref(),
                    disk_drive: self.disk_drive.as_ref(),
                },
            )
        {
            // Only a write that started a transfer leaves the PI busy.
            if let Some(load) = load.filter(|_| self.pi.as_ref().is_some_and(|pi| !pi.dma_idle()))
                && let Some(observer) = self.code_observer.as_mut()
            {
                observer.loaded(load);
            }
            return Ok(());
        }
        if let Some(pi) = self.pi.as_mut().filter(|pi| pi.dma_idle())
            && let Some(ParallelSave::Flash(flash)) = self.cartridge_save.as_mut()
            && flash.write_word(physical, value, self.cpu.time)
        {
            pi.latch_pio(physical, value);
            return Ok(());
        }
        if let Some(mi) = self.mi.as_mut()
            && mi.write_word(physical, value)
        {
            // MI_MODE ClearDP (N64brew MIPS Interface rev. 5753, bit 11).
            if physical.0 & 0xfff0_000f == 0x0430_0000
                && value & 0x800 != 0
                && let Some(dp) = self.dp.as_mut()
            {
                dp.clear_interrupt();
            }
            return Ok(());
        }
        if let Some(register) = crate::dp::Dpc::register(physical.0)
            && self.dp.is_some()
        {
            let layout = self.rdram_map();
            let deferral = self.rdp_deferral_context(
                self.rsp
                    .as_ref()
                    .map_or([None; 2], crate::rsp::Rsp::dma_spans),
            );
            let (ram, rsp) = (&self.ram, self.rsp.as_ref());
            let dmem = rsp.map(crate::rsp::Rsp::local_memory);
            let fetch = |address: u32, xbus: bool| {
                crate::dp::fetch_doubleword(address, xbus, dmem, ram, layout)
            };
            let dp = self.dp.as_mut().expect("checked");
            if dp.write_with_window(
                register,
                value,
                self.cpu.time,
                fetch,
                (
                    crate::dp::Source {
                        submitter: crate::dp::Submitter::Cpu,
                        vi: self.vi.as_ref(),
                    },
                    dmem.and_then(|m| m.camera.as_deref()),
                ),
                crate::dp::Completion::Store(deferral.as_ref()),
            ) {
                return Ok(());
            }
            if dp.take_publish_request() {
                return Err(ExecutionExit::RdpOutputPending);
            }
        }
        if let Some(ri) = self.ri.as_mut()
            && ri.write_word(physical, value)
        {
            return Ok(());
        }
        if let Some(ai) = self.cartridge_ai.as_mut()
            && let Some(register) = Ai::register(physical)
        {
            let observe = register == 4 && self.ai_observer.is_some() && !ai.full();
            if ai.write(register, value, self.cpu.time.ticks(), layout) {
                if observe && let Some(observer) = self.ai_observer.as_mut() {
                    observer.submitted(ai, layout, &self.ram);
                }
                return Ok(());
            }
        }
        if let Some(vi) = self.vi.as_mut()
            && let Some(register) = crate::vi::Vi::register(physical)
        {
            vi.write_at(register, value, self.cpu.time.ticks());
            return Ok(());
        }
        if let Some(si) = self.cartridge_si.as_mut() {
            let written = if let Some(register) = Si::register(physical) {
                let timed = self.cpu_stall.is_some();
                let upload =
                    register == 0x10 && si.requested_span(register, value, timed).is_some();
                let written = si.write_observed(
                    (register, value),
                    self.cpu.time,
                    &self.ram,
                    layout,
                    timed,
                    &mut self.eeprom_activity,
                );
                // SI samples a successful upload on this store.
                if written
                    && upload
                    && let Some(ri) = &mut self.ri
                {
                    ri.forget_read_rows();
                }
                written
            } else {
                si.write_pif_word(physical, value, self.cpu.time, self.cpu_stall.is_some())
            };
            if written {
                return Ok(());
            }
        }
        if let Some(devices) = self.devices.as_mut()
            && devices.write(physical.0, value, self.cpu.time, &self.ram)
        {
            return Ok(());
        }
        Err(ExecutionExit::UnsupportedAddress { address, access })
    }

    fn execute_merge(
        &mut self,
        address: VirtualAddress,
        register: usize,
        transfer: MergeTransfer,
    ) -> Result<InstructionFlow, ExecutionExit> {
        // Translate the original byte address before choosing its aligned
        // memory lanes. COP0 needs that address if translation faults.
        let TranslatedAddress { physical, cached } =
            self.data_address(address, 1, transfer.access)?;
        if transfer.access == Access::Store && !cached && self.mi_repeat_active() {
            if self.mi_upper_active() {
                return Err(ExecutionExit::UnsupportedAddress {
                    address,
                    access: transfer.access,
                });
            }
            self.store_repeat_merge(address, physical, self.cpu.gpr[register], transfer)?;
            return Ok(InstructionFlow::Sequential);
        }
        let sysad = Self::merge_sysad(physical, self.cpu.gpr[register], &transfer);
        let (physical, lanes) = Self::merge_lanes(physical, transfer.width, transfer.left);
        let mapped = TranslatedAddress { physical, cached };
        // LWL, LWR, SWL and SWR are one command for part of an aligned word.
        let one_word = transfer.width == 4;
        let mut bytes = self.cpu.gpr[register].to_be_bytes();
        if transfer.access == Access::Load {
            if one_word && self.wait_for_dmem(&mapped) {
                return Ok(InstructionFlow::WaitForDmem);
            }
            let loads_word_sign = transfer.width == 4 && lanes.start == 4;
            let cached = mapped.cached;
            if one_word {
                self.read_part(address, mapped, &mut bytes[lanes])?;
            } else {
                self.read_ram_bytes(address, mapped, &mut bytes[lanes])?;
            }
            if cached || SpLocalMemory::in_cpu_aperture(physical) {
                self.charge_load_interlock(register);
            }
            let value = u64::from_be_bytes(bytes);
            self.write_register(
                register,
                if loads_word_sign {
                    sign_extend_word(value as u32)
                } else {
                    value
                },
            );
        } else if !one_word
            && !cached
            && self.rsp.is_some()
            && SpLocalMemory::in_cpu_aperture(physical)
            && !self.mi_upper_active()
        {
            // Accu64 SLL1: a full SDL/SDR behaves like SD (high word
            // only). Otherwise SP takes each selected SysAD word whole.
            // Both words of an aligned pair are always in the same bank.
            let first = PhysicalAddress(physical.0 & !3);
            if first.0 & 4 != 0 {
                self.write_uncached_word(address, first, sysad as u32)?;
            } else {
                self.write_uncached_word(address, first, (sysad >> 32) as u32)?;
                if (5..8).contains(&lanes.len()) {
                    self.write_uncached_word(address, PhysicalAddress(first.0 + 4), sysad as u32)?;
                }
            }
        } else if one_word
            && !cached
            && let Some(start) = self.store_bus_word(physical)
        {
            self.write_uncached_lanes(address, start, sysad as u32, lanes.len())?;
        } else {
            self.store_unconditional(address, mapped, &bytes[lanes])?;
        }
        Ok(InstructionFlow::Sequential)
    }

    /// Translation and watches use the original byte address. Every selected
    /// byte is in its aligned word and therefore in the same guarded line.
    #[inline]
    fn cached_merge_word(
        line: &DataLine,
        physical: PhysicalAddress,
        left: bool,
        prior: u64,
    ) -> u64 {
        let (start, lanes) = Self::merge_lanes(physical, 4, left);
        let mut bytes = prior.to_be_bytes();
        let loads_sign = lanes.start == 4;
        bytes[lanes.clone()].copy_from_slice(line.read_bytes(start, lanes.len()));
        let merged = u64::from_be_bytes(bytes);
        if loads_sign {
            sign_extend_word(merged as u32)
        } else {
            merged
        }
    }

    /// The register of a merge store as SysAD carries it, over the aligned
    /// word or doubleword. SWL shifts the whole register, so its upper half
    /// reaches the lanes before the address.
    fn merge_sysad(physical: PhysicalAddress, value: u64, transfer: &MergeTransfer) -> u64 {
        let offset = physical.0 as usize & (transfer.width - 1);
        if transfer.left {
            value >> (8 * offset)
        } else {
            value << (8 * (transfer.width - 1 - offset))
        }
    }

    fn merge_lanes(
        physical: PhysicalAddress,
        width: usize,
        left: bool,
    ) -> (PhysicalAddress, Range<usize>) {
        let offset = physical.0 as usize & (width - 1);
        let (start, length, register_start) = if left {
            (physical, width - offset, 8 - width)
        } else {
            (
                PhysicalAddress(physical.0 - offset as u32),
                offset + 1,
                7 - offset,
            )
        };
        (start, register_start..register_start + length)
    }

    /// PI changes only on a read that this answers. Those changes do not feed
    /// `Pi::next_due` today; rescheduling them is defensive.
    fn read_pi_open_bus(&mut self, physical: PhysicalAddress) -> Option<u32> {
        let word = self.read_pi_open_bus_unscheduled(physical);
        if word.is_some() {
            self.reschedule_devices();
        }
        word
    }

    fn read_pi_open_bus_unscheduled(&mut self, physical: PhysicalAddress) -> Option<u32> {
        // An unlocked SummerCart64 decodes its windows; where the model has no
        // answer the load stops instead of reading the open-bus pattern. Nor
        // does the model serve SDRAM the guest wrote.
        if self.sc64.as_ref().is_some_and(|board| {
            board.decodes_read(physical) || board.reads_written_sdram(physical.0, 4)
        }) {
            return None;
        }
        let pi = self.pi.as_mut().filter(|pi| pi.dma_idle())?;
        let existing_window = Pi::open_bus_window_end(
            physical.0,
            self.cartridge_save.is_some(),
            self.disk_drive.is_some(),
        );
        if existing_window.is_none()
            && !Pi::upper_cartridge_pio_word(physical)
            && !Pi::unpopulated_rom_window_end(
                physical,
                self.cartridge.as_deref(),
                self.is_viewer.is_some(),
            )
            .is_some_and(|end| physical.0 <= end - 4)
        {
            return None;
        }
        Some(pi.read_open_word(physical))
    }

    fn write_doubleword(
        &mut self,
        address: VirtualAddress,
        value: u64,
    ) -> Result<(), ExecutionExit> {
        self.write_data::<8>(address, value)
    }

    /// PI changes only on a read that this answers. Those changes do not feed
    /// `Pi::next_due` today; rescheduling them is defensive.
    fn read_cartridge_data_word(&mut self, address: PhysicalAddress) -> Option<u32> {
        let word = self.read_cartridge_data_word_unscheduled(address);
        if word.is_some() {
            self.reschedule_devices();
        }
        word
    }

    fn read_cartridge_data_word_unscheduled(&mut self, address: PhysicalAddress) -> Option<u32> {
        // A board or an unpopulated address can share the ROM aperture.
        let rom_word = self
            .cartridge
            .as_ref()
            .and_then(|rom| rom.read_word(address));
        if let Some(word) = self.pi.as_mut().and_then(|pi| {
            pi.read_busy_latch(
                address,
                rom_word.is_some(),
                self.cartridge_save.as_mut(),
                crate::pi::DevelopmentBoards {
                    is_viewer: self.is_viewer.as_mut(),
                    sc64: self.sc64.as_mut(),
                    disk_drive: self.disk_drive.as_mut(),
                },
            )
        }) {
            // A completed 64DD store can change its interrupt line. The
            // device tick that follows also syncs it; doing it here keeps
            // Cause right for anything that observes before that tick.
            self.sync_cartridge_interrupt();
            return Some(word);
        }
        let time = self.cpu.time;
        let drive_word = self
            .disk_drive
            .as_mut()
            .and_then(|drive| drive.load_word(address, time));
        if drive_word.is_some() {
            // Reading ASIC_STATUS can lower the BM interrupt.
            self.sync_cartridge_interrupt();
        }
        if let Some(word) = rom_word.or(drive_word) {
            if let Some(pi) = self.pi.as_mut()
                && pi.latch_pio(address, word)
            {
                // Translation already charged the uncached interlock. The
                // idle PI transfer sets a floor on that access alone.
                let ticks = pi.rom_read_ticks(address);
                self.charge_stall(ticks.saturating_sub(cpu_stall::UNCACHED_ACCESS));
            }
            return Some(word);
        }
        let pi = self.pi.as_mut()?;
        if pi.dma_idle()
            && let Some(word) = self
                .is_viewer
                .as_ref()
                .and_then(|viewer| viewer.read_word(address))
        {
            pi.latch_pio(address, word);
            return Some(word);
        }
        if pi.dma_idle()
            && let Some(word) = self
                .sc64
                .as_ref()
                .and_then(|board| board.read_word(address))
        {
            pi.latch_pio(address, word);
            return Some(word);
        }
        match self.cartridge_save.as_mut()? {
            ParallelSave::Sram(sram) => pi.read_sram_word(address, sram),
            ParallelSave::Flash(flash) if pi.dma_idle() => {
                let word = flash.read_word(address)?;
                pi.latch_pio(address, word);
                Some(word)
            }
            ParallelSave::Flash(_) => None,
        }
    }

    /// The word an uncached load within one aligned word puts on SysAD, for a
    /// target that answers whole words. The CPU takes its bytes from the lanes
    /// of the original address. `None` leaves the load to RDRAM.
    fn read_bus_word(
        &mut self,
        address: VirtualAddress,
        physical: PhysicalAddress,
    ) -> Result<Option<[u8; 4]>, ExecutionExit> {
        // PI starts its two halfwords at the halfword-aligned address.
        let halfword = PhysicalAddress(physical.0 & !1);
        if let Some(word) = self
            .read_cartridge_data_word(halfword)
            .or_else(|| self.read_pi_open_bus(halfword))
        {
            return Ok(Some(word.to_be_bytes()));
        }
        // SI and supported on-chip RCP addresses return an aligned word.
        if Si::is_pif_address(physical) || self.uses_rcp_word_lanes(physical) {
            let aligned = PhysicalAddress(physical.0 & !3);
            let word = self.read_uncached_word(address, aligned, Access::Load)?;
            return Ok(Some(word.to_be_bytes()));
        }
        Ok(None)
    }

    /// Load bytes that one command selects within an aligned word.
    #[inline(always)]
    fn read_part(
        &mut self,
        address: VirtualAddress,
        mapped: TranslatedAddress,
        bytes: &mut [u8],
    ) -> Result<(), ExecutionExit> {
        if !mapped.cached
            && let Some(word) = self.read_bus_word(address, mapped.physical)?
        {
            let lane = (mapped.physical.0 & 3) as usize;
            bytes.copy_from_slice(&word[lane..lane + bytes.len()]);
            return Ok(());
        }
        self.read_ram_bytes(address, mapped, bytes)
    }

    /// Whether the PI takes an uncached store of the bus word at `bus_word`.
    fn stores_cartridge_pio(&self, bus_word: PhysicalAddress) -> bool {
        let save = self.cartridge_save.as_ref();
        self.pi.is_some()
            && (Pi::cartridge_pio_word(bus_word)
                || Pi::sram_pio_word(bus_word, save)
                || Pi::ignored_save_pio_word(bus_word, save))
    }

    /// Where an uncached store within one aligned word starts, for a target
    /// that takes the whole SysAD word. The PI bus starts at the addressed
    /// halfword. On-chip word-only registers align down to a full word.
    fn store_bus_word(&self, physical: PhysicalAddress) -> Option<PhysicalAddress> {
        let halfword = PhysicalAddress(physical.0 & !1);
        if self.stores_cartridge_pio(halfword) {
            return Some(halfword);
        }
        ((Si::is_pif_address(physical) && self.cartridge_si.is_some())
            || self.uses_rcp_word_lanes(physical))
        .then_some(PhysicalAddress(physical.0 & !3))
    }

    fn read_data<const WIDTH: usize>(
        &mut self,
        address: VirtualAddress,
        mapped: TranslatedAddress,
    ) -> Result<[u8; WIDTH], ExecutionExit> {
        let mut bytes = [0; WIDTH];
        if matches!(WIDTH, 1 | 2) {
            self.read_part(address, mapped, &mut bytes)?;
        } else {
            self.read_ram_bytes(address, mapped, &mut bytes)?;
        }
        Ok(bytes)
    }

    #[inline(always)]
    fn read_ram_bytes(
        &mut self,
        address: VirtualAddress,
        mapped: TranslatedAddress,
        bytes: &mut [u8],
    ) -> Result<(), ExecutionExit> {
        let access = Access::Load;
        let TranslatedAddress { physical, cached } = mapped;
        if cached {
            let line = self.cached_data_line(address, physical, access)?;
            bytes.copy_from_slice(line.read_bytes(physical, bytes.len()));
            self.observe_load(physical, bytes);
            return Ok(());
        }
        // Loads other than LW with MI Upper stay outside the model, as do
        // register loads with Repeat. RAM loads leave Repeat armed.
        if !self.mi_repeat_active()
            && !self.mi_upper_active()
            && let Some(ri) = &self.ri
            && ri.read_chip_bytes(physical, bytes, false)
        {
            return Ok(());
        }
        if self.mi_upper_active() && !self.fast_cached(address) {
            return Err(ExecutionExit::UnsupportedAddress { address, access });
        }
        let layout = self.rdram_map();
        if let Some(range) = layout.range(physical, bytes.len()) {
            self.publish_before_access(&range, Access::Load)?;
            self.charge_stall(self.store_buffer.read_wait(self.cpu.time.ticks()));
            if let Some(ri) = &mut self.ri {
                ri.forget_read_row(range.start);
            }
            layout.copy_read(&self.ram, range, bytes);
            self.observe_load(physical, bytes);
        } else if !self.mi_repeat_active() && layout.unanswered(physical, bytes.len()) {
            bytes.fill(0);
            self.record_unacknowledged();
        } else {
            return Err(ExecutionExit::UnsupportedAddress { address, access });
        }
        Ok(())
    }

    fn write_data<const WIDTH: usize>(
        &mut self,
        address: VirtualAddress,
        value: u64,
    ) -> Result<(), ExecutionExit> {
        let mapped = self.data_address(address, WIDTH, Access::Store)?;
        if WIDTH == 8
            && !mapped.cached
            && (self.stores_cartridge_pio(mapped.physical)
                || self.uses_rcp_word_lanes(mapped.physical))
        {
            // The RCP accepts the upper word placed on SysAD first.
            return self.write_uncached_lanes(
                address,
                mapped.physical,
                (value >> 32) as u32,
                WIDTH,
            );
        }
        if matches!(WIDTH, 1 | 2)
            && !mapped.cached
            && let Some(start) = self.store_bus_word(mapped.physical)
        {
            let lane = (mapped.physical.0 & 3) as usize;
            // SysAD shifts the full low GPR word into its lane.
            let word = (value as u32) << (8 * (4 - WIDTH - lane));
            return self.write_uncached_lanes(address, start, word, WIDTH);
        }
        self.write_scalar_ram::<WIDTH>(address, mapped, value)
    }

    fn write_scalar_ram<const WIDTH: usize>(
        &mut self,
        address: VirtualAddress,
        mapped: TranslatedAddress,
        value: u64,
    ) -> Result<(), ExecutionExit> {
        if mapped.cached
            || !self.mi_repeat_active()
            || self.mi_upper_active()
            || self.fast_cached(address)
        {
            return self.store_unconditional(address, mapped, &value.to_be_bytes()[8 - WIDTH..]);
        }
        let physical = mapped.physical;
        let pattern = if WIDTH == 8 {
            value
        } else {
            // Like other narrow SysAD stores, Repeat sees the full low GPR
            // word shifted into its lane.
            let lane = (physical.0 & 3) as usize;
            Self::repeated_word((value as u32) << (8 * (4 - WIDTH - lane)))
        };
        self.store_repeat(address, physical, pattern)
    }

    /// The DBus carries a repeated word in both halves.
    fn repeated_word(word: u32) -> u64 {
        u64::from(word) << 32 | u64::from(word)
    }

    /// Repeat `pattern` from `physical` for an uncached store, using up MI
    /// Repeat. A refusal changes nothing.
    fn store_repeat(
        &mut self,
        address: VirtualAddress,
        physical: PhysicalAddress,
        pattern: u64,
    ) -> Result<(), ExecutionExit> {
        self.charge_stall(cpu_stall::UNCACHED_ACCESS);
        self.publish_before_any()?;
        if let Some(fast) = &mut self.fast {
            // Also for the second word of a merge, which follows at once.
            fast.show_unwritten(0..self.ram.len());
        }
        let layout = self.rdram_map();
        let mi = self.mi.as_mut().expect("MI Repeat active");
        let written = if self
            .ri
            .as_ref()
            .zip(mi.repeat_length())
            .is_some_and(|(ri, length)| ri.repeat_changes_nothing(physical, length))
        {
            mi.consume_repeat();
            true
        } else {
            mi.write_repeat(
                physical,
                pattern.to_be_bytes(),
                &mut self.ram,
                self.hidden_rdram.as_mut(),
                layout,
            )
        };
        if !written {
            return Err(ExecutionExit::UnsupportedAddress {
                address,
                access: Access::Store,
            });
        }
        if let Some(ri) = &mut self.ri {
            ri.forget_read_rows();
        }
        Ok(())
    }

    /// An uncached SWL, SWR, SDL or SDR with Repeat armed. SDL and SDR drive
    /// one word at a time. Repeat takes the first, and a second word is an
    /// ordinary write.
    fn store_repeat_merge(
        &mut self,
        address: VirtualAddress,
        physical: PhysicalAddress,
        value: u64,
        transfer: MergeTransfer,
    ) -> Result<(), ExecutionExit> {
        let offset = physical.0 as usize & (transfer.width - 1);
        let aligned = PhysicalAddress(physical.0 - offset as u32);
        let start = if transfer.left { physical } else { aligned };
        let shifted = Self::merge_sysad(physical, value, &transfer);
        if transfer.width == 4 {
            return self.store_repeat(address, start, Self::repeated_word(shifted as u32));
        }
        let whole = if transfer.left { 0 } else { 7 };
        if offset == whole {
            return self.store_repeat(address, start, value);
        }
        let high = (shifted >> 32) as u32;
        let (word, second) = match (transfer.left, offset < 4) {
            (true, true) => (high, Some(4..8)),
            (true, false) => (shifted as u32, None),
            (false, true) => (high, None),
            (false, false) => (high, Some(4..offset + 1)),
        };
        // Resolve the second word first, so that a refusal changes nothing.
        let layout = self.rdram_map();
        let second = match second {
            Some(lanes) => {
                let at = PhysicalAddress(aligned.0 + 4);
                let Some(range) = layout.range(at, lanes.len()) else {
                    return Err(ExecutionExit::UnsupportedAddress {
                        address,
                        access: Access::Store,
                    });
                };
                Some((lanes, range))
            }
            None => None,
        };
        self.store_repeat(address, start, Self::repeated_word(word))?;
        if let Some((lanes, range)) = second {
            self.ram[range.clone()].copy_from_slice(&shifted.to_be_bytes()[lanes]);
            crate::hidden_rdram::transfer(self.hidden_rdram.as_mut(), &self.ram, range);
        }
        Ok(())
    }

    #[inline(always)]
    fn store_unconditional(
        &mut self,
        address: VirtualAddress,
        mapped: TranslatedAddress,
        bytes: &[u8],
    ) -> Result<(), ExecutionExit> {
        let cached = mapped.cached;
        self.write_ram_bytes(address, mapped, bytes)?;
        if cached {
            self.charge_store_interlock();
        }
        Ok(())
    }

    #[inline(always)]
    fn write_ram_bytes(
        &mut self,
        address: VirtualAddress,
        mapped: TranslatedAddress,
        bytes: &[u8],
    ) -> Result<(), ExecutionExit> {
        let access = Access::Store;
        let TranslatedAddress { physical, cached } = mapped;
        if cached {
            self.cached_data_line(address, physical, access)?
                .write(physical, bytes);
            self.observe_store(physical, bytes);
        } else if (self.mi_upper_active() || self.mi_repeat_active()) && !self.fast_cached(address)
        {
            return Err(ExecutionExit::UnsupportedAddress { address, access });
        } else {
            let layout = self.rdram_map();
            if let Some(range) = layout.range(physical, bytes.len()) {
                self.publish_before_access(&range, Access::Store)?;
                self.post_ram_store(address, physical, range, bytes)?;
                self.observe_store(physical, bytes);
            } else if layout.unanswered(physical, bytes.len()) {
                self.charge_stall(cpu_stall::UNCACHED_ACCESS);
                self.record_unacknowledged();
            } else {
                return Err(ExecutionExit::UnsupportedAddress { address, access });
            }
        }
        Ok(())
    }

    fn observe_store(&mut self, physical: PhysicalAddress, bytes: &[u8]) {
        if self
            .code_observer
            .as_ref()
            .is_some_and(|observer| observer.tracks_stores())
        {
            let ram = self.rdram_map().range(physical, bytes.len());
            let observer = self.code_observer.as_mut().expect("tracking stores");
            observer.stored(self.cpu.pc.0, physical, ram, bytes);
        }
    }

    /// The stepped CPU is about to run the instruction at its PC.
    fn observe_step(&mut self) {
        let Some(observer) = self.code_observer.as_mut() else {
            return;
        };
        if let Some(retire) = observer.retire.as_mut() {
            retire.link_before = self.cpu.gpr[31];
        }
        if let Some(capture) = observer.capture.as_mut() {
            let pc = self.cpu.pc.0;
            capture.before_step(
                self.cpu.time,
                crate::code_replay::StepState {
                    pc,
                    delay_slot: self.cpu.delay_slot,
                    gpr: &self.cpu.gpr,
                    hi: self.hi_lo.hi,
                    lo: self.hi_lo.lo,
                    exception_pc: self
                        .cop0
                        .as_ref()
                        .map_or(0, |cop0| cop0.exception_pc(pc as u32)),
                },
            );
        }
    }

    /// A CPU load of RDRAM `bytes` at `physical`, as the CPU received them.
    #[inline(always)]
    fn observe_load(&mut self, physical: PhysicalAddress, bytes: &[u8]) {
        if self
            .code_observer
            .as_ref()
            .is_some_and(|observer| observer.tracks_stores())
        {
            self.observe_load_slow(physical, bytes);
        }
    }

    /// An SP register access, SP local memory store or fetch from SP
    /// memory, which code replay cannot reproduce.
    fn observe_sp_device_access(&mut self) {
        if let Some(capture) = self
            .code_observer
            .as_mut()
            .and_then(|observer| observer.capture.as_mut())
        {
            capture.used_sp_device(self.cpu.pc.0);
        }
    }

    fn observe_sp_load(&mut self, physical: PhysicalAddress, word: u32) {
        if let Some(capture) = self
            .code_observer
            .as_mut()
            .and_then(|observer| observer.capture.as_mut())
        {
            capture.read_sp(self.cpu.pc.0, physical, word);
        }
    }

    #[inline(never)]
    fn observe_load_slow(&mut self, physical: PhysicalAddress, bytes: &[u8]) {
        let ram = self.rdram_map().range(physical, bytes.len());
        if let (Some(observer), Some(rom), Some(ram)) =
            (self.code_observer.as_mut(), self.cartridge.as_deref(), ram)
        {
            observer.read(self.cpu.time, self.cpu.pc.0, ram, bytes, rom);
        }
    }

    /// The RDP barrier and chip selection precede this store. Only a
    /// direct KSEG1 word can overlap the successor's instruction fill.
    fn post_ram_store(
        &mut self,
        address: VirtualAddress,
        physical: PhysicalAddress,
        range: Range<usize>,
        bytes: &[u8],
    ) -> Result<(), ExecutionExit> {
        if bytes.len() == 4 && address.kseg1_physical().is_some() {
            self.overlap_instruction_fill(physical, true)?;
        }
        self.ram[range.clone()].copy_from_slice(bytes);
        self.finish_uncached_store(range);
        if self.cpu_stall.is_some() {
            self.stall_accrued += self.store_buffer.post(self.cpu.time.ticks(), bytes.len());
        }
        Ok(())
    }

    /// Capture the old instruction line before a colliding store publishes
    /// RAM. A dirty D-cache writeback overlaps only the immediate successor.
    /// The pinned uncached SW probes also see a fill two words ahead.
    fn overlap_instruction_fill(
        &mut self,
        destination: PhysicalAddress,
        posted: bool,
    ) -> Result<(), ExecutionExit> {
        let next = self.successor_pc();
        let after = VirtualAddress(next.0.wrapping_add(4));
        let written = destination.0 / LINE_BYTES as u32;
        let overlaps = |pc: VirtualAddress| {
            pc.is_kseg0()
                && pc
                    .direct_physical(true)
                    .is_some_and(|p| p.0 / LINE_BYTES as u32 == written)
        };
        let target = if overlaps(next) {
            next
        } else if posted
            && self.cpu.delay_slot.is_none()
            && overlaps(after)
            && self
                .cached_kernel_instruction(next)
                .is_some_and(|word| word == 0 || word >> 26 == 0x2b)
        {
            // Only straight-line NOP and consecutive SW were measured.
            after
        } else {
            return Ok(());
        };
        // The memory path also serves merge, conditional and COP1 stores.
        // Limit this observation to SW and the selected CACHE operation.
        if self.cpu_stall.is_some()
            && self.cpu.pc.is_kseg0()
            && target.0.is_multiple_of(4)
            && self.rdram_map().is_identity(self.ram.len())
            && (destination.0 as usize) < self.ram.len()
            && self
                .cached_kernel_instruction(self.cpu.pc)
                .is_some_and(|word| matches!(word >> 26, 0x2b | 0x2f))
        {
            // Reuse the demand fetch barrier, row update and miss charge.
            // All other refusal checks precede this fill.
            self.fetch_instruction(target)?;
        }
        Ok(())
    }

    /// Publish the effects of an ordinary or generated CPU write to
    /// installed RAM. Both scalar stores and guarded runs stay in one
    /// 4 KiB page. The caller accounts for each store buffer admission.
    fn finish_uncached_store(&mut self, range: Range<usize>) {
        debug_assert_eq!(range.start >> 12, (range.end - 1) >> 12);
        if let Some(fast) = &mut self.fast {
            fast.show_unwritten(range.clone());
        }
        if let Some(ri) = &mut self.ri {
            ri.forget_read_row(range.start);
        }
        crate::hidden_rdram::transfer(self.hidden_rdram.as_mut(), &self.ram, range);
    }

    fn execute_linked_transfer(
        &mut self,
        address: VirtualAddress,
        register: usize,
        transfer: LinkedTransfer,
    ) -> Result<InstructionFlow, ExecutionExit> {
        let width = transfer.width();
        let value = match transfer {
            LinkedTransfer::LoadWord | LinkedTransfer::LoadDoubleword => {
                let access = Access::Load;
                let mapped = self.linked_address(address, width, access)?;
                let ll_addr = mapped.physical.0 >> 4;
                let cached = mapped.cached;
                let value = if width == 4
                    && !mapped.cached
                    && self.pi.is_some()
                    && Pi::upper_cartridge_pio_word(mapped.physical)
                {
                    u64::from(self.read_uncached_word(address, mapped.physical, access)?)
                } else {
                    self.check_linked_ram(address, &mapped, width, access)?;
                    let mut bytes = [0; 8];
                    self.read_ram_bytes(address, mapped, &mut bytes[8 - width..])?;
                    u64::from_be_bytes(bytes)
                };
                let value = if width == 4 {
                    sign_extend_word(value as u32)
                } else {
                    value
                };
                let cop0 = self
                    .cop0
                    .as_mut()
                    .expect("linked instruction requires COP0");
                cop0.ll_addr = ll_addr;
                cop0.ll_bit = true;
                if cached {
                    self.charge_load_interlock(register);
                }
                value
            }
            LinkedTransfer::StoreWord | LinkedTransfer::StoreDoubleword => {
                let target = self.cpu.gpr[register];
                let access = Access::Store;
                let mapped = self.linked_address(address, width, access)?;
                self.check_linked_ram(address, &mapped, width, access)?;
                let linked = self
                    .cop0
                    .as_ref()
                    .expect("linked instruction requires COP0")
                    .ll_bit;
                if linked {
                    let cached = mapped.cached;
                    if !cached && self.mi_repeat_active() {
                        let pattern = if width == 8 {
                            target
                        } else {
                            Self::repeated_word(target as u32)
                        };
                        self.store_repeat(address, mapped.physical, pattern)?;
                    } else {
                        self.write_ram_bytes(address, mapped, &target.to_be_bytes()[8 - width..])?;
                    }
                    // The successor can address memory through the result.
                    self.write_register(register, 1);
                    if cached {
                        self.charge_store_interlock();
                    }
                    return Ok(InstructionFlow::Sequential);
                }
                0
            }
        };
        self.write_register(register, value);
        Ok(InstructionFlow::Sequential)
    }

    // CACHE uses load translation too, but the timing probes cover only
    // actual data transfers. Keep fetch and CACHE on access_address.
    fn transfer_address(
        &mut self,
        address: VirtualAddress,
        width: usize,
        access: Access,
    ) -> Result<TranslatedAddress, ExecutionExit> {
        self.access_address(address, width, access)
            .inspect_err(|exit| {
                let timed = match exit {
                    ExecutionExit::AddressError { .. } => self.cop0.is_some(),
                    ExecutionExit::TlbFaultDelivered { fault, .. } => *fault == TlbFault::Miss,
                    _ => false,
                };
                if timed && let Some(stall) = self.cpu_stall.as_mut() {
                    stall.pending = cpu_stall::INTEGER_FAULT;
                }
            })
    }

    fn linked_address(
        &mut self,
        address: VirtualAddress,
        width: usize,
        access: Access,
    ) -> Result<TranslatedAddress, ExecutionExit> {
        // Translation and alignment precede checking LLBit, even for a
        // conditional store that will fail without accessing memory.
        let mapped = self.transfer_address(address, width, access)?;
        let accesses = access == Access::Load || self.cop0.as_ref().is_some_and(|cop0| cop0.ll_bit);
        if accesses {
            self.check_data_watch(address, mapped.physical, access)?;
        }
        let mapped = self.memory_lane(address, mapped, width, access)?;
        if access == Access::Load && !mapped.cached {
            self.charge_stall(cpu_stall::UNCACHED_ACCESS);
        }
        Ok(mapped)
    }

    fn check_linked_ram(
        &self,
        address: VirtualAddress,
        mapped: &TranslatedAddress,
        width: usize,
        access: Access,
    ) -> Result<(), ExecutionExit> {
        let layout = self.rdram_map();
        let supported = if mapped.cached {
            layout.contains_cached_address(mapped.physical, width)
        } else {
            !self.mi_upper_active() && layout.range(mapped.physical, width).is_some()
        };
        if !supported {
            return Err(ExecutionExit::UnsupportedAddress { address, access });
        }
        Ok(())
    }

    #[inline(always)]
    fn cached_data_line(
        &mut self,
        address: VirtualAddress,
        physical: PhysicalAddress,
        access: Access,
    ) -> Result<&mut DataLine, ExecutionExit> {
        let line_start = PhysicalAddress(physical.0 & !(dcache::LINE_BYTES as u32 - 1));
        let in_aperture = ri::in_register_aperture(line_start);
        if in_aperture && access == Access::Store {
            // A dirty register line would write back to registers that the
            // model only programs through uncached words. Refuse by address,
            // so a line filled earlier cannot be dirtied after MI Upper or
            // the RI bus state changes.
            return Err(ExecutionExit::UnsupportedAddress { address, access });
        }
        if !in_aperture
            && self
                .dcache
                .as_ref()
                .is_some_and(|cache| cache.hit(address, physical).is_some())
        {
            return Ok(self
                .dcache
                .as_mut()
                .and_then(|cache| cache.hit_mut(address, physical))
                .expect("the data line is still resident"));
        }
        let layout = self.rdram_map();
        let repeating = self.mi_repeat_active();
        if repeating && layout.unanswered(line_start, dcache::LINE_BYTES) {
            return Err(ExecutionExit::UnsupportedAddress { address, access });
        }
        if self.rdp_output_deferred() {
            if repeating {
                self.publish_before_any()?;
            } else {
                self.publish_before_data_fill(address, line_start, layout)?;
            }
        }
        if access == Access::Store
            && address.is_kseg0()
            && let Some(victim) = self
                .dcache
                .as_ref()
                .and_then(|cache| cache.victim(address, physical))
            && layout.range(line_start, dcache::LINE_BYTES).is_some()
        {
            self.overlap_instruction_fill(victim, false)?;
        }
        let register_fill = if in_aperture {
            self.chip_register_bytes::<{ dcache::LINE_BYTES }>(line_start)
        } else {
            None
        };
        let before_store =
            access == Access::Load && self.cpu_stall.is_some() && self.refill_before_store(address);
        let cache = self.dcache.get_or_insert_with(dcache::DataCache::allocate);
        let result = cache
            .line(
                address,
                physical,
                &mut Rdram {
                    data: &mut self.ram,
                    hidden: self.hidden_rdram.as_mut(),
                    repeat: self.mi.as_mut(),
                },
                layout,
                register_fill,
            )
            .ok_or(ExecutionExit::UnsupportedAddress { address, access })?;
        if self.cpu_stall.is_some() {
            let mut timing = LineTiming {
                ri: self.ri.as_mut(),
                dirty_refill: &mut self.dirty_refill,
                picture_line: self.vi.as_ref().is_some_and(crate::vi::Vi::picture_line),
            };
            self.stall_accrued += timing.stall(
                result.service,
                physical,
                access,
                self.cpu.time.ticks(),
                before_store,
                self.dp.as_mut(),
            );
        }
        if repeating && let Some(ri) = self.ri.as_mut() {
            // A repeated writeback reaches past its own line.
            ri.forget_read_rows();
        }
        if result.unanswered {
            // The result borrows the cache, so record through the RI field rather
            // than `record_unacknowledged`. Only the RI chip map leaves an
            // access unanswered.
            self.ri
                .as_mut()
                .expect("an RI chip map")
                .record_unacknowledged();
        }
        Ok(result.line)
    }

    /// Stop before a data-cache fill at `line_start` reads RDRAM, or writes
    /// back a dirty line, that deferred RDP output touches.
    #[cold]
    fn publish_before_data_fill(
        &mut self,
        address: VirtualAddress,
        line_start: PhysicalAddress,
        layout: crate::ri::RdramMap,
    ) -> Result<(), ExecutionExit> {
        if let Some(range) = layout.range(line_start, dcache::LINE_BYTES) {
            self.publish_before_access(&range, Access::Load)?;
        }
        if let Some(range) = self
            .dcache
            .as_ref()
            .and_then(|cache| cache.victim(address, line_start))
            .and_then(|victim| layout.range(victim, dcache::LINE_BYTES))
        {
            self.publish_before_access(&range, Access::Store)?;
        }
        Ok(())
    }

    /// Whether the fill of the line at `line_start`, with its dirty
    /// `victim`, would stop for deferred RDP output in
    /// [`Self::publish_before_data_fill`]. Paths that cannot stop refuse
    /// such a fill instead, and stepping publishes the output.
    pub(super) fn data_fill_awaits_rdp(
        dp: Option<&crate::dp::Dpc>,
        layout: crate::ri::RdramMap,
        line_start: PhysicalAddress,
        victim: Option<PhysicalAddress>,
    ) -> bool {
        use crate::rdp_footprint::Access as Rdp;
        let Some(dp) = dp.filter(|dp| dp.output_deferred()) else {
            return false;
        };
        let blocks = |line, access| {
            layout
                .range(line, dcache::LINE_BYTES)
                .is_some_and(|range| dp.output_blocks(&range, access))
        };
        blocks(line_start, Rdp::Read) || victim.is_some_and(|victim| blocks(victim, Rdp::Write))
    }

    /// A block read of the RDRAM chip registers, as a data-cache line fill
    /// performs it. Upper and Repeat are outside the modeled block reads.
    fn chip_register_bytes<const N: usize>(&self, physical: PhysicalAddress) -> Option<[u8; N]> {
        if self.mi_repeat_active() || self.mi_upper_active() {
            return None;
        }
        let mut bytes = [0; N];
        self.ri
            .as_ref()?
            .read_chip_bytes(physical, &mut bytes, false)
            .then_some(bytes)
    }

    fn data_line_range(
        &self,
        address: VirtualAddress,
        physical: PhysicalAddress,
        access: Access,
    ) -> Result<Range<usize>, ExecutionExit> {
        let start = PhysicalAddress(physical.0 & !(dcache::LINE_BYTES as u32 - 1));
        self.rdram_range(start, dcache::LINE_BYTES)
            .ok_or(ExecutionExit::UnsupportedAddress { address, access })
    }

    #[inline(always)]
    fn data_address(
        &mut self,
        address: VirtualAddress,
        width: usize,
        access: Access,
    ) -> Result<TranslatedAddress, ExecutionExit> {
        let mapped = self.transfer_address(address, width, access)?;
        self.check_data_watch(address, mapped.physical, access)?;
        let mapped = self.memory_lane(address, mapped, width, access)?;
        // Successful stores and RDRAM word reads select their timing
        // at the destination, after any required publication.
        if access == Access::Load
            && !mapped.cached
            && (width != 4 || self.rdram_range(mapped.physical, width).is_none())
        {
            if let Some(port) = self.rcp_register_word(mapped.physical, width) {
                let now = self.cpu.time.ticks();
                self.charge_stall(if port == cpu_stall::RcpReadPort::SpStatus {
                    self.sp_status_write.readback(now)
                } else {
                    port.word_read(now)
                });
            } else {
                self.charge_base_read(mapped.physical);
            }
        }
        Ok(mapped)
    }

    /// Warm service for the measured register ports, including mirrors.
    fn rcp_register_word(
        &self,
        physical: PhysicalAddress,
        width: usize,
    ) -> Option<cpu_stall::RcpReadPort> {
        use crate::rsp::Rsp;
        use cpu_stall::RcpReadPort;
        if width != 4 {
            return None;
        }
        if self.rsp.is_some() {
            match Rsp::register_address(physical) {
                Some(Rsp::SP_STATUS) => return Some(RcpReadPort::SpStatus),
                Some(Rsp::SP_DMA_BUSY) => return Some(RcpReadPort::SpDmaBusy),
                _ => {}
            }
        }
        if self.dp.is_some() && crate::dp::Dpc::register(physical.0).is_some() {
            Some(RcpReadPort::Dpc)
        } else if self
            .mi
            .as_ref()
            .is_some_and(|mi| mi.read_word(physical, 0).is_some())
        {
            Some(RcpReadPort::Mips)
        } else if self.vi.is_some() && crate::vi::Vi::register(physical).is_some()
            || self
                .cartridge_ai
                .as_ref()
                .is_some_and(|ai| Ai::register(physical).and_then(|r| ai.read(r)).is_some())
        {
            Some(RcpReadPort::VideoOrAudio)
        } else if self
            .pi
            .as_ref()
            .is_some_and(|pi| pi.has_nominal_read_service(physical))
        {
            Some(RcpReadPort::Peripheral)
        } else if self
            .cartridge_si
            .as_ref()
            .is_some_and(|si| Si::register(physical).and_then(|r| si.read(r)).is_some())
        {
            Some(RcpReadPort::Serial)
        } else {
            None
        }
    }

    fn idle_rdram_word(&self, physical: PhysicalAddress, width: usize) -> bool {
        // Preserve the separately measured load after buffered stores,
        // including the tail after the final slot becomes available.
        width == 4
            && self.cpu_stall.is_some()
            && self.rdram_range(physical, width).is_some()
            && self.store_buffer.idle(self.cpu.time.ticks())
    }

    fn charge_base_read(&mut self, physical: PhysicalAddress) {
        // SP local reads select their cost at the word port, after any
        // leading RSP has returned to the CPU's current clock.
        if !SpLocalMemory::in_cpu_aperture(physical) {
            self.charge_stall(cpu_stall::UNCACHED_ACCESS);
        }
    }

    /// Adds `ticks` to the stall of the instruction being executed, when the
    /// stall model is enabled.
    fn charge_stall(&mut self, ticks: u32) {
        if self.cpu_stall.is_some() {
            self.stall_accrued += ticks;
        }
    }

    #[inline(always)]
    fn memory_lane(
        &self,
        address: VirtualAddress,
        mut mapped: TranslatedAddress,
        width: usize,
        access: Access,
    ) -> Result<TranslatedAddress, ExecutionExit> {
        if self.cop0.as_ref().is_some_and(Cop0::reverse_endian) {
            let layout = self.rdram_map();
            let memory = if mapped.cached {
                layout.contains_cached_address(mapped.physical, width)
            } else {
                layout.range(mapped.physical, width).is_some()
            };
            if !memory {
                return Err(ExecutionExit::UnsupportedAddress { address, access });
            }
            // Check the original virtual address before steering the physical
            // byte lanes of the translated 64-bit bus word.
            mapped.physical.0 ^= 8 - width as u32;
        }
        Ok(mapped)
    }

    fn check_data_watch(
        &mut self,
        address: VirtualAddress,
        physical: PhysicalAddress,
        access: Access,
    ) -> Result<(), ExecutionExit> {
        let Some(cop0) = self
            .cop0
            .as_mut()
            .filter(|cop0| cop0.watch_matches(physical, access))
        else {
            return Ok(());
        };
        if cop0.exception_level() {
            // NEC §6.4.17 postpones delivery at EXL. The access proceeds and
            // the first match waits for EXL to clear (Accu64 ID 9).
            cop0.watch_pending.get_or_insert(PendingWatch {
                address,
                store: access == Access::Store,
            });
            return Ok(());
        }
        cop0.enter_general_exception(&self.cpu, 23);
        self.cpu.pc = cop0.general_vector();
        self.flush_cpu_pipeline();
        Err(ExecutionExit::WatchpointDelivered { address, access })
    }

    #[inline(always)]
    fn access_address(
        &mut self,
        address: VirtualAddress,
        width: usize,
        access: Access,
    ) -> Result<TranslatedAddress, ExecutionExit> {
        let mapped = self.modeled_access_address(address, width, access)?;
        let mapped = TranslatedAddress {
            cached: mapped.cached && self.fast.is_none(),
            ..mapped
        };
        Ok(mapped)
    }

    #[inline(always)]
    fn modeled_access_address(
        &mut self,
        address: VirtualAddress,
        width: usize,
        access: Access,
    ) -> Result<TranslatedAddress, ExecutionExit> {
        if !address.0.is_multiple_of(width as u64) {
            return Err(ExecutionExit::AddressError { address, access });
        }
        let unsupported = ExecutionExit::UnsupportedAddress { address, access };
        let (mode, extended) = self
            .cop0
            .as_ref()
            .map_or((OperatingMode::Kernel, false), Cop0::address_mode);
        if mode == OperatingMode::Kernel
            && let Some(physical) = address.direct_physical(self.cop0.is_some())
        {
            return Ok(TranslatedAddress {
                physical,
                cached: self.cached_kseg0(address),
            });
        }
        let cop0 = self.cop0.as_mut().ok_or(unsupported)?;
        if cop0.error_level() && address.0 < 0x8000_0000 {
            return Ok(TranslatedAddress {
                physical: PhysicalAddress(address.0 as u32),
                cached: false,
            });
        }
        // The TLB compares this address, which a narrow user access replaces.
        let mut compared = address;
        if !extended {
            if address.0 as u32 >> 31 == 0 {
                // The upper half doesn't have to extend a clear bit 31.
                // `Cop0::fault_addresses` gives the matching fault registers.
                if cop0.error_level() {
                    // Nothing measures ERL's unmapped segment with upper bits.
                    return Err(unsupported);
                }
                if mode == OperatingMode::User {
                    compared = VirtualAddress(u64::from(address.0 as u32));
                }
            } else {
                // NEC Tables 5-1 and 5-2.
                let segment = match mode {
                    OperatingMode::User => false,
                    OperatingMode::Supervisor => {
                        matches!(address.0 as u32, 0xc000_0000..=0xdfff_ffff)
                    }
                    OperatingMode::Kernel => true,
                };
                if !segment || !address.is_sign_extended_32() {
                    return Err(ExecutionExit::AddressError { address, access });
                }
            }
        } else if mode != OperatingMode::Kernel {
            // NEC Tables 5-1 and 5-2. User and supervisor mappings always use the TLB.
            let supervisor_segment = mode == OperatingMode::Supervisor
                && matches!(
                    address.0,
                    0xffff_ffff_c000_0000..=0xffff_ffff_dfff_ffff
                        | 0x4000_0000_0000_0000..=0x4000_00ff_ffff_ffff
                );
            if address.0 > 0x0000_00ff_ffff_ffff && !supervisor_segment {
                return Err(ExecutionExit::AddressError { address, access });
            }
        } else {
            // NEC Table 5-4. Compatibility KSEG0/1 were translated above.
            match address.0 {
                0x0000_0000_0000_0000..=0x0000_00ff_ffff_ffff
                | 0x4000_0000_0000_0000..=0x4000_00ff_ffff_ffff
                | 0xc000_0000_0000_0000..=0xc000_00ff_7fff_ffff
                | 0xffff_ffff_c000_0000..=u64::MAX => {}
                unmapped @ 0x8000_0000_0000_0000..=0xbfff_ffff_ffff_ffff
                    if unmapped & 0x07ff_ffff_0000_0000 == 0 =>
                {
                    return Ok(TranslatedAddress {
                        physical: PhysicalAddress(unmapped as u32),
                        cached: (unmapped >> 59) & 7 != 2,
                    });
                }
                _ => return Err(ExecutionExit::AddressError { address, access }),
            }
        }
        match cop0.tlb.translate_cached(compared, access) {
            Translation::Mapped(mapped) => Ok(mapped),
            Translation::UnsupportedPageMask => Err(unsupported),
            Translation::MultipleMatches => {
                cop0.shut_down_tlb();
                Err(ExecutionExit::TlbShutdown)
            }
            Translation::Fault(fault) => {
                self.cpu.pc = cop0.enter_tlb_fault(&self.cpu, address, access, fault);
                self.flush_cpu_pipeline();
                Err(ExecutionExit::TlbFaultDelivered {
                    address,
                    access,
                    fault,
                })
            }
        }
    }
}

fn divide(dividend: u64, divisor: u64, signed: bool) -> (u64, u64) {
    match (divisor, signed) {
        // VR4300 zero-divisor results from the pinned nemu64-test cases.
        (0, true) if (dividend as i64) < 0 => (1, dividend),
        (0, _) => (u64::MAX, dividend),
        (_, true) => {
            let dividend = dividend as i64;
            let divisor = divisor as i64;
            (
                dividend.wrapping_div(divisor) as u64,
                dividend.wrapping_rem(divisor) as u64,
            )
        }
        (_, false) => (dividend / divisor, dividend % divisor),
    }
}

fn divide_signed_word(dividend: i32, divisor: u64) -> Option<(u64, u64)> {
    // Thar0's VR4300 probe (ba98a31f) uses the full signed divisor
    // when its word and doubleword signs agree.
    let negative = (divisor as i32).is_negative();
    if negative == (divisor as i64).is_negative() {
        return Some(divide(i64::from(dividend) as u64, divisor, true));
    }

    // Inferred from Thar0's div_data.bin (fca9f406). See the signed
    // DIV contract in ARCHITECTURE.md for the interval and its limits.
    // The leading magnitude bit is zero. Each next digit alternates
    // unless the signed trial product falls in the repeat interval.
    const UNIT: u128 = 1 << 64;
    const START: u128 = 13 * UNIT;
    let width = u128::from((divisor as i64).unsigned_abs());
    let magnitude = UNIT - width; // negate according to bit 31
    let end = START + width;
    let mut quotient = 0u32;
    for bit in (0..31).rev() {
        let last = quotient & 1;
        let trial = u128::from(2 * quotient + 1) * magnitude;
        let position = if last == 0 {
            trial
        } else {
            trial.wrapping_neg()
        } & (16 * UNIT - 1);

        // The recordings do not distinguish whether incoming dividend
        // bits shift either boundary. Refuse before changing HI or LO.
        let incoming = u128::from(dividend.unsigned_abs() >> bit);
        if position.abs_diff(START) <= incoming || position.abs_diff(end) <= incoming {
            return None;
        }
        let repeat = (START..end).contains(&position);
        quotient = (quotient << 1) | (last ^ u32::from(!repeat));
    }
    if dividend.is_negative() != negative {
        quotient = quotient.wrapping_neg();
    }
    let remainder = (dividend as u32).wrapping_sub((divisor as u32).wrapping_mul(quotient));
    Some((u64::from(quotient), u64::from(remainder)))
}

fn word_product(left: u64, right: u64, signed: bool) -> [u64; 2] {
    let product = if signed {
        // The VR4300 uses full RS and a signed 35-bit RT.
        let multiplier = ((right << 29) as i64) >> 29;
        (left as i64).wrapping_mul(multiplier) as u64
    } else {
        u64::from(left as u32) * u64::from(right as u32)
    };
    [
        sign_extend_word((product >> 32) as u32),
        sign_extend_word(product as u32),
    ]
}

fn sign_extend_word(word: u32) -> u64 {
    word as i32 as i64 as u64
}

fn next_count_sample(value: u64) -> u64 {
    sign_extend_word((value as u32).wrapping_add(1))
}

fn word_operand(value: u64) -> Option<u32> {
    let word = value as u32;
    (sign_extend_word(word) == value).then_some(word)
}

/// Execute one sequential instruction whose only possible effect is a
/// GPR write. No PC or time dependency, fault, new wait or deferred work.
/// A refusal leaves all operands intact for the rest of the interpreter.
#[inline(always)]
fn register_alu(gpr: &mut [u64; 32], word: u32, vr4300: bool) -> bool {
    let op = word >> 26;
    let rs = ((word >> 21) & 31) as usize;
    let rt = ((word >> 16) & 31) as usize;
    let mut destination = rt;
    let left = gpr[rs];
    let immediate = word as u16;
    let signed = i64::from(immediate as i16);
    let result = match op {
        0x09 if vr4300 || word_operand(left).is_some() => {
            sign_extend_word((left as u32).wrapping_add_signed(i32::from(immediate as i16)))
        }
        0x0a => u64::from((left as i64) < signed),
        0x0b => u64::from(left < signed as u64),
        0x0c => left & u64::from(immediate),
        0x0d => left | u64::from(immediate),
        0x0e => left ^ u64::from(immediate),
        // VR4300 LUI matches the immediate-only ares model even when
        // rs participates in a load interlock. See the CPU clock notes.
        0x0f if vr4300 || rs == 0 => sign_extend_word(u32::from(immediate) << 16),
        0 => {
            destination = ((word >> 11) & 31) as usize;
            let shift = (word >> 6) & 31;
            let right = gpr[rt];
            let funct = word & 63;
            let word_count = (left & 31) as u32;
            // Preserve the portable diagnostic's original input boundary.
            if !vr4300 && matches!(funct, 2 | 3 | 6 | 7) && word_operand(right).is_none() {
                return false;
            }
            // SRA and SRAV shift the full source before sign-extending
            // the low word. SRL and SRLV discard the upper bits first.
            match funct {
                0 if vr4300 || rs == 0 => sign_extend_word((right as u32) << shift),
                2 if vr4300 || rs == 0 => sign_extend_word((right as u32) >> shift),
                3 if vr4300 || rs == 0 => sign_extend_word(((right as i64) >> shift) as u32),
                _ if shift != 0 => return false,
                0x04 => sign_extend_word((right as u32) << word_count),
                0x06 => sign_extend_word((right as u32) >> word_count),
                0x07 => sign_extend_word(((right as i64) >> word_count) as u32),
                0x21 if vr4300
                    || (word_operand(left).is_some() && word_operand(right).is_some()) =>
                {
                    sign_extend_word((left as u32).wrapping_add(right as u32))
                }
                0x23 if vr4300 => sign_extend_word((left as u32).wrapping_sub(right as u32)),
                0x24 => left & right,
                0x25 => left | right,
                0x26 => left ^ right,
                0x27 => !(left | right),
                0x2a => u64::from((left as i64) < (right as i64)),
                0x2b => u64::from(left < right),
                _ => return false,
            }
        }
        _ => return false,
    };
    write_gpr(gpr, destination, result);
    true
}

fn write_gpr(gpr: &mut [u64; 32], rd: usize, value: u64) {
    if rd != 0 {
        gpr[rd] = value;
    }
}

/// The state that times a data line's service. Stepping borrows it at the
/// access's issue tick. Generated blocks borrow it with the issue tick of
/// the access's word, so a fill owes the same clocks on either engine.
pub(in crate::reference) struct LineTiming<'a> {
    pub(in crate::reference) ri: Option<&'a mut ri::RdramInterface>,
    pub(in crate::reference) dirty_refill: &'a mut cpu_stall::DirtyRefill,
    pub(in crate::reference) picture_line: bool,
}

impl LineTiming<'_> {
    /// Stall clocks after the line access at `now`. `before_store` is the
    /// Accu64 IRB1 load followed by an independent store to another line.
    pub(in crate::reference) fn stall(
        &mut self,
        service: dcache::LineService,
        physical: PhysicalAddress,
        access: Access,
        now: u64,
        before_store: bool,
        rdp: Option<&mut crate::dp::Dpc>,
    ) -> u32 {
        use dcache::LineService;
        let mut rdp_wait = 0;
        if let Some(rdp) = rdp {
            use crate::dp::contention::{DATA_FILL, WRITE_BACK};
            let ticks = match service {
                LineService::Hit | LineService::RegisterOrUnansweredFill => 0,
                LineService::RdramFill { .. } => DATA_FILL,
                LineService::DirtyRdramFill { .. } | LineService::WriteBackAndFill => {
                    DATA_FILL + WRITE_BACK
                }
            };
            if ticks != 0 {
                rdp.contend(now, ticks);
                rdp_wait = rdp.fill_wait(now);
            }
        }
        let stall = match service {
            LineService::Hit => 0,
            LineService::RdramFill { start, replacing } => {
                // Both demand loads and allocating stores read the line.
                let row = self
                    .ri
                    .as_mut()
                    .and_then(|ri| ri.read_fill(physical, start));
                let wait = self.dirty_refill.wait(now);
                let admission = now.saturating_add(u64::from(wait));
                if access == Access::Store {
                    wait + cpu_stall::clean_store_fill(admission, row)
                } else {
                    cpu_stall::load_fill(admission, wait, row, replacing, self.picture_line)
                        + u32::from(before_store) * cpu_stall::REFILL_BEFORE_STORE
                }
            }
            LineService::DirtyRdramFill { victim } if let Some(ri) = &mut self.ri => {
                let (row, same_bank) = ri.dirty_fill(physical, victim);
                self.dirty_refill
                    .reserve(now, row, same_bank, access == Access::Store)
            }
            LineService::RegisterOrUnansweredFill => cpu_stall::DATA_LINE_FILL,
            LineService::WriteBackAndFill | LineService::DirtyRdramFill { .. } => {
                if let Some(ri) = &mut self.ri {
                    ri.forget_read_rows();
                }
                cpu_stall::DATA_LINE_FILL + cpu_stall::DATA_LINE_WRITE_BACK
            }
        };
        let stall = stall + rdp_wait;
        debug_assert!(stall <= cpu_stall::MAX_DATA_LINE_STALL);
        stall
    }
}
