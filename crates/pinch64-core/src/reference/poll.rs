// SPDX-License-Identifier: GPL-3.0-or-later

mod count;
mod data;
use count::{CountRead, Sample, SampleUse};
use data::Lines;

use crate::{
    Access, GuestTime, Machine, PhysicalAddress, RunRequest, VirtualAddress, cpu_stall,
    integer_ir::{Action, DataWidth, IntegerEffect, IntegerOp},
    rsp::Rsp,
};

const MIN_ROOM: u64 = 256;
const MAX_ISSUES: u64 = 128;
// A LUI head loads a global, so it also starts many longer loops that
// change state every lap. Walk only as far as a short flag poll.
const MAX_LUI_ISSUES: u64 = 12;

// Instructions walked by the proof, read by the LUI walk-length test.
#[cfg(test)]
thread_local!(pub(super) static WALKED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) });

fn nearby_link(machine: &Machine) -> bool {
    (12..=504).contains(&machine.cpu.gpr[31].wrapping_sub(machine.cpu.pc.0))
}

// A caller can do real work every lap. A miss only defers another
// inspection at this PC and only within this execution request.
#[derive(Default)]
pub(super) struct Probes {
    missed_call: Option<(VirtualAddress, u64)>,
}

impl Probes {
    // Consume a rejected hint before doing any device or cache lookups.
    // Keep an outstanding slot for ordinary execution, as on a cold entry.
    pub(super) fn take_hint(&self, machine: &mut Machine) -> bool {
        if !machine.idle_hint || machine.cpu.delay_slot.is_some() {
            return false;
        }
        machine.idle_hint = false;
        self.missed_call
            .is_none_or(|(site, retry)| site != machine.cpu.pc || machine.cpu.time.ticks() >= retry)
    }

    pub(super) fn try_skip(
        &mut self,
        machine: &mut Machine,
        request: &RunRequest,
        retired: u64,
    ) -> u64 {
        let pc = machine.cpu.pc;
        let skipped = machine.skip_idle_loop(request, retired);
        // A near device boundary often leaves no room to try at all.
        // A short remaining lead can also decline before seeing the body.
        if skipped == 0
            && nearby_link(machine)
            && (!machine.rsp_lead.ahead_of(machine.cpu.time)
                || machine.rsp_lead.through() - machine.cpu.time.ticks() > MIN_ROOM)
            && machine
                .device_deadlines
                .idle
                .saturating_sub(machine.cpu.time.ticks())
                > MIN_ROOM
        {
            // Include stalls in the retry interval so a caller doing
            // slow device reads gets another chance as it settles.
            self.missed_call = Some((pc, machine.cpu.time.ticks().saturating_add(8192)));
        }
        skipped
    }
}

/// LUI forming the base of the next load the walk can prove (LW, LHU
/// or LD), as in an absolute flag poll. Reexamining the body of any
/// other loop on each backedge costs more than running it.
pub(super) fn lui_feeds_load(head: u32, next: u32) -> bool {
    head >> 26 == 0x0f
        && matches!(next >> 26, 0x23 | 0x25 | 0x37)
        && (next >> 21) & 31 == (head >> 16) & 31
}

fn immediate_argument(word: u32) -> bool {
    word & 0xffe0_0000 == 0x2400_0000 // ADDIU rt, zero, imm
}

// A word read can put the next lap in a different phase of the
// three-clock RCP schedule. Propagate each possible starting phase
// through the reads, including the issue clocks and earlier interlocks.
#[derive(Default)]
struct Waits {
    fixed: u64,
    reads: [u64; 3],
}

impl Waits {
    fn read(&mut self, issued: u64, port: cpu_stall::RcpReadPort) {
        for (phase, waits) in self.reads.iter_mut().enumerate() {
            let at = phase as u64 + issued + self.fixed + *waits;
            *waits += u64::from(port.word_read(at));
        }
    }

    fn elapsed(&self, issued: u64, timed: bool) -> [u64; 3] {
        if timed {
            self.reads.map(|waits| waits + self.fixed + issued)
        } else {
            [issued; 3]
        }
    }
}

// Return complete laps, elapsed ticks and the start offset of the last
// lap. Once a phase recurs, the costs up to its next visit repeat.
// Inspect at most three phases before skipping whole cycles, then
// consume the remaining prefix without crossing the original limit.
fn fit_laps(period: [u64; 3], now: u64, limit: u64) -> (u64, u64, u64) {
    let mut seen = [None; 3];
    let (mut laps, mut elapsed, mut last) = (0, 0, 0);
    loop {
        let phase = ((now + elapsed) % 3) as usize;
        let duration = period[phase];
        if duration > limit - elapsed {
            return (laps, elapsed, last);
        }
        if let Some((previous, start)) = seen[phase] {
            let cycle = elapsed - start;
            let copies = (limit - elapsed) / cycle;
            if copies > 0 {
                laps += copies * (laps - previous);
                elapsed += copies * cycle;
                last += copies * cycle;
                continue;
            }
        } else {
            seen[phase] = Some((laps, elapsed));
        }
        last = elapsed;
        elapsed += duration;
        laps += 1;
    }
}

#[derive(Debug, PartialEq)]
struct Stamp {
    address: VirtualAddress,
    physical: PhysicalAddress,
    offset: [u64; 3],
}

#[derive(Debug, PartialEq)]
pub(super) struct Poll {
    last_start: u64,
    retired: u64,
    stalls: u64,
    stamp: Option<Stamp>,
}

impl Poll {
    pub(super) fn repeat(self, machine: &mut Machine) -> (u64, u64) {
        if let Some(stamp) = self.stamp {
            // No other access in any iteration can see this word. Re-sample
            // at the final MFC0, preserving Count wrap, hold and phase.
            let start = machine.cpu.time.ticks() + self.last_start;
            let last = start + stamp.offset[(start % 3) as usize];
            let value = machine
                .cop0
                .as_ref()
                .and_then(|cop0| cop0.read_word(9, GuestTime::from_ticks(last), false))
                .expect("timed poll checked Count");
            machine
                .dcache
                .as_mut()
                .and_then(|cache| cache.hit_mut(stamp.address, stamp.physical))
                .expect("poll checked resident line")
                .write(stamp.physical, &value.to_be_bytes());
        }
        (self.retired, self.stalls)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Producer {
    Load(usize),
    #[cfg(feature = "native-cpu")]
    Lwc1(usize),
    Cop0(usize),
    CachedStore,
    #[cfg(feature = "native-cpu")]
    WordProduct,
    #[cfg(feature = "native-cpu")]
    Cop0Write,
}

impl Producer {
    /// Within a guarded line or stream both data operations are cached.
    /// The last store instead needs the live address at the selected PC.
    pub(super) fn internal_wait(self, word: u32) -> u32 {
        match self {
            #[cfg(feature = "native-cpu")]
            Self::WordProduct => cpu_stall::MULTIPLY_WORD,
            #[cfg(feature = "native-cpu")]
            Self::Cop0Write => cpu_stall::COP0_WRITE,
            #[cfg(feature = "native-cpu")]
            Self::Lwc1(reg) if cpu_stall::lwc1_interlocks(word, reg) => cpu_stall::READ_INTERLOCK,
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

impl Machine {
    // Either the RSP is idle or local work has already been clocked.
    // Neither path allows SP DMA or an external RSP issue.
    // A call can take us outside the caller, so decline any stop PC.
    pub(super) fn cached_poll_cost(
        &self,
        request: &RunRequest,
        mut available: u64,
    ) -> Option<Poll> {
        let start = self.cpu.pc;
        let now = self.cpu.time;
        let leading = self.rsp_lead.covers(now);
        if leading {
            available = available.min(self.rsp_lead.through() - now.ticks());
        }
        if available < MIN_ROOM
            || request.stop_at.is_some()
            || self.rdp_output_deferred()
            || self.cpu_stall.is_some_and(|s| s != Default::default())
            || self.mi_repeat_active()
            || !leading && self.rsp_or_dma_active()
            // A DMEM read in the turnaround after a final beat waits longer.
            || self
                .rsp
                .as_ref()
                .is_some_and(|rsp| rsp.dmem_turnaround(now.ticks()) != 0)
            || !self.cached_kseg0(start)
        {
            return None;
        }
        let head = self.cached_kernel_instruction(start)?;
        let address_base = || {
            self.cached_kernel_instruction(VirtualAddress(start.0 + 4))
                .is_some_and(|next| lui_feeds_load(head, next))
        };
        let lui = head >> 26 == 0x0f && address_base();
        if !matches!(head >> 26, 0x23 | 0x03) && !lui {
            // Only look through an immediate argument on evidence of
            // a JAL in the loop. The link is a hint, never a proof.
            let link = self.cpu.gpr[31];
            if !immediate_argument(head)
                || !nearby_link(self)
                || self.cached_kernel_instruction(VirtualAddress(link - 8))? >> 26 != 0x03
            {
                return None;
            }
        }
        let initial = self.cop0.as_ref()?;
        let mut cop0 = *initial;
        let mut gpr = self.cpu.gpr;
        // Reading the head proved cached KSEG0 in kernel mode. Only IE
        // may change. Still check each target, alignment and live tag.
        let cache = self.icache.as_ref()?;
        let mut lines = Lines::default();
        let mut pc = start;
        let mut resume = None;
        let mut producer: Option<Producer> = None;
        let mut sample: Option<Sample> = None;
        let mut waits = Waits::default();
        let timed = self.cpu_stall.is_some();
        let mut needs_status = leading;
        let most = if lui { MAX_LUI_ISSUES } else { MAX_ISSUES };
        for retired in 1..=most {
            #[cfg(test)]
            WALKED.with(|walked| walked.set(walked.get() + 1));
            if !pc.is_kseg0() || !pc.0.is_multiple_of(4) {
                return None;
            }
            let word = cache.read(pc, pc.direct_physical(true)?)?;
            let stored = matches!(producer, Some(Producer::CachedStore));
            if let Some(previous) = producer.take() {
                waits.fixed += u64::from(previous.internal_wait(word));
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
            let mut save = None;
            if let Some(live) = sample {
                match live.classify(&op.0)? {
                    SampleUse::Independent => {}
                    SampleUse::Overwrite => sample = None,
                    SampleUse::Save(offset) => save = Some(offset),
                }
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
                        waits.fixed += 1;
                    } else {
                        resume = Some(VirtualAddress(if taken {
                            next.0.wrapping_add_signed(4 * i64::from(displacement))
                        } else {
                            pc.0 + 8
                        }));
                    }
                }
                IntegerEffect::MoveCop0 { gpr: reg, .. }
                    if word & 0xffe0_ffff == 0x4000_4800
                        && reg != 0
                        && self.cpu_stall.is_some()
                        && slot.is_none() =>
                {
                    match self.poll_count_read(
                        pc,
                        reg,
                        &mut gpr,
                        waits.elapsed(retired - 1, timed),
                    )? {
                        CountRead::Deadline(ticks) => available = available.min(ticks),
                        CountRead::Sample(s) => sample = Some(s),
                    }
                    producer = Some(Producer::Cop0(reg));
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
                        waits.fixed += u64::from(cpu_stall::COP0_WRITE);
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
                    if let Some(p) = address.kseg1_physical() {
                        // A previous cached store interlocks only with
                        // another cached access. Decline a mixed pair.
                        if stored
                            || unsigned
                            || !matches!(width, DataWidth::Word)
                            || p.0 & 3 != 0
                            || self.mi_upper_active()
                            || cop0.watch_matches(p, Access::Load)
                        {
                            return None;
                        }
                        let rsp = self.rsp.as_ref()?;
                        let value = if !leading && let Some(word) = rsp.read_local_word(p) {
                            waits.read(retired - 1, cpu_stall::RcpReadPort::SpLocal);
                            producer = Some(Producer::Load(output));
                            word
                        } else {
                            // Only SP_STATUS stays constant without replay
                            // throughout the local clocks in an RSP lead.
                            let register = Rsp::register_address(p)?;
                            if leading && register != Rsp::SP_STATUS {
                                return None;
                            }
                            needs_status = false;
                            if register == Rsp::SP_STATUS {
                                // A nearby CPU write can lengthen just the first
                                // lap. Let it retire before projecting repeats.
                                if self.sp_status_write.remaining(now.ticks()) != 0 {
                                    return None;
                                }
                                waits.read(retired - 1, cpu_stall::RcpReadPort::SpStatus);
                                producer = Some(Producer::Load(output));
                            } else {
                                waits.fixed += u64::from(cpu_stall::UNCACHED_ACCESS);
                            }
                            rsp.status_or_pc(register)?
                        };
                        gpr[output] = super::sign_extend_word(value);
                    } else {
                        gpr[output] = lines.load(self, address, width, unsigned)?;
                        producer = Some(Producer::Load(output));
                    }
                }
                IntegerEffect::Store {
                    address,
                    value,
                    width,
                } => {
                    lines.store(self, address, width, value, save)?;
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
            // Earlier idle forms take the loops they cover. A short loop
            // left here, such as a cached flag reload, has the same proof:
            // nothing above depends on the lap length.
            // Do not extend other idle projections to an active RSP.
            if needs_status
                || sample.is_some()
                || producer.is_some_and(|p| p.internal_wait(head) != 0)
                || cop0.status != initial.status
                || cop0.write_latch != initial.write_latch
                || gpr != self.cpu.gpr
                || !lines.unchanged()
            {
                return None;
            }
            let (iterations, elapsed, last_start) =
                fit_laps(waits.elapsed(retired, timed), now.ticks(), available);
            let retired = iterations * retired;
            // The caller requires at least four retirements. Check before
            // repeat() can commit a final Count sample to the data cache.
            return (retired >= 4).then_some(Poll {
                last_start,
                retired,
                stalls: elapsed - retired,
                stamp: lines.stamp,
            });
        }
        None
    }
}
