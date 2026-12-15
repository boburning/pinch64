// SPDX-License-Identifier: GPL-3.0-or-later

use crate::{
    Access, Machine, PhysicalAddress, RunRequest, VirtualAddress, cpu_stall,
    dcache::DataLine,
    integer_ir::{Action, DataWidth, IntegerEffect, IntegerOp},
};

#[derive(Clone, Copy)]
pub(super) enum Producer {
    Load(usize),
    Cop0(usize),
    CachedStore,
    #[cfg(feature = "native-cpu")]
    WordProduct,
}

impl Producer {
    /// Within a guarded line or stream both data operations are cached.
    /// The last store instead needs the live address at the selected PC.
    pub(super) fn internal_wait(self, word: u32) -> u32 {
        match self {
            #[cfg(feature = "native-cpu")]
            Self::WordProduct => cpu_stall::MULTIPLY_WORD,
            Self::Load(reg) if cpu_stall::GprRead::Load.interlocks(word, reg) => {
                cpu_stall::READ_INTERLOCK
            }
            Self::Cop0(reg) if cpu_stall::GprRead::Cop0.interlocks(word, reg) => {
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
        {
            return None;
        }
        let head = self.cached_kernel_instruction(start)?;
        // Start at a cached word load or a direct call.
        if !matches!(head >> 26, 0x23 | 0x03) {
            return None;
        }
        let initial = self.cop0.as_ref()?;
        let mut cop0 = *initial;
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
            let op = IntegerOp::lower(word, Some(&cop0))?;
            if !matches!(
                op.0,
                Action::Write { .. }
                    | Action::DirectJump { .. }
                    | Action::RegisterJump { .. }
                    | Action::Branch { .. }
                    | Action::MoveCop0 { .. }
                    | Action::Load { .. }
                    | Action::Store { .. }
            ) {
                return None;
            }
            let mut next = VirtualAddress(pc.0 + 4);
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
                    likely,
                    link: false,
                    displacement,
                } if slot.is_none() => {
                    if likely && !taken {
                        // An annul costs a clock on the timed CPU and never retires.
                        next = VirtualAddress(pc.0 + 8);
                        stalls += 1;
                    } else {
                        resume = Some(VirtualAddress(if taken {
                            next.0.wrapping_add_signed(4 * i64::from(displacement))
                        } else {
                            pc.0 + 8
                        }));
                    }
                }
                IntegerEffect::MoveCop0 { gpr: reg, transfer }
                    if transfer.register == 12 && !transfer.doubleword =>
                {
                    if transfer.write {
                        let source = gpr[reg];
                        if !cop0.write_word(12, source, self.cpu.time) {
                            return None;
                        }
                        // The caller checked pending interrupts before the loop.
                        // Only narrow that gate or restore it, never expose a
                        // masked source or change translation or decode modes.
                        if cop0.status != initial.status
                            && cop0.status != initial.status & !super::Cop0::IE
                        {
                            return None;
                        }
                        cop0.write_latch = source;
                        stalls += u64::from(cpu_stall::COP0_WRITE);
                    } else if reg != 0 {
                        gpr[reg] = super::sign_extend_word(cop0.status);
                        producer = Some(Producer::Cop0(reg));
                    }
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
            // A store before a call owes no interlock. Require a clean
            // boundary if the final instruction produces any other result.
            if retired <= 24
                || producer.is_some_and(|p| p.internal_wait(head) != 0)
                || cop0.status != initial.status
                || cop0.write_latch != initial.write_latch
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
