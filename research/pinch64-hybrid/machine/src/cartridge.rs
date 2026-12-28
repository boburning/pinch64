// SPDX-License-Identifier: GPL-3.0-or-later

//! A diagnostic on a real cartridge machine. Compiled only in the research
//! copy of reference::fast. Use that copy's takeover, scheduling, reference
//! steps and device handling, with C for CPU bursts and optionally for
//! local RSP words. This is part of the interpreted base for the C2 trial.

use super::burst::{Burst, End, GUARD_READ, GUARD_WRITE, NO_READ, NO_WRITE, UNFILLED};
use super::{Engine, LINE_FILL, PageMap};
use crate::reference::InstructionFlow;
use crate::{
    CpuObservation, DebugRegisters, ExecutionExit, GuestTime, Machine, PhysicalAddress, RunReport,
    RunRequest, VirtualAddress,
};
use pinch64_hybrid::{Access, Exit, Interpreter, Page};

/// Host observations of the C CPU interpreter. Fills and waits take
/// guest time but do not retire instructions. A step request may also
/// stop the machine without retiring anything.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct InterpreterStats {
    pub first_pc: Option<VirtualAddress>,
    pub retired: u64,
    pub fills: u64,
    pub data_fills: u64,
    pub stalls: u64,
    /// CFC1 reads by C after a known reference omission, until CTC1.
    pub inexact_reads: u64,
}

pub(super) struct Cpu {
    interpreter: Interpreter,
    stats: InterpreterStats,
    inexact_missing: bool,
    rsp_retired: Option<u64>,
}

// None selects the original Rust path. Some(0) leaves the next word for
// the scheduler's reference step, including any device effects.
pub(super) fn rsp_words(
    map: Option<&mut PageMap>,
    rsp: &mut crate::rsp::Rsp,
    words: u64,
) -> Option<u64> {
    let total = map?.research.as_mut()?.rsp_retired.as_mut()?;
    let ran = rsp.interpret_cartridge(words);
    *total += ran;
    Some(ran)
}

// The exact machine still executes every refused instruction. Only an
// active research cartridge applies the kernel's Inexact rule afterward.
pub(in crate::reference) fn reference(
    m: &mut Machine,
    word: u32,
) -> Result<InstructionFlow, ExecutionExit> {
    if m.fast.is_none() || word >> 26 != 0x11 {
        return m.execute(word);
    }
    let before = m.cop1.fcsr();
    let flow = m.execute(word)?;
    if matches!(
        flow,
        InstructionFlow::Sequential
            | InstructionFlow::GeneralException {
                exit: ExecutionExit::FloatingPointExceptionDelivered,
                ..
            }
    ) && let Some(cpu) = m.fast_map.as_mut().and_then(|map| map.research.as_mut())
    {
        crate::kernel::reference_inexact(&mut m.cop1, word, before, &mut cpu.inexact_missing);
    }
    Ok(flow)
}

fn permission(entry: u32, denied: u32, guarded: u32) -> Access {
    if entry & denied == 0 {
        Access::Ready
    } else if entry & guarded != 0 {
        Access::Deferred
    } else {
        Access::Refuse
    }
}

impl Cpu {
    // Both a TLB change and a change of deferred pages forget translations
    // in the scheduler. Discard the C interpreter's entries at the same
    // boundary, including negative entries and both direct aliases.
    pub(super) fn invalidate(&mut self) {
        self.interpreter.invalidate();
    }

    pub(super) fn run(&mut self, b: &mut Burst<'_>) -> End {
        let mut guest = pinch64_hybrid::Burst {
            gpr: b.gpr,
            fpr: b.fpr,
            hi: b.hi,
            lo: b.lo,
            fcsr: b.fcsr,
            cop1: b.cop1,
            full_fpr: b.full_fpr,
            inexact_missing: self.inexact_missing,
            pc: b.pc,
            slot: b.slot,
            ram: b.ram,
            hidden: b.hidden,
            written: b.written,
            // Use the scheduler's translations, including write permission
            // and output guards. Also fill its map: a refused word can need
            // inspection there before a reference step. The private C map
            // still validates page bounds before granting access.
            fill: &mut |va| {
                let entry = &mut b.map[(va >> 12) as usize];
                if *entry & UNFILLED != 0 {
                    *entry = (b.fill)(va);
                }
                Some(Page {
                    physical: *entry & !0xfff,
                    read: permission(*entry, NO_READ, GUARD_READ),
                    write: permission(*entry, NO_WRITE, GUARD_WRITE),
                })
            },
            clear: &|at, store| (b.clear)(at, 8, store),
            fetched: b.fetched,
            data: b.data,
            fill_cost: LINE_FILL,
            data_fill_cost: LINE_FILL,
            budget: b.left.try_into().expect("positive, slice-bounded budget"),
            single: false,
        };
        let report = self.interpreter.run(&mut guest);
        if report.retired > 0 {
            self.stats.first_pc.get_or_insert(VirtualAddress(b.pc));
        }
        self.stats.retired += report.retired;
        self.stats.fills += report.fills;
        self.stats.data_fills += report.data_fills;
        self.stats.stalls += report.stalls;
        self.stats.inexact_reads += report.inexact_reads;
        b.pc = guest.pc;
        b.slot = guest.slot;
        b.left = report.left;
        b.fills = report.fills;
        b.data_fills = report.data_fills;
        b.stalls = report.stalls;
        match report.exit {
            Exit::Quantum => End::Time,
            Exit::Step => End::Step,
            Exit::Idle => End::Idle,
            Exit::Publish { physical, store } => End::Publish { physical, store },
        }
    }
}

/// Exclusive ownership prevents another engine request, a restore or a
/// mutable machine from escaping this diagnostic.
pub struct CartridgeCpu {
    machine: Machine,
}

impl CartridgeCpu {
    /// Request a handoff from an exact IPL3 cartridge. The exact CPU runs
    /// until a safe boundary at an eligible RDRAM instruction. Refusal
    /// returns the original machine intact, without changing host policy.
    pub fn request(machine: Machine) -> Result<Self, Box<Machine>> {
        Self::enter(machine, false)
    }

    /// Also interpret local RSP words in C once the CPU changes hands.
    /// A host without the required instructions keeps the input machine.
    pub fn request_with_rsp(machine: Machine) -> Result<Self, Box<Machine>> {
        if !pinch64_hybrid::rsp::supported() {
            return Err(Box::new(machine));
        }
        Self::enter(machine, true)
    }

    fn enter(mut machine: Machine, with_rsp: bool) -> Result<Self, Box<Machine>> {
        if machine.cartridge.is_none()
            || machine.disk_drive.is_some()
            || machine.hidden_rdram.is_none()
            || machine.cpu_stall.is_none()
            || machine.code_observer.is_some()
            || machine.ai_observer.is_some()
            || machine.rdp_output_pending()
            || machine.rdp_output_deferred()
            || machine.engine != Engine::Exact
            || machine.fast.is_some()
            || machine.fast_map.is_some()
        {
            return Err(Box::new(machine));
        }
        let bytes = machine.ram.len();
        let mut map = Box::new(PageMap::new(bytes));
        map.research = Some(Cpu {
            interpreter: Interpreter::new(bytes),
            stats: InterpreterStats::default(),
            inexact_missing: false,
            rsp_retired: with_rsp.then_some(0),
        });
        machine.fast_map = Some(map);
        machine.set_engine(Engine::Fast);
        Ok(Self { machine })
    }

    /// Uses the scheduler's request boundaries after takeover (see
    /// [`Machine::set_engine`]). This diagnostic stops at a host drawing
    /// request. It supplies no renderer or completion interface.
    pub fn run(&mut self, request: RunRequest) -> RunReport {
        self.machine.run(request)
    }

    /// Time of the actual transition, distinct from the request and from
    /// the first instruction that the C interpreter could retire.
    pub fn takeover(&self) -> Option<GuestTime> {
        self.machine
            .fast
            .as_ref()
            .map(|_| self.machine.engine_since())
    }

    fn cpu(&self) -> &Cpu {
        self.machine
            .fast_map
            .as_ref()
            .and_then(|m| m.research.as_ref())
            .expect("exclusive cartridge")
    }

    pub fn stats(&self) -> InterpreterStats {
        self.cpu().stats
    }

    /// Words actually retired in the C RSP interpreter. Excludes reference
    /// steps and skipped poll laps. None for a CPU-only request.
    pub fn rsp_retired(&self) -> Option<u64> {
        self.cpu().rsp_retired
    }

    pub fn observe_cpu(&self) -> CpuObservation {
        self.machine.observe_cpu()
    }

    pub fn observe_word(&self, address: PhysicalAddress) -> Option<u32> {
        self.machine.observe_word(address)
    }

    pub fn debug_registers(&self) -> DebugRegisters {
        self.machine.debug_registers()
    }

    pub fn exception_registers(&self) -> crate::ExceptionRegisters {
        self.machine.exception_registers().expect("cartridge CP0")
    }

    pub fn state_digest(&self) -> [u8; 32] {
        self.machine.state_digest()
    }
}
