// SPDX-License-Identifier: GPL-3.0-or-later

//! Runs a bounded part of the ordinary machine between a pending RSP draw or
//! texture load and its publication. Any possible observer leaves the next
//! effect for ordinary execution after publication.

use crate::cop0::{Cop0, OperatingMode};
use crate::dp::{DrawDpc, DrawWindow, RdpDrawRegisters, overlaps};
use crate::hidden_rdram::WRITTEN_PAGE_BYTES;
use crate::integer_ir::{Action, DataWidth, IntegerOp, Operand};
use crate::m1::{Ai, Si};
use crate::ri::RdramMap;
use crate::rsp::Rsp;
use crate::{Access, GuestTime, Machine, VirtualAddress};
use std::ops::Range;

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
        mut admit_draw: impl FnMut(RdpDrawRegisters, &Range<usize>) -> bool,
    ) -> RdpDrawProgress {
        let Some(vi) = self.vi.as_ref().filter(|_| self.can_extend_pending_draw()) else {
            return RdpDrawProgress::default();
        };
        let line = vi.next_line_tick();
        self.device_deadline = self.next_device_deadline();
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
        for _ in 0..WINDOW_TICKS {
            let Some(next_tick) = self.cpu.time.checked_next() else {
                break;
            };
            if retired + 1 >= instruction_budget
                || next_tick.ticks() >= line
                || (next_tick.ticks() >= self.device_deadline
                    && !self.can_read_ai_sample_with_draw_pending(next_tick, targets))
            {
                break;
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
                self.step::<false, true>().expect("qualified CPU step");
                retired += 1;
            }
            if let Some(beat) = dirty {
                let start = beat.start / WRITTEN_PAGE_BYTES * WRITTEN_PAGE_BYTES;
                let end = beat.end.div_ceil(WRITTEN_PAGE_BYTES) * WRITTEN_PAGE_BYTES;
                let dirty = window.dirty.get_or_insert(start..end);
                dirty.start = dirty.start.min(start);
                dirty.end = dirty.end.max(end);
            }
            if self
                .rsp
                .as_ref()
                .is_some_and(|rsp| rsp.cpu_clock_tick_due(next_tick))
                && let Some((rsp, bus)) = self.rsp_with_dpc()
                && (rsp
                    .cpu_clock_tick(&mut DrawDpc {
                        bus,
                        window: &mut window,
                    })
                    .is_err()
                    || window.joined)
            {
                break;
            }
        }
        RdpDrawProgress {
            retired,
            joined: window.joined,
        }
    }

    fn can_read_ai_sample_with_draw_pending(
        &mut self,
        time: GuestTime,
        targets: &[Range<usize>],
    ) -> bool {
        let tick = time.ticks();
        if tick != self.device_deadline
            || self
                .cartridge_si
                .as_ref()
                .and_then(Si::next_due)
                .is_some_and(|due| due <= tick)
            || self
                .pi
                .as_ref()
                .filter(|_| self.cartridge.is_some())
                .and_then(|pi| pi.next_due(self.cartridge_save.as_ref()))
                .is_some_and(|due| due <= tick)
        {
            return false;
        }
        let Some(ai) = self.cartridge_ai.as_mut() else {
            return false;
        };
        if ai.next_due() != Some(tick) {
            return false;
        }
        let Some(address) = ai.nonterminal_sample_address() else {
            return false;
        };
        // The ordinary tick services AI after the CPU, with the RI map at
        // that tick. The sample must see the same bytes after publication.
        let ram_bytes = self.ram.len();
        let layout = self.ri.as_ref().map_or(RdramMap::Linear(ram_bytes), |ri| {
            ri.memory_map(ram_bytes, time)
        });
        layout.is_identity(ram_bytes)
            && layout
                .range(address, Ai::FRAME_BYTES)
                .is_some_and(|read| !targets.iter().any(|target| overlaps(target, &read)))
    }

    fn can_step_with_draw_pending(&self) -> bool {
        let Some(cop0) = self.cop0.as_ref() else {
            return false;
        };
        if cop0.tlb_shut_down()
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
                true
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
                .is_some_and(|cache| cache.miss_stall(address, physical) == 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PhysicalAddress;

    #[test]
    fn a_pending_draw_admits_only_the_sole_nonterminal_disjoint_ai_sample() {
        let mut machine = Machine::new(VirtualAddress(0));
        let layout = RdramMap::Linear(machine.ram.len());
        let mut ai = Ai::cartridge(false);
        assert!(ai.write(8, 1, 0, layout)); // Enable DMA with the reset DAC divider.
        assert!(ai.write(4, 8, 0, layout)); // Two samples, first due at CPU tick 3.
        machine.cartridge_ai = Some(ai);

        let first = GuestTime::from_ticks(3);
        let mut si = Si::cartridge(None);
        assert!(si.write_pif_word(PhysicalAddress(0x1fc0_07c0), 0, GuestTime::from_ticks(1)));
        machine.cartridge_si = Some(si); // SI also completes at tick 3.
        machine.device_deadline = machine.next_device_deadline();
        assert_eq!(machine.device_deadline, first.ticks());
        assert!(!machine.can_read_ai_sample_with_draw_pending(first, &[]));

        machine.cartridge_si = None;
        let before = machine.state_digest();
        assert!(!machine.can_read_ai_sample_with_draw_pending(first, &[3..4]));
        assert!(machine.can_read_ai_sample_with_draw_pending(first, &[4..8]));
        assert!(!machine.can_read_ai_sample_with_draw_pending(GuestTime::from_ticks(4), &[]));
        assert_eq!(machine.state_digest(), before);

        machine.cpu.time = first;
        machine.advance_tick(first, false);
        let final_sample = GuestTime::from_ticks(machine.device_deadline);
        assert!(final_sample > first);
        assert!(!machine.can_read_ai_sample_with_draw_pending(final_sample, &[]));
    }
}
