// SPDX-License-Identifier: GPL-3.0-or-later

use crate::{
    Access, Machine, PhysicalAddress, RunRequest, VirtualAddress, cpu_stall,
    dcache::DataLine,
    integer_ir::{Action, DataWidth, IntegerEffect, IntegerOp},
};

#[derive(Clone, Copy)]
pub(super) enum Producer {
    Load(usize),
    CachedStore,
}

impl Producer {
    /// Within a guarded line or stream both data operations are cached.
    /// The last store instead needs the live address at the selected PC.
    pub(super) fn internal_wait(self, word: u32) -> u32 {
        match self {
            Self::Load(reg) if cpu_stall::GprRead::Load.interlocks(word, reg) => {
                cpu_stall::READ_INTERLOCK
            }
            Self::CachedStore if cpu_stall::data_transfer(word >> 26).is_some() => {
                cpu_stall::DATA_CACHE_BUSY
            }
            _ => 0,
        }
    }
}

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
    // Entered through the idle path with an idle RSP and no DMA.
    // A call can take us outside the caller, so decline any stop PC.
    pub(super) fn cached_poll_cost(
        &self,
        request: &RunRequest,
        available: u64,
    ) -> Option<(u64, u64)> {
        let start = self.cpu.pc;
        if available < 256
            || request.stop_at.is_some()
            || self.rdp_output_deferred()
            || self.rsp_lead.covers(self.cpu.time)
            || self.cpu_stall.is_some_and(|s| s.count_writeback.is_some())
            || self.mi_repeat_active()
            || !self.cached_kseg0(start)
            || self.cached_kernel_instruction(start)? >> 26 != 0x23
        {
            return None;
        }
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
            // Leave short loops to the existing paths. Require a
            // clean instruction boundary. A final load or
            // store could still owe an interlock to the first instruction.
            if retired <= 24
                || producer.is_some()
                || gpr != self.cpu.gpr
                || lines
                    .slots
                    .iter()
                    .flatten()
                    .any(|line| *line.live != line.copy)
            {
                return None;
            }
            return Some((retired, if self.cpu_stall.is_some() { stalls } else { 0 }));
        }
        None
    }
}
