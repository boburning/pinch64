// SPDX-License-Identifier: GPL-3.0-or-later

//! A taken self-branch whose delay slot has no visible effect other than
//! timing, or only counts in a register. Recheck both instructions and all
//! live operands at each entry.

use super::{IDLE_BRANCH, sign_extend_word};
use crate::cop0::{Cop0, OperatingMode};
use crate::{Access, DelaySlot, Machine, VirtualAddress, cpu_stall};

#[derive(Clone, Copy)]
pub(super) struct IdleLoop {
    branch: VirtualAddress,
    interlocked: bool,
    count: Option<Counter>,
}

/// ADDIU or DADDIU of a register to itself in the delay slot. Neither
/// traps, and nothing outside the CPU reads a GPR.
#[derive(Clone, Copy)]
struct Counter {
    register: usize,
    step: u64,
    doubleword: bool,
}

impl Counter {
    fn decode(slot: u32) -> Option<Self> {
        counts_itself(slot).then(|| Self {
            register: ((slot >> 16) & 31) as usize,
            step: i64::from(slot as i16) as u64,
            doubleword: slot >> 26 == 0x19,
        })
    }

    /// Apply `slots` executions at once.
    fn apply(self, value: u64, slots: u64) -> u64 {
        let total = value.wrapping_add(self.step.wrapping_mul(slots));
        if self.doubleword {
            total
        } else {
            sign_extend_word(total as u32)
        }
    }
}

impl IdleLoop {
    pub(super) fn nop(branch: VirtualAddress) -> Self {
        Self {
            branch,
            interlocked: false,
            count: None,
        }
    }

    /// Delay slots completed between two clocks of a window that starts
    /// at the branch, applied to a counting slot's register.
    pub(super) fn retire_slots(self, machine: &mut Machine, from: u64, to: u64) {
        if let Some(count) = self.count {
            debug_assert!(!self.interlocked && from <= to);
            let slots = to / 2 - from / 2;
            // Until a slot retires, the register keeps all 64 bits.
            if slots == 0 {
                return;
            }
            let register = &mut machine.cpu.gpr[count.register];
            *register = count.apply(*register, slots);
        }
    }

    // Branch, delay slot, then (only for LW) a clock without a retirement.
    pub(super) fn period(self) -> u64 {
        const { assert!(cpu_stall::READ_INTERLOCK == 1) };
        if self.interlocked { 3 } else { 2 }
    }

    pub(super) fn retired(self, elapsed: u64) -> u64 {
        if self.interlocked {
            elapsed - elapsed / 3
        } else {
            elapsed
        }
    }

    /// Also used on a single external RSP tick. Return whether that clock
    /// advances COP0 Random. A stop after LW must carry its interlock.
    pub(super) fn set_phase(self, machine: &mut Machine, elapsed: u64) -> bool {
        let phase = elapsed % self.period();
        let in_slot = phase == 1;
        machine.stall_accrued = u32::from(self.interlocked && !in_slot);
        machine.cpu.pc = if in_slot {
            VirtualAddress(self.branch.0.wrapping_add(4))
        } else {
            self.branch
        };
        machine.cpu.delay_slot = in_slot.then_some(DelaySlot {
            branch_pc: self.branch,
            resume_pc: self.branch,
        });
        if self.interlocked {
            machine.cpu_stall.as_mut().expect("timed load").pending = u32::from(phase == 2);
            phase != 0
        } else {
            true
        }
    }

    /// Local RSP prefixes can start or end on any clock of the pair.
    pub(super) fn advance(self, machine: &mut Machine, elapsed: u64, ticks: u64) {
        let retired = self.advance_cpu(machine, elapsed, ticks);
        machine.stall_ticks_skipped += ticks - retired;
    }

    /// Commit the CPU phase even when SP DMA serviced every clock.
    pub(super) fn advance_cpu(self, machine: &mut Machine, elapsed: u64, ticks: u64) -> u64 {
        let now = machine.cpu.time;
        let retired = self.retired(elapsed + ticks) - self.retired(elapsed);
        self.retire_slots(machine, elapsed, elapsed + ticks);
        machine
            .cop0
            .as_mut()
            .expect("cached idle requires COP0")
            .advance_without_timer(now, retired);
        machine.cpu.time = crate::GuestTime::from_ticks(now.ticks() + ticks);
        self.set_phase(machine, elapsed + ticks);
        retired
    }
}

/// ADDIU or DADDIU that adds to its own nonzero register.
pub(super) fn counts_itself(word: u32) -> bool {
    let register = (word >> 16) & 31;
    matches!(word >> 26, 0x09 | 0x19) && (word >> 21) & 31 == register && register != 0
}

/// A `J` whose target is its own address. The target keeps the upper
/// bits of the slot's PC, so a jump in a region's last word leaves it.
pub(super) fn is_self_jump(word: u32, pc: VirtualAddress) -> bool {
    word >> 26 == 2 && crate::integer_ir::direct_jump_target(pc, word & 0x03ff_ffff) == pc
}

impl Machine {
    /// RSP DMA and renderer writes can change backing memory without
    /// changing a resident instruction or data line.
    pub(super) fn cached_idle_loop(&self, cop0: &Cop0, pc: VirtualAddress) -> Option<IdleLoop> {
        if cop0.address_mode().0 != OperatingMode::Kernel || !pc.0.is_multiple_of(4) {
            return None;
        }
        debug_assert!(!cop0.reverse_endian());
        let icache = self.icache.as_ref()?;
        let word = |address: VirtualAddress| {
            let physical = Self::cached_kernel_physical(cop0, address, Access::Fetch)?;
            icache.read(address, physical)
        };
        let branch = word(pc)?;
        let unconditional = is_self_jump(branch, pc) || branch == IDLE_BRANCH;
        if !unconditional && branch as u16 != 0xffff {
            return None;
        }
        let slot = word(VirtualAddress(pc.0.wrapping_add(4)))?;
        if unconditional {
            if slot == 0 {
                return Some(IdleLoop::nop(pc));
            }
            return Counter::decode(slot).map(|count| IdleLoop {
                count: Some(count),
                ..IdleLoop::nop(pc)
            });
        }
        // BEQ(L) or BNE(L) with LW feeding the next branch. The loaded
        // value must already equal the entire destination register, so
        // neither the condition nor the effective address can change.
        let stall = self.cpu_stall?;
        // Keep the pending draw's memory guard even when the ordinary
        // cached load would be legal after publication during MI Upper.
        if stall.invalidated_fetch
            || stall.count_writeback.is_some()
            || slot >> 26 != 0x23
            || self.mi_repeat_active()
            || self.mi_upper_active()
        {
            return None;
        }
        let reg = |word: u32, shift: u32| self.cpu.gpr[((word >> shift) & 31) as usize];
        let equal = reg(branch, 21) == reg(branch, 16);
        let taken = match branch >> 26 {
            4 | 0x14 => equal,
            5 | 0x15 => !equal,
            _ => false,
        };
        let rt = ((slot >> 16) & 31) as usize;
        if !taken || !cpu_stall::GprRead::Load.interlocks(branch, rt) {
            return None;
        }
        let address = VirtualAddress(reg(slot, 21).wrapping_add_signed(i64::from(slot as i16)));
        if !address.is_kseg0() || !address.0.is_multiple_of(4) {
            return None;
        }
        let physical = Self::cached_kernel_physical(cop0, address, Access::Load)?;
        if cop0.watch_matches(physical, Access::Load) {
            return None;
        }
        self.rdram_range(physical, 4)?;
        let line = self.dcache.as_ref()?.hit(address, physical)?;
        let value = sign_extend_word(u32::from_be_bytes(line.read(physical)));
        (value == self.cpu.gpr[rt]).then_some(IdleLoop {
            branch: pc,
            interlocked: true,
            count: None,
        })
    }
}
