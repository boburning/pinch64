// SPDX-License-Identifier: GPL-3.0-or-later

//! A CPU handoff on the 16 KiB kernel diagnostic profile. There is no SP,
//! device scheduling, deferred drawing or timed reference stall in this
//! profile. Cartridge machines cannot enter through this interface.

use crate::{
    Access, CpuObservation, DebugRegisters, DelaySlot, ExecutionExit, GuestTime, Machine,
    PhysicalAddress, RunReport, RunRequest, VirtualAddress,
    cop0::{Cop0, Cop0Move, OperatingMode},
    dcache,
    hidden_rdram::Rdram,
    tlb::{Tlb, TlbOperation, Translation},
};
use pinch64_hybrid::{
    Access as Permission, Burst, Interpreter, Page,
    timing::{Clock, CpuRun, Timing},
};

/// One action. An interpreter burst can end with a refused word at PC.
/// The reference action reports its own retirement or fault separately.
#[derive(Debug, Eq, PartialEq)]
pub enum Turn {
    Burst(CpuRun),
    Reference(RunReport),
}

/// Own the machine after the explicit handoff. No mutable machine, snapshot
/// or route back to an exact session escapes the handoff.
pub struct Kernel {
    machine: Machine,
    cpu: Interpreter,
    clock: Clock,
    blocked_writeback: bool,
    // A reference operation lost Inexact since the last CTC1 to FCSR.
    inexact_missing: bool,
    fetched: [u32; 512],
    data: [u32; 512],
    // The CPU stores also update hidden bits. No RDP consumes them here.
    hidden: Box<[u8]>,
}

// Kernel mode with ERL clear. The interpreter refuses addresses that
// aren't sign-extended before indexing its 32-bit map (sem.h, page).
fn physical(tlb: &Tlb, address: VirtualAddress, access: Access) -> Option<PhysicalAddress> {
    address
        .direct_physical(true)
        .or_else(|| match tlb.translate(address, access) {
            Translation::Mapped(mapping) => Some(mapping.physical),
            _ => None,
        })
}

fn page(tlb: &Tlb, address: u32) -> Option<Page> {
    let address = VirtualAddress(address as i32 as u64);
    let load = physical(tlb, address, Access::Load)?;
    Some(Page {
        physical: load.0 & !0xfff,
        read: Permission::Ready,
        write: if physical(tlb, address, Access::Store) == Some(load) {
            Permission::Ready
        } else {
            Permission::Refuse
        },
    })
}

enum Fetch {
    Outside,
    Reference,
    Word(u32),
}

fn instruction(m: &Machine) -> Fetch {
    let Some(cop0) = &m.cop0 else {
        return Fetch::Outside;
    };
    let pc = m.cpu.pc;
    if cop0.operating_mode() != OperatingMode::Kernel
        || cop0.error_level()
        || !pc.is_sign_extended_32()
    {
        return Fetch::Outside;
    }
    // Alignment precedes translation, even for an uninstalled PFN.
    if pc.0 & 3 != 0 {
        return Fetch::Reference;
    }
    let Some(at) = physical(&cop0.tlb, pc, Access::Fetch) else {
        return Fetch::Reference;
    };
    if let Some(word) = m.observe_word(at) {
        return Fetch::Word(word);
    }
    // No instruction can issue outside RAM. A live machine can still
    // stop or take an exception before the fetch (reference::run).
    if cop0.tlb_shut_down()
        || !m.displaced_slot()
            && (cop0.interrupt_ready(false)
                || cop0.watch_pending.is_some() && !cop0.exception_level())
    {
        Fetch::Reference
    } else {
        Fetch::Outside
    }
}

// Only the reference can change an installed entry or the current ASID.
// TLBR replaces EntryHi too. A fault updates its VPN but preserves ASID.
fn changes_mapping(word: u32) -> bool {
    Cop0Move::decode(word).is_some_and(|op| op.write && op.register == 10)
        || matches!(
            TlbOperation::decode(word & Cop0::CO_FUNCTION_MASK),
            Some(
                TlbOperation::ReadIndexed | TlbOperation::WriteIndexed | TlbOperation::WriteRandom
            )
        )
}

// A reference action can populate fresh lines too. Check every valid tag
// before the first writeback. No uninstalled or device line may be lost.
fn publish(m: &mut Machine) -> bool {
    let layout = m.rdram_map();
    if let Some(cache) = &mut m.dcache {
        let indices = (0..8 * 1024)
            .step_by(dcache::LINE_BYTES)
            .map(VirtualAddress);
        for index in indices.clone() {
            let tag = cache.read_indexed_tag(index);
            if tag & 0xc0 != 0 && (tag >> 8) as usize >= m.ram.len() / 4096 {
                return false;
            }
        }
        let mut ram = Rdram {
            data: &mut m.ram,
            hidden: None,
            repeat: None,
        };
        for index in indices {
            // This hand-off takes no guest time.
            let written =
                cache.index_write_back_invalidate(index, PhysicalAddress(0), &mut ram, layout);
            assert!(matches!(written, Some((_, false))));
        }
    }
    m.icache = None;
    m.dcache = None;
    true
}

impl Kernel {
    /// Consume a kernel test with a direct or mapped instruction in RAM.
    /// Refuse faults, other profiles and pending slots before publishing.
    pub fn take_over(mut machine: Machine) -> Result<Self, Box<Machine>> {
        if machine.ram.len() != Machine::M0_RAM_BYTES
            || machine.pif_rom.is_some()
            || machine.cartridge.is_some()
            || machine.disk_drive.is_some()
            || machine.hidden_rdram.is_some()
            || machine.cpu_stall.is_some()
            || machine.mi.is_some()
            || machine.ri.is_some()
            || machine.rsp.is_some()
            || machine.dp.is_some()
            || machine.devices.is_some()
            || machine.code_observer.is_some()
            || machine.ai_observer.is_some()
            || machine.cpu.delay_slot.is_some()
            || !matches!(instruction(&machine), Fetch::Word(_))
            || !publish(&mut machine)
        {
            return Err(Box::new(machine));
        }
        Ok(Self {
            cpu: Interpreter::new(machine.ram.len()),
            hidden: vec![0; machine.ram.len() / 2].into_boxed_slice(),
            clock: Clock::new(Timing::default()).unwrap(),
            blocked_writeback: false,
            inexact_missing: false,
            fetched: [0; 512],
            data: [0; 512],
            machine,
        })
    }

    pub fn observe_cpu(&self) -> CpuObservation {
        self.machine.observe_cpu()
    }

    pub fn debug_registers(&self) -> DebugRegisters {
        self.machine.debug_registers()
    }

    pub fn exception_registers(&self) -> crate::ExceptionRegisters {
        self.machine.exception_registers().expect("kernel has CP0")
    }

    pub fn observe_word(&self, address: PhysicalAddress) -> Option<u32> {
        self.machine.observe_word(address)
    }

    /// Run one bounded CPU burst, or one reference step if the interpreter
    /// cannot start. A final branch can take its slot past the request.
    /// Stop for a zero request, outside the supported kernel profile or
    /// after a reference action that left an unpublishable cache tag.
    /// Reserve a full u32 of ticks near clock exhaustion. This covers
    /// the default 3072 tick slice, its last pair, fills and interlocks.
    pub fn turn(&mut self, request: u32) -> Option<Turn> {
        let m = &self.machine;
        if request == 0
            || self.blocked_writeback
            || m.cpu
                .time
                .ticks()
                .checked_add(u64::from(u32::MAX))
                .is_none()
        {
            return None;
        }
        // Unlike an initial handoff, a live jump or slot can need a
        // fetch fault. The reference arbitrates it against interrupts.
        let word = match instruction(m) {
            Fetch::Outside => return None,
            Fetch::Reference => None,
            Fetch::Word(word) => Some(word),
        };
        let cop0 = m.cop0.as_ref()?;
        if word.is_some()
            && !m.displaced_slot()
            && !cop0.ll_bit
            && !cop0.tlb_shut_down()
            && cop0.watch_lo & 3 == 0
            && cop0.watch_pending.is_none()
            && !cop0.interrupt_ready(false)
        {
            let run = self.burst(request);
            if run.report.retired != 0 {
                return Some(Turn::Burst(run));
            }
        }
        self.clock.end_slice();
        let m = &mut self.machine;
        let before = m.cop1.fcsr();
        let step = m.run(RunRequest {
            stop_at: None,
            instruction_budget: 1,
            event_at: None,
        });
        if let Some(word) = word
            && (step.retired != 0 || step.exit == ExecutionExit::FloatingPointExceptionDelivered)
        {
            if step.retired != 0 && changes_mapping(word) {
                // Discard old permissions and refusals as well as hits.
                // Physical timing tags survive a translation change.
                self.cpu.invalidate();
            }
            reference_inexact(&mut m.cop1, word, before, &mut self.inexact_missing);
        }
        // Publish new dirty data before the caller observes RAM or the
        // next burst fetches modified code. Keep an impossible writeback
        // intact and report the step that made it before stopping.
        self.blocked_writeback = !publish(m);
        Some(Turn::Reference(step))
    }

    fn burst(&mut self, request: u32) -> CpuRun {
        let m = &mut self.machine;
        let now = m.cpu.time;
        let cop0 = m.cop0.as_mut().unwrap();
        let timer = cop0.next_timer_tick(now);
        if self.clock.remaining_ticks() == 0 {
            assert!(self.clock.begin_slice(timer - now.ticks()));
        }
        let mut fpr = *m.cop1.registers();
        let mut fcsr = m.cop1.fcsr();
        let mut burst = Burst {
            gpr: &mut m.cpu.gpr,
            fpr: &mut fpr,
            hi: &mut m.hi_lo.hi,
            lo: &mut m.hi_lo.lo,
            fcsr: &mut fcsr,
            interrupts: None,
            cop1: cop0.cop1_usable(),
            full_fpr: cop0.full_fpr_width(),
            inexact_missing: self.inexact_missing,
            pc: m.cpu.pc.0,
            slot: m.cpu.delay_slot.map(|s| (s.branch_pc.0, s.resume_pc.0)),
            ram: &mut m.ram,
            hidden: &mut self.hidden,
            written: &mut [0],
            fill: &mut |address| page(&cop0.tlb, address),
            clear: &|_, _| true,
            fetched: &mut self.fetched,
            data: &mut self.data,
            // No SP DMA runs here.
            unwritten: &mut [[0; 16]; 512],
            cached_segment: 8,
            posted: &mut [0; 128],
            posted_old: &mut [[0; 16]; 128],
            posts: &mut 0,
            rsp_runs: false,
            fill_cost: 0,
            data_fill_cost: 0,
            budget: 0,
            single: false,
        };
        let run = self
            .clock
            .run_cpu(&mut self.cpu, &mut burst, u64::from(request))
            .unwrap();
        self.clock.halt_rsp();
        if run.report.retired == 0 {
            return run;
        }
        m.cpu.pc = VirtualAddress(burst.pc);
        m.cpu.delay_slot = burst.slot.map(|(branch, resume)| DelaySlot {
            branch_pc: VirtualAddress(branch),
            resume_pc: VirtualAddress(resume),
        });
        for (index, bits) in fpr.into_iter().enumerate() {
            // Copy the physical register slots, including odd ones with FR clear.
            m.cop1.write_doubleword(index, true, bits);
        }
        if fcsr != m.cop1.fcsr() {
            assert!(!m.cop1.write_fcsr(fcsr));
        }
        m.cpu.time = GuestTime::from_ticks(now.ticks() + run.ticks);
        if timer <= m.cpu.time.ticks() {
            cop0.advance(GuestTime::from_ticks(timer), false);
        }
        cop0.tlb.advance_by(run.report.retired);
        run
    }
}

// Match the interpreter's treatment of disabled Inexact on a reference
// operation. MOV leaves all causes alone. Preserve any earlier sticky flag.
pub(crate) fn reference_inexact(
    cop1: &mut crate::cop1::Cop1,
    word: u32,
    before: u32,
    missing: &mut bool,
) {
    if word & 0xffe0_ffff == 0x44c0_f800 {
        *missing = false; // CTC1 to FCSR
    }
    let after = cop1.fcsr();
    if word >> 26 == 0x11 && word >> 25 & 1 != 0 && word & 63 != 6 && after & (1 << 7) == 0 {
        let value = after & !((1 << 12) | 4) | before & 4;
        if value != after {
            // Any enabled exception was already delivered by the step.
            let _ = cop1.write_fcsr(value);
            *missing = true;
        }
    }
}
