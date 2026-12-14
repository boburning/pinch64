// SPDX-License-Identifier: GPL-3.0-or-later

use super::{Action, DataWidth, IntegerOp, Producer};
use crate::{
    Access, GuestTime, Machine, PhysicalAddress, RunRequest, VirtualAddress, dcache::DataLine,
    integer_ir::IntegerEffect,
};

// Shadow only the resident lines touched by a poll. Reused stack slots can
// change between calls even when the final dirty line is byte-for-byte equal.
struct Shadow<'a> {
    base: PhysicalAddress,
    live: &'a DataLine,
    copy: DataLine,
}

#[derive(Default)]
struct Lines<'a> {
    slots: [Option<Shadow<'a>>; 16],
}

impl<'a> Lines<'a> {
    fn line(
        &mut self,
        machine: &'a Machine,
        address: VirtualAddress,
        access: Access,
        width: u64,
    ) -> Option<(&mut DataLine, PhysicalAddress)> {
        if !address.is_kseg0() || !address.0.is_multiple_of(width) {
            return None;
        }
        let physical = address.direct_physical(true)?;
        if physical.0 as usize >= machine.ram.len()
            || machine.cop0.as_ref()?.watch_matches(physical, access)
        {
            return None;
        }
        // Only direct KSEG0 is admitted, so each physical line has one
        // virtual index. A conflicting tag cannot also hit the live cache.
        let key = PhysicalAddress(physical.0 & !(crate::dcache::LINE_BYTES as u32 - 1));
        for slot in &mut self.slots {
            if slot.is_none() {
                let line = machine.dcache.as_ref()?.hit(address, physical)?;
                *slot = Some(Shadow {
                    base: key,
                    live: line,
                    copy: *line,
                });
            }
            let shadow = slot.as_mut()?;
            if shadow.base == key {
                return Some((&mut shadow.copy, physical));
            }
        }
        None
    }
}

impl Machine {
    // Called after the ordinary native observation guards. Prove one
    // complete repetition without executing any guest effects on a miss.
    pub(super) fn skip_cached_poll(
        &mut self,
        request: &RunRequest,
        caller_len: u64,
        available: u64,
    ) -> Option<u64> {
        let start = self.cpu.pc;
        // Bound the cost of a failed probe. Look only for word polls
        // with enough time for several passes. Calls may leave the
        // caller range, so decline any stop PC.
        if caller_len > 128
            || available < 256
            || request.stop_at.is_some()
            || self.cpu.delay_slot.is_some()
            || self.mi_repeat_active()
            || !self.cached_kseg0(start)
            || self.cached_kernel_instruction(start)? >> 26 != 0x23
        {
            return None;
        }
        let (retired, stalls) = self.cached_poll_cost()?;
        let stalls = if self.cpu_stall.is_some() { stalls } else { 0 };
        // Available is bounded by both ticks and retirements. Reserve a
        // final retirement for step, even on an untimed machine.
        let repeats = (available - 1) / (retired + stalls);
        if repeats == 0 {
            return None;
        }
        let count = repeats * retired;
        let elapsed_stalls = repeats * stalls;
        let now = self.cpu.time;
        // Count follows elapsed time. Random advances only on retirement.
        self.cop0.as_mut()?.advance_without_timer(now, count);
        self.cpu.time = GuestTime::from_ticks(now.ticks() + count + elapsed_stalls);
        self.finish_idle_video();
        if let Some(stall) = &mut self.cpu_stall {
            stall.cop1_result = None;
        }
        self.stall_accrued = 0;
        // As for other idle skips, no generated instructions ran.
        self.idle_ticks_skipped += count;
        self.stall_ticks_skipped += elapsed_stalls;
        Some(count)
    }

    fn cached_poll_cost(&self) -> Option<(u64, u64)> {
        let start = self.cpu.pc;
        let mut gpr = self.cpu.gpr;
        let mut lines = Lines::default();
        let mut pc = start;
        let mut resume = None;
        let mut producer: Option<Producer> = None;
        let mut stalls = 0u64;
        for retired in 1..=128u64 {
            if !pc.is_kseg0() {
                return None;
            }
            let word = self.cached_kernel_instruction(pc)?;
            if let Some(previous) = producer.take() {
                stalls += u64::from(previous.internal_wait(word));
            }
            let op = IntegerOp::lower(word, self.cop0.as_ref())?;
            if !matches!(
                op.0,
                Action::Write { .. }
                    | Action::DirectJump { .. }
                    | Action::RegisterJump { .. }
                    | Action::Branch { .. }
                    | Action::Load { .. }
                    | Action::Store { .. }
            ) {
                return None;
            }
            let next = VirtualAddress(pc.0 + 4);
            let slot = resume.take();
            match op.execute(&mut gpr, pc) {
                IntegerEffect::Sequential => {}
                IntegerEffect::Jump { target, link } if slot.is_none() => {
                    if let Some(reg) = link.filter(|&r| r != 0) {
                        gpr[reg] = pc.0 + 8;
                    }
                    resume = Some(target);
                }
                IntegerEffect::Branch {
                    taken,
                    likely: false,
                    link: false,
                    displacement,
                } if slot.is_none() => {
                    resume = Some(VirtualAddress(if taken {
                        next.0.wrapping_add_signed(4 * i64::from(displacement))
                    } else {
                        pc.0 + 8
                    }));
                }
                IntegerEffect::Load {
                    address,
                    output,
                    width,
                    unsigned,
                } if output != 0 => {
                    let size = match (&width, unsigned) {
                        (DataWidth::Halfword, true) => 2,
                        (DataWidth::Word, false) => 4,
                        (DataWidth::Doubleword, _) => 8,
                        _ => return None,
                    };
                    let (line, physical) = lines.line(self, address, Access::Load, size)?;
                    gpr[output] = match width {
                        DataWidth::Halfword => u64::from(u16::from_be_bytes(line.read(physical))),
                        DataWidth::Word => i32::from_be_bytes(line.read(physical)) as i64 as u64,
                        DataWidth::Doubleword => u64::from_be_bytes(line.read(physical)),
                        _ => return None,
                    };
                    producer = Some(Producer::Load(output));
                }
                IntegerEffect::Store {
                    address,
                    value,
                    width,
                } => {
                    let size = match width {
                        DataWidth::Word => 4,
                        DataWidth::Doubleword => 8,
                        _ => return None,
                    };
                    let (line, physical) = lines.line(self, address, Access::Store, size)?;
                    line.write(physical, &value.to_be_bytes()[8 - size as usize..]);
                    producer = Some(Producer::CachedStore);
                }
                _ => return None,
            }
            pc = slot.unwrap_or(next);
            if pc != start || resume.is_some() {
                continue;
            }
            // Require a clean instruction boundary. A final load or
            // store could still owe an interlock to the first instruction.
            if producer.is_some()
                || gpr != self.cpu.gpr
                || lines
                    .slots
                    .iter()
                    .flatten()
                    .any(|line| *line.live != line.copy)
            {
                return None;
            }
            return Some((retired, stalls));
        }
        None
    }
}
