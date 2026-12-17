// SPDX-License-Identifier: GPL-3.0-or-later

//! Runs a bounded part of the ordinary machine between a pending RSP draw or
//! texture load and its publication. Any possible observer leaves the next
//! effect for ordinary execution after publication.

use crate::cop0::{Cop0, OperatingMode};
use crate::dp::{DrawDpc, DrawWindow, RdpDrawRegisters, overlaps};
use crate::hidden_rdram::WRITTEN_PAGE_BYTES;
use crate::integer_ir::{Action, DataWidth, IntegerOp, Operand};
use crate::rsp::Rsp;
use crate::{Access, Machine, VirtualAddress};
use std::ops::Range;

#[cfg(test)]
mod project_draw_idle_tests;

/// Work already performed while the first submission remained pending.
#[derive(Default)]
#[must_use]
pub struct RdpDrawProgress {
    pub retired: u64,
    /// A following draw was framed and also awaits publication.
    pub joined: bool,
}

impl Machine {
    /// Advance toward the next VI line while a capture is pending. The host
    /// supplies its complete RDRAM write footprint (empty for a texture load)
    /// and preserves its input version. `admit_draw` checks the next draw against
    /// a conservative span of dirty pages that the renderer has yet to see.
    /// Publish both captures if joined and otherwise publish the first one
    /// before running again. An RSP tick refused by the guard remains owed.
    pub fn advance_pending_draw(
        &mut self,
        instruction_budget: u64,
        targets: &[Range<usize>],
        admit_draw: impl FnMut(RdpDrawRegisters, &Range<usize>) -> bool,
    ) -> RdpDrawProgress {
        self.advance_pending_draw_mode::<true>(instruction_budget, targets, admit_draw)
    }

    // Tests also instantiate the ordinary single-clock path.
    fn advance_pending_draw_mode<const PROJECT_IDLE: bool>(
        &mut self,
        instruction_budget: u64,
        targets: &[Range<usize>],
        mut admit_draw: impl FnMut(RdpDrawRegisters, &Range<usize>) -> bool,
    ) -> RdpDrawProgress {
        let Some(vi) = self.vi.as_ref().filter(|_| self.can_extend_pending_draw()) else {
            return RdpDrawProgress::default();
        };
        let line = vi.next_line_tick();
        self.device_deadlines = self.next_device_deadlines();
        self.idle_hint = false;
        let mut window = DrawWindow {
            targets,
            dirty: None,
            admit_draw: &mut admit_draw,
            joined: false,
        };
        let mut retired = 0;
        // The scheduler yields even when a guest never submits another draw.
        const WINDOW_TICKS: u64 = 1024;
        let mut elapsed = 0;
        let mut ordinary_next = false;
        while elapsed < WINDOW_TICKS {
            let Some(next_tick) = self.cpu.time.checked_next() else {
                break;
            };
            if retired + 1 >= instruction_budget
                || next_tick.ticks() >= line.min(self.device_deadlines.next)
            {
                break;
            }
            if PROJECT_IDLE && !std::mem::take(&mut ordinary_next) && self.cpu.delay_slot.is_none()
            {
                let limit = (WINDOW_TICKS - elapsed).min(instruction_budget - retired - 1);
                let (projected, issued, fault) =
                    self.project_draw_idle(limit, line.min(self.device_deadlines.next));
                if projected != 0 {
                    elapsed += projected;
                    retired += issued;
                    if fault {
                        // The guarded loop leaves the failing SP clock owed. Host
                        // publication still occurs before ordinary execution retries it.
                        break;
                    }
                    // A nonlocal COP0 move, BREAK or Count/Compare tick inside
                    // the original limits goes through the ordinary guarded path.
                    ordinary_next = true;
                    continue;
                }
            }
            let mut dirty = None;
            if let Some((address, writes_rdram)) = self.rsp.as_ref().and_then(Rsp::due_dma_beat) {
                let layout = self.rdram_map();
                if !layout.is_identity(self.ram.len()) {
                    break;
                }
                if let Some(beat) = layout.range(address, crate::sp_dma::BEAT_BYTES as usize) {
                    if targets.iter().any(|target| overlaps(target, &beat)) {
                        break;
                    }
                    if writes_rdram {
                        dirty = Some(beat);
                    }
                }
            }
            if !self.advance_cpu_stall() {
                if !self.can_step_with_draw_pending() {
                    break;
                }
                let step = self.step::<false, true>(None).expect("qualified CPU step");
                debug_assert!(matches!(step, super::Step::Retired { .. }));
                retired += 1;
            }
            elapsed += 1;
            if let Some(beat) = dirty {
                let start = beat.start / WRITTEN_PAGE_BYTES * WRITTEN_PAGE_BYTES;
                let end = beat.end.div_ceil(WRITTEN_PAGE_BYTES) * WRITTEN_PAGE_BYTES;
                let dirty = window.dirty.get_or_insert(start..end);
                dirty.start = dirty.start.min(start);
                dirty.end = dirty.end.max(end);
            }
            if self.rsp.as_ref().is_some_and(Rsp::cpu_clock_active)
                && Rsp::cpu_clock_phase(next_tick)
                && let Some((rsp, bus)) = self.rsp_with_dpc()
            {
                match rsp.cpu_clock_tick(&mut DrawDpc {
                    bus,
                    window: &mut window,
                }) {
                    Ok(issued) => self.rsp_blocks.record_tick(issued),
                    Err(_) => break,
                }
                if window.joined {
                    break;
                }
            }
        }
        RdpDrawProgress {
            retired,
            joined: window.joined,
        }
    }

    #[inline(never)]
    fn project_draw_idle(&mut self, limit: u64, deadline: u64) -> (u64, u64, bool) {
        if limit < 3
            || self.devices.is_some()
            || self
                .cpu_stall
                .as_ref()
                .is_some_and(|stall| stall.pending != 0)
            || !self.rsp.as_ref().is_some_and(Rsp::local_clock_ready)
        {
            return (0, 0, false);
        }
        let Some(cop0) = self.cop0.as_ref() else {
            return (0, 0, false);
        };
        let limit = limit.min(
            deadline
                .min(cop0.next_timer_tick(self.cpu.time))
                .saturating_sub(self.cpu.time.ticks())
                .saturating_sub(1),
        );
        let branch = self.cpu.pc;
        if limit < 3
            || !branch.is_kseg0()
            || cop0.tlb_shut_down()
            || cop0.watch_pending.is_some()
            || cop0.interrupt_ready(self.rcp_interrupt_requested())
        {
            return (0, 0, false);
        }

        // Resident CPU lines are independent of the pending renderer
        // write set. The local SP path cannot start DMA or use the DPC.
        let Some(idle) = self.cached_idle_loop(cop0, branch) else {
            return (0, 0, false);
        };
        let (projected, fault) = self.project_idle_rsp_clocks(limit, 0, idle);
        // Only a completed delay slot sets the hint.
        if projected >= 2 {
            self.idle_hint = true;
        }
        (projected, idle.retired(projected), fault.is_some())
    }

    fn can_step_with_draw_pending(&self) -> bool {
        let Some(cop0) = self.cop0.as_ref() else {
            return false;
        };
        if cop0.tlb_shut_down()
            || cop0.watch_pending.is_some()
            || cop0.interrupt_ready(self.rcp_interrupt_requested())
            || !self.cpu.pc.is_kseg0()
            || !self.cpu.pc.0.is_multiple_of(4)
            || cop0.address_mode().0 != OperatingMode::Kernel
        {
            return false;
        }
        let word = Self::cached_kernel_physical(cop0, self.cpu.pc, Access::Fetch)
            .and_then(|physical| self.icache.as_ref()?.read(self.cpu.pc, physical));
        match word.and_then(|word| IntegerOp::lower(word, Some(cop0))) {
            Some(IntegerOp(Action::Write { .. })) => true,
            Some(IntegerOp(Action::MoveCop0 { transfer, .. }))
                if !transfer.write
                    && !transfer.doubleword
                    && matches!(transfer.register, 9 | 12) =>
            {
                // A Count read needing a refill may observe the pending draw.
                transfer.register != 9 || self.count_refill_target().is_none()
            }
            Some(IntegerOp(Action::MoveCop0 { gpr, transfer }))
                if transfer.write && !transfer.doubleword && transfer.register == 12 =>
            {
                let mut after = *cop0;
                after.write_word(12, self.cpu.gpr[gpr], self.cpu.time)
                    && after.address_mode() == cop0.address_mode()
                    && !after.interrupt_ready(self.rcp_interrupt_requested())
            }
            Some(IntegerOp(
                Action::Branch { link: false, .. }
                | Action::DirectJump { .. }
                | Action::RegisterJump { .. },
            )) => self.cpu.delay_slot.is_none(),
            Some(IntegerOp(Action::Load {
                base,
                displacement,
                width,
                ..
            })) => {
                self.data_independent_of_pending_draw(cop0, base, displacement, width, Access::Load)
            }
            Some(IntegerOp(Action::Store {
                base,
                displacement,
                width,
                ..
            })) => self.data_independent_of_pending_draw(
                cop0,
                base,
                displacement,
                width,
                Access::Store,
            ),
            _ => false,
        }
    }

    fn data_independent_of_pending_draw(
        &self,
        cop0: &Cop0,
        base: Operand,
        displacement: i16,
        width: DataWidth,
        access: Access,
    ) -> bool {
        let address = VirtualAddress(
            base.evaluate(&self.cpu.gpr)
                .wrapping_add_signed(i64::from(displacement)),
        );
        let bytes = match width {
            DataWidth::Byte => 1,
            DataWidth::Halfword => 2,
            DataWidth::Word => 4,
            DataWidth::Doubleword => 8,
        };
        if !address.0.is_multiple_of(bytes as u64)
            || cop0.reverse_endian()
            || self.mi_repeat_active()
            || self.mi_upper_active()
        {
            return false;
        }
        if access == Access::Load
            && bytes == 4
            && let Some(physical) = address.kseg1_physical()
        {
            return self.rsp.is_some()
                && Rsp::register_address(physical) == Some(Rsp::SP_STATUS)
                && !cop0.watch_matches(physical, access);
        }
        if !address.is_kseg0() {
            return false;
        }
        let Some(physical) = Self::cached_kernel_physical(cop0, address, access) else {
            return false;
        };
        !cop0.watch_matches(physical, access)
            && self.rdram_range(physical, bytes).is_some()
            && self
                .dcache
                .as_ref()
                .is_some_and(|cache| cache.hit(address, physical).is_some())
    }
}
