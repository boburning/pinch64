// SPDX-License-Identifier: GPL-3.0-or-later

//! Retire CPU instructions between externally visible ticks. The interpreter
//! checks each live instruction and sets issue time before any operation
//! that can observe it. Data transfers can hit a resident line, fill from
//! installed RAM or post a RAM store.
//! With the interrupt gate unchanged and no device or timer due, only
//! Random needs a batched update. Count is derived from guest time.

use super::*;
use crate::GuestTime;

#[cfg(test)]
mod tests;

// On this thread, instructions retired here in runs that start at a
// TLB-mapped PC, and loads and stores served here at mapped addresses.
// Generated tests use them to show that mapped cases reach this path.
// Data line fills served here, for tests that need this path to fill.
#[cfg(test)]
thread_local! {
    pub(super) static MAPPED_RETIRED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    pub(super) static MAPPED_DATA: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    pub(super) static DATA_FILLS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

struct InstructionFill {
    line: crate::icache::InstructionLine,
    row: Option<crate::ri::DisplacedRow>,
}

pub(super) struct Run {
    pub(super) retired: u64,
    pub(super) completed_slot: Result<Option<DelaySlot>, ExecutionExit>,
}

impl Machine {
    /// Model a dispatcher that needs every eligible native entry.
    #[cfg(test)]
    pub(super) fn run_resident<const NATIVE: bool>(
        &mut self,
        request: &RunRequest,
        retired: u64,
    ) -> Option<Run> {
        self.run_resident_until::<NATIVE>(request, retired, |_| false)
    }

    /// Called after checking the request, outstanding debt and interrupts.
    /// Leave the first scheduled observation to ordinary stepping.
    pub(super) fn run_resident_until<const NATIVE: bool>(
        &mut self,
        request: &RunRequest,
        retired: u64,
        mut block_missed: impl FnMut(VirtualAddress) -> bool,
    ) -> Option<Run> {
        if request.stop_at.is_some()
            || self.devices.is_some()
            || self.mi_repeat_active()
            || self.mi_upper_active()
            || self
                .cpu_stall
                .is_none_or(|s| s.invalidated_fetch || s.count_writeback.is_some())
        {
            return None;
        }
        let now = self.cpu.time;
        let leading = self.rsp_lead.ahead_of(now);
        if self
            .rsp
            .as_ref()
            .is_some_and(|rsp| rsp.dma_active() || (!leading && !rsp.cpu_clock_idle()))
        {
            return None;
        }
        let cop0 = self.cop0.as_ref()?;
        if cop0.operating_mode() != OperatingMode::Kernel || !cop0.cached_kseg0() {
            return None;
        }
        let mut deadline = self.device_deadlines.next.min(cop0.next_timer_tick(now));
        if let Some(event) = request.event_at {
            deadline = deadline.min(event.ticks());
        }
        // Guard elapsed ticks, including stalls. The last tick of a lead
        // is already clocked. A device's deadline is still due.
        let mut room = deadline.saturating_sub(now.ticks() + 1);
        if leading {
            room = room.min(self.rsp_lead.through() - now.ticks());
        }
        if room < 2 {
            return None;
        }

        let budget = request.instruction_budget - retired;
        #[cfg(test)]
        let start = self.cpu.pc;
        let mut count = 0;
        let mut elapsed = 0;
        let mut completed_slot = Ok(None);
        // The line and RDRAM row that the latest fill replaced. Only the
        // filled copy of the word's work below can return them.
        let mut displaced = None;
        while count < budget && elapsed < room {
            let pc = self.cpu.pc;
            if !pc.0.is_multiple_of(4) {
                break;
            }
            let Some(physical) = self.resident_physical(pc, Access::Fetch) else {
                break;
            };
            // The word's work, in two copies. The hit copy carries no fill
            // state. One shared copy with a runtime flag cost about 7% more
            // host instructions on an all-hit loop. rustfmt leaves macro
            // bodies alone, so keep this one wrapped by hand.
            macro_rules! resident_word {
                ($line:expr, $filled:expr) => {{
                    let mut word = InstructionCache::instruction($line, physical);
                    self.stall_accrued = if $filled {
                        cpu_stall::INSTRUCTION_LINE_FILL
                    } else {
                        0
                    };
                    let mut slot = self.cpu.delay_slot;
                    self.cpu.time = GuestTime::from_ticks(now.ticks() + elapsed);
                    let writeback = self.cpu_stall.expect("timed CPU").count_writeback;
                    // The step path holds MFC0 Count after its own fill until the
                    // refill target is known. Leave that word to stepping.
                    if $filled && word & 0xffe0_ffff == 0x4000_4800 {
                        self.restore_instruction_fill(pc, displaced.take());
                        break;
                    }
                    let alu = register_alu(&mut self.cpu.gpr, word, true);
                    let group = alu && slot.is_none() && writeback.is_none() && !$filled;
                    let (pc, physical, alu) = if group {
                        // Only the first issue can consume a prior COP1 result. No
                        // operation in this group can create a new one or owe a wait.
                        self.cpu_stall.as_mut().expect("timed CPU").retire(word, 0);

                        // A live I-cache line cannot cross a translation boundary.
                        // Check the next line afresh, even for sequential code.
                        let offset = physical.0 as usize & (LINE_BYTES - 1);
                        let words = ((LINE_BYTES - offset) / 4) as u64;
                        let limit = words.min(budget - count).min(room - elapsed);
                        let mut n = 1;
                        while n < limit {
                            let address = PhysicalAddress(physical.0 + 4 * n as u32);
                            word = InstructionCache::instruction($line, address);
                            if !register_alu(&mut self.cpu.gpr, word, true) {
                                break;
                            }
                            n += 1;
                        }
                        self.cpu.pc = VirtualAddress(pc.0.wrapping_add(4 * n));
                        count += n;
                        elapsed += n;
                        if n == limit {
                            continue;
                        }

                        // The word that ended the register run already fits within
                        // both limits. No prefix issue changes the line or mapping.
                        // Give this word its own PC and issue time before dispatch.
                        self.cpu.time = GuestTime::from_ticks(now.ticks() + elapsed);
                        (self.cpu.pc, PhysicalAddress(physical.0 + 4 * n as u32), false)
                    } else {
                        (pc, physical, alu)
                    };
                    let op = word >> 26;

                    // A declined word returns any line it filled before stepping.
                    macro_rules! decline {
                        () => {{
                            if $filled {
                                self.restore_instruction_fill(pc, displaced.take());
                            }
                            break;
                        }};
                    }
                    let flow = match op {
                        // The operands were read before the deferred write. Finish
                        // with the usual writeback and delay-slot ordering below.
                        _ if alu => InstructionFlow::Sequential,
                        0x20..=0x29 | 0x2b | 0x31 | 0x35 | 0x37 | 0x39 | 0x3d | 0x3f => {
                            // Only the current interlock can use this word. An
                            // I-cache line cannot cross a translation boundary.
                            // A slot needs the actual resume PC instead of PC + 4.
                            let next = (slot.is_none()
                                && physical.0 as usize & (LINE_BYTES - 1) < LINE_BYTES - 4)
                                .then(|| {
                                    let address = PhysicalAddress(physical.0 + 4);
                                    InstructionCache::instruction($line, address)
                                });
                            // Specialize LW, LBU, SB and SW so their access, width
                            // and register bank are known through the hit path.
                            let transfer = match op {
                                0x23 => self.resident_transfer::<0x23>(word, next),
                                0x24 => self.resident_transfer::<0x24>(word, next),
                                0x28 => self.resident_transfer::<0x28>(word, next),
                                0x2b => self.resident_transfer::<0x2b>(word, next),
                                _ => self.resident_transfer::<0>(word, next),
                            };
                            if transfer.is_none() {
                                decline!();
                            }
                            InstructionFlow::Sequential
                        }
                        // BEQ, BNE and their likely forms on an I-cache hit.
                        // Read both operands before any deferred Count writeback.
                        4 | 5 | 0x14 | 0x15 if !$filled && slot.is_none() => {
                            let rs = ((word >> 21) & 31) as usize;
                            let rt = ((word >> 16) & 31) as usize;
                            let equal = self.cpu.gpr[rs] == self.cpu.gpr[rt];
                            let taken = equal == (op & 1 == 0);
                            let likely = op & 0x10 != 0;
                            // Only a live slot on this line can share the fetch.
                            // Keep both issues strictly before the deadline.
                            let next = ((taken || !likely)
                                && writeback.is_none()
                                && budget - count >= 2
                                && room - elapsed >= 2
                                && physical.0 as usize & (LINE_BYTES - 1) < LINE_BYTES - 4)
                                .then(|| {
                                    let address = PhysicalAddress(physical.0 + 4);
                                    InstructionCache::instruction($line, address)
                                });
                            let Ok(flow) = self.conditional_branch(
                                taken,
                                likely,
                                i64::from(word as i16),
                                ExecutionExit::UnsupportedInstruction { word },
                            ) else {
                                decline!();
                            };
                            if let (Some(next), InstructionFlow::Delayed(delayed)) = (next, &flow) {
                                // Retire the branch before its slot. A delayed
                                // branch on a hit cannot owe a wait.
                                slot = Some(*delayed);
                                self.finish_instruction(word, flow, None, false)
                                    .expect("a delayed branch cannot fault");
                                count += 1;
                                elapsed += 1;
                                if !register_alu(&mut self.cpu.gpr, next, true) {
                                    // Retry just the slot at its own PC and clock.
                                    continue;
                                }
                                self.cpu.time = GuestTime::from_ticks(now.ticks() + elapsed);
                                word = next;
                                InstructionFlow::Sequential
                            } else {
                                flow
                            }
                        }
                        // CACHE Index Writeback Invalidate D, as in a whole-cache
                        // writeback loop. Only a KSEG0 operand whose dirty victim
                        // stays in installed linear RAM is taken here.
                        0x2f if (word >> 16) & 31 == 1 => {
                            if !self.resident_index_write_back(word) {
                                decline!();
                            }
                            InstructionFlow::Sequential
                        }
                        // Register operations, branches and traps. Restrict COP0
                        // to MFC0 Count and Status. No continuing issue can read
                        // Random, change the interrupt gate or move a deadline.
                        0..=0x11 | 0x14..=0x19 => {
                            if op == 0x10 {
                                match word & 0xffe0_ffff {
                                    0x4000_4800 if self.count_refill_target().is_none() => {}
                                    0x4000_6000 => {}
                                    _ => decline!(),
                                }
                            }
                            // Leave a branch in a delay slot to ordinary stepping.
                            if slot.is_some()
                                && (matches!(op, 1..=7 | 0x14..=0x17)
                                    || op == 0 && matches!(word & 63, 8 | 9)
                                    || op == 0x11 && (word >> 21) & 31 == 8)
                            {
                                decline!();
                            }
                            // Only S and D arithmetic can use an exact shortcut.
                            // Keep transfers on their existing decode path.
                            if word & 0xffc0_0000 == 0x4600_0000
                                && let Some(cop0) =
                                    self.cop0.as_ref().filter(|cop0| cop0.cop1_usable())
                                && let Some(result) =
                                    self.cop1.resident_arithmetic(word, cop0.full_fpr_width())
                            {
                                self.finish_computation(result)
                            } else {
                                let Ok(flow) = self.execute_remaining(word) else {
                                    decline!();
                                };
                                flow
                            }
                        }
                        _ => decline!(),
                    };
                    if let Err(exit) = self.finish_instruction(word, flow, writeback, false) {
                        // The exception is already delivered. Never reissue a
                        // faulting computation or count its instruction.
                        completed_slot = Err(exit);
                        break;
                    }
                    count += 1;
                    elapsed += 1;
                    // Give native loops first choice of a backedge. Reference
                    // execution returns for idle and store-loop probes instead.
                    if let Some(slot) = slot
                        && (NATIVE && slot.resume_pc.0 < slot.branch_pc.0
                            || !NATIVE
                                && (self.idle_hint
                                    || self.store_loop_path(slot, word).is_some()))
                    {
                        completed_slot = Ok(Some(slot));
                        break;
                    }
                    let stall = self.cpu_stall.as_mut().expect("timed CPU");
                    let wait = u64::from(stall.pending);
                    // Dispatch probes a block after a slot or a longer wait.
                    // Record a miss here only if nothing else has priority and
                    // there is room to re-enter after the complete wait. A lone
                    // stall tick after a slot still goes through advance_tick.
                    if NATIVE
                        && (slot.is_some() || wait >= 2)
                        && (self.idle_hint
                            || self.cpu.delay_slot.is_some()
                            || stall.count_writeback.is_some()
                            || count == budget
                            || wait == 1
                            || room - elapsed < wait + 2
                            || !block_missed(self.cpu.pc))
                    {
                        completed_slot = Ok(slot);
                        break;
                    }
                    // If a cut can split a wait, leave the entire debt pending.
                    if count == budget || wait >= room - elapsed {
                        break;
                    }
                    elapsed += wait;
                    stall.pending = 0;
                }};
            }
            let Some(line) = self
                .icache
                .as_ref()
                .and_then(|cache| cache.line_bytes(pc, physical))
            else {
                // A miss fills here as a step would, and the word then owes
                // the same fill clocks. A word that declines to run here
                // returns the line and RDRAM row, so its ordinary step
                // misses and fills again.
                if !self.resident_instruction_fill(pc, physical, &mut displaced) {
                    break;
                }
                let line = self
                    .icache
                    .as_ref()
                    .and_then(|cache| cache.line_bytes(pc, physical))
                    .expect("filled line");
                resident_word!(line, true);
                continue;
            };
            resident_word!(line, false);
        }
        if count == 0 && completed_slot.is_ok() {
            return None;
        }
        self.cop0
            .as_mut()
            .expect("kernel profile")
            .advance_without_timer(now, count);
        self.cpu.time = GuestTime::from_ticks(now.ticks() + elapsed);
        self.stall_ticks_skipped += elapsed - count;
        debug_assert!(!self.any_device_due(self.cpu.time));
        #[cfg(test)]
        if !start.is_kseg0() {
            MAPPED_RETIRED.with(|retired| retired.set(retired.get() + count));
        }
        Some(Run {
            retired: count,
            completed_slot,
        })
    }

    /// Kernel mode and KSEG0 caching are fixed throughout a run. Also
    /// admit a low 32-bit user address when the TLB selects cached memory.
    /// The remembered lookup still checks the current ASID, permissions
    /// and page. Leave every translation fault to ordinary stepping.
    #[inline(always)]
    fn resident_physical(
        &mut self,
        address: VirtualAddress,
        access: Access,
    ) -> Option<PhysicalAddress> {
        if address.is_kseg0() {
            return address.direct_physical(true);
        }
        let cop0 = self.cop0.as_mut()?;
        if address.0 >= 0x8000_0000 || cop0.error_level() || cop0.address_mode().1 {
            return None;
        }
        match cop0.tlb.translate_cached(address, access) {
            Translation::Mapped(mapped) if mapped.cached => Some(mapped.physical),
            _ => None,
        }
    }

    /// Fill an instruction line from installed, linear RAM as the ordinary
    /// fetch would: same RDRAM row release and fill clocks. Leave other
    /// sources, deferred RDP output and code observers to stepping.
    /// Run entry already excludes the MI repeat mode that the ordinary
    /// line range refuses, and kernel mode never reverses byte lanes.
    /// Only a successful fill, which returns true, sets `displaced`.
    #[cold]
    #[inline(never)]
    fn resident_instruction_fill(
        &mut self,
        address: VirtualAddress,
        physical: PhysicalAddress,
        displaced: &mut Option<InstructionFill>,
    ) -> bool {
        debug_assert!(!self.mi_repeat_active());
        if self.code_observer.is_some()
            || self.rdp_output_deferred()
            || !self.rdram_map().is_identity(self.ram.len())
        {
            return false;
        }
        let start = physical.0 as usize & !(LINE_BYTES - 1);
        let Some(data) = start
            .checked_add(LINE_BYTES)
            .and_then(|end| self.ram.get(start..end))
            .and_then(|bytes| <[u8; LINE_BYTES]>::try_from(bytes).ok())
        else {
            return false;
        };
        let row = self.ri.as_mut().and_then(|ri| ri.forget_read_row(start));
        let line = self
            .icache
            .get_or_insert_with(Box::default)
            .fill(address, physical, data);
        *displaced = Some(InstructionFill { line, row });
        true
    }

    #[cold]
    fn restore_instruction_fill(&mut self, address: VirtualAddress, fill: Option<InstructionFill>) {
        let Some(InstructionFill { line, row }) = fill else {
            return;
        };
        self.icache
            .as_mut()
            .expect("cache filled here")
            .restore_line(address, line);
        if let Some(row) = row {
            self.ri.as_mut().expect("RI at fill").restore_read_row(row);
        }
    }

    /// Keep ordinary fill service out of the hit path. Both the requested
    /// line and any dirty writeback must fall in installed, linear RAM.
    /// A colliding instruction fill can then complete before writeback,
    /// with no remaining transfer that could fail after changing state.
    #[inline(never)]
    fn resident_fill(
        &mut self,
        address: VirtualAddress,
        physical: PhysicalAddress,
        access: Access,
    ) -> Option<&mut DataLine> {
        let layout = self.rdram_map();
        if !address.is_kseg0() || !layout.is_identity(self.ram.len()) {
            return None;
        }
        let line = PhysicalAddress(physical.0 & !(crate::dcache::LINE_BYTES as u32 - 1));
        let victim = self.dcache.as_ref()?.victim(address, line);
        // Stepping would stop to publish RDP output that the line or the
        // victim's writeback could observe or change. Check first: the
        // ordinary fill below would make that output pending, and its
        // error is dropped here.
        if victim.is_some_and(|victim| victim.0 as usize >= self.ram.len())
            || Self::data_fill_awaits_rdp(self.dp.as_ref(), layout, line, victim)
        {
            return None;
        }
        #[cfg(test)]
        DATA_FILLS.with(|fills| fills.set(fills.get() + 1));
        self.cached_data_line(address, physical, access).ok()
    }

    /// Apply a dirty fill's preconditions, but refuse any deferred RDP
    /// output, and require an identity RDRAM map that answers the victim's
    /// writeback. The ordinary operation then owes its usual stall clocks.
    #[inline(never)]
    fn resident_index_write_back(&mut self, word: u32) -> bool {
        let base = self.cpu.gpr[(word as usize >> 21) & 31];
        let address = VirtualAddress(base.wrapping_add_signed(i64::from(word as i16)));
        if !address.is_kseg0()
            || self.rdp_output_deferred()
            || !self.rdram_map().is_identity(self.ram.len())
            || self.dcache.as_ref().is_some_and(|cache| {
                cache
                    .dirty_at_index(address)
                    .is_some_and(|victim| victim.0 as usize >= self.ram.len())
            })
        {
            return false;
        }
        let unsupported = ExecutionExit::UnsupportedInstruction { word };
        self.execute_cache(address, 1, unsupported).is_ok()
    }

    /// Kernel transfers never reverse lanes. LWL and LWR check the
    /// original address at byte width before selecting lanes. The
    /// live index and tag decide a hit even if chip selection has changed.
    /// A store bypassing the cache needs the current chip selection.
    /// OP zero selects the shared decoder for the other transfers.
    fn resident_transfer<const OP: u32>(&mut self, word: u32, mut next: Option<u32>) -> Option<()> {
        let opcode = if OP == 0 { word >> 26 } else { OP };
        debug_assert_eq!(opcode, word >> 26);
        let (access, width) = cpu_stall::data_transfer(opcode)?;
        let base = self.cpu.gpr[(word as usize >> 21) & 31];
        let address = VirtualAddress(base.wrapping_add_signed(i64::from(word as i16)));
        if !address.0.is_multiple_of(width) {
            return None;
        }
        let Some(physical) = self.resident_physical(address, access) else {
            // No load, COP1 access, register write or unanswered transfer.
            // Leave deferred RDP output and watches to ordinary stepping.
            if !matches!(opcode, 0x28 | 0x29 | 0x2b | 0x3f) || self.rdp_output_deferred() {
                return None;
            }
            let physical = address.kseg1_physical()?;
            if self.cop0.as_ref()?.watch_matches(physical, Access::Store) {
                return None;
            }
            let range = self.rdram_range(physical, width as usize)?;
            let bytes = self.cpu.gpr[(word as usize >> 16) & 31].to_be_bytes();
            // The only fallible step is a possible instruction fill,
            // before any bytes or store-buffer entries change.
            return self
                .post_ram_store(address, physical, range, &bytes[8 - width as usize..])
                .ok();
        };
        let cop0 = self.cop0.as_ref()?;
        let fp = Cop1MemoryOp::decode(opcode);
        if physical.0 as usize >= self.ram.len()
            || cop0.watch_matches(physical, access)
            || fp.is_some() && !cop0.cop1_usable()
        {
            return None;
        }
        // Capture the source before a fill borrows the whole machine.
        let full = cop0.full_fpr_width();
        let rt = (word as usize >> 16) & 31;
        let prior = self.cpu.gpr[rt];
        let store = if access == Access::Store {
            let value = match fp {
                Some(Cop1MemoryOp::StoreWord) => u64::from(self.cop1.read_word(rt, full)),
                Some(Cop1MemoryOp::StoreDoubleword) => self.cop1.read_doubleword(rt, full),
                _ => prior,
            };
            Some(value.to_be_bytes())
        } else {
            None
        };
        let line = match self.dcache.as_mut()?.hit_mut(address, physical) {
            Some(line) => line,
            None => {
                // Fill service may change instruction visibility. Inspect
                // the live cache after service on this path.
                next = None;
                self.resident_fill(address, physical, access)?
            }
        };
        if let Some(bytes) = store {
            line.write(physical, &bytes[8 - width as usize..]);
            if let Some(next) = next {
                if self.cached_transfer_target(next).is_some() {
                    self.charge_stall(cpu_stall::DATA_CACHE_BUSY);
                }
            } else {
                self.charge_store_interlock();
            }
        } else {
            // A COP1 load writes the selected FPR lane. Only a GPR
            // load can interlock with an integer consumer.
            let value = match opcode {
                0x20 => line.read::<1>(physical)[0] as i8 as i64 as u64,
                0x21 => i16::from_be_bytes(line.read(physical)) as i64 as u64,
                0x22 | 0x26 => Self::cached_merge_word(line, physical, opcode == 0x22, prior),
                0x23 => sign_extend_word(u32::from_be_bytes(line.read(physical))),
                0x24 => u64::from(line.read::<1>(physical)[0]),
                0x25 => u64::from(u16::from_be_bytes(line.read(physical))),
                0x27 | 0x31 => u64::from(u32::from_be_bytes(line.read(physical))),
                0x35 | 0x37 => u64::from_be_bytes(line.read(physical)),
                _ => unreachable!("decoded scalar load"),
            };
            match fp {
                Some(Cop1MemoryOp::LoadWord) => self.finish_lwc1(rt, full, value as u32, true),
                Some(Cop1MemoryOp::LoadDoubleword) => self.cop1.write_doubleword(rt, full, value),
                _ => {
                    if let Some(next) = next {
                        if cpu_stall::GprRead::Load.interlocks(next, rt) {
                            self.charge_stall(cpu_stall::READ_INTERLOCK);
                        }
                    } else {
                        self.charge_load_interlock(rt);
                    }
                    self.write_register(rt, value);
                }
            }
        }
        #[cfg(test)]
        if address.0 < 0x8000_0000 {
            MAPPED_DATA.with(|count| count.set(count.get() + 1));
        }
        Some(())
    }
}
