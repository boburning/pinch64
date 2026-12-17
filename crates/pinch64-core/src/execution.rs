// SPDX-License-Identifier: GPL-3.0-or-later

use crate::{CpuObservation, GuestTime, VirtualAddress};

/// Caller-provided stops for one bounded execution request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RunRequest {
    /// Stop before fetching the instruction at this PC.
    pub stop_at: Option<VirtualAddress>,
    /// Maximum instructions to retire in this request, checked before each fetch.
    pub instruction_budget: u64,
    /// Next scheduled event boundary, if any. The caller must service a due event.
    pub event_at: Option<GuestTime>,
}

impl RunRequest {
    /// Evaluate a boundary before fetch. Due events precede a requested PC stop,
    /// which can be reached by the last instruction allowed by the budget.
    pub fn boundary(&self, cpu: &CpuObservation, retired_in_request: u64) -> Option<ExecutionExit> {
        if let Some(at) = self.event_at
            && at <= cpu.time
        {
            return Some(ExecutionExit::EventDue { at });
        }
        if self.stop_at == Some(cpu.pc) {
            return Some(ExecutionExit::ReachedPc);
        }
        if retired_in_request >= self.instruction_budget {
            return Some(ExecutionExit::BudgetExhausted);
        }
        cpu.time
            .checked_next()
            .is_none()
            .then_some(ExecutionExit::RetirementExhausted)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Access {
    Fetch,
    Load,
    Store,
}

/// The architectural reason a mapped access could not proceed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TlbFault {
    Miss,
    Invalid,
    Modification,
}

/// Exceptions requested by a software instruction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SoftwareException {
    Syscall,
    Breakpoint,
    Trap,
}

/// Why execution returned control at a canonical boundary.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExecutionExit {
    EventDue {
        at: GuestTime,
    },
    ReachedPc,
    BudgetExhausted,
    RetirementExhausted,
    UnsupportedInstruction {
        word: u32,
    },
    /// The RSP could not execute its next instruction at a scheduled tick.
    /// The CPU retirement which made the tick due is already committed.
    RspUnsupportedInstruction {
        pc: u16,
        word: u32,
    },
    UnsupportedAddress {
        address: VirtualAddress,
        access: Access,
    },
    /// Pending address-error delivery. The faulting instruction has no effects.
    AddressError {
        address: VirtualAddress,
        access: Access,
    },
    /// COP0 recorded the fault and redirected to the general exception vector.
    /// The faulting instruction did not retire. Resume with a new run request.
    AddressErrorDelivered {
        address: VirtualAddress,
        access: Access,
    },
    /// A data watch selected the general exception vector before the access,
    /// or, for a match postponed at EXL, before the first instruction after
    /// EXL clears. `address` names the matching access.
    WatchpointDelivered {
        address: VirtualAddress,
        access: Access,
    },
    /// COP0 recorded an integer overflow and selected the general exception vector.
    /// The faulting instruction did not retire. Resume with a new run request.
    ArithmeticOverflowDelivered,
    /// A pending enabled interrupt selected the general exception vector.
    /// No guest instruction was attempted at this boundary.
    InterruptDelivered,
    /// A CP0 operation with CU0 clear outside kernel mode selected the general vector.
    /// The core recorded Cause.CpU and CE=0 before an operand access.
    Cop0UnusableDelivered,
    /// A COP1 instruction with CU1 clear selected the general vector.
    /// The core recorded Cause.CpU and CE=1 without retiring the instruction.
    Cop1UnusableDelivered,
    /// A COP2 instruction with CU2 clear selected the general vector.
    /// The core recorded Cause.CpU and CE=2 before an operand access.
    Cop2UnusableDelivered,
    /// COP1 committed its control state and delivered a floating-point exception.
    /// The instruction did not retire.
    FloatingPointExceptionDelivered,
    /// A syscall, breakpoint or taken conditional trap selected the general vector.
    /// The faulting instruction did not retire. Resume with a new run request.
    SoftwareExceptionDelivered {
        exception: SoftwareException,
    },
    /// A reserved encoding selected the general vector without retiring.
    ReservedInstructionDelivered {
        word: u32,
    },
    /// COP0 recorded the translation fault and selected its exception vector.
    /// The faulting instruction did not retire. Resume with a new run request.
    TlbFaultDelivered {
        address: VirtualAddress,
        access: Access,
        fault: TlbFault,
    },
    /// Multiple TLB matches halted the CPU without retiring the instruction.
    /// A reset event such as the supplied-ROM NMI or restoration of a running
    /// snapshot releases the halt.
    TlbShutdown,
    /// A store submitted RDP commands whose RDRAM effects the host must apply with
    /// `Machine::complete_rdp` before the next instruction. The store has retired.
    RdpOutputPending,
    /// Optimized coverage was unavailable at the canonical PC.
    ///
    /// Reserved for the M3 native-code fallback contract; the reference and
    /// integer-IR engines do not produce it.
    UnknownTarget,
    /// A backend rejected an assumption before any effect of the next instruction.
    ///
    /// Reserved for the M3 native-code fallback contract; the reference and
    /// integer-IR engines do not produce it.
    RejectedAssumption,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RunReport {
    pub exit: ExecutionExit,
    /// Work retired during this request, excluding instructions that could not retire.
    pub retired: u64,
}

/// Retirement attributable to the executable integer IR in one request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IntegerIrReport {
    pub run: RunReport,
    /// The part of `run.retired` that the integer IR executed; the rest fell
    /// back to the reference interpreter.
    pub ir_retired: u64,
}
