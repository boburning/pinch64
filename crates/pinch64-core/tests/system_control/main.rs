// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{Machine, RunReport, RunRequest, VirtualAddress};

mod cop0_address_error;
mod cop0_identification;
mod cop0_interrupts;
mod cop0_modes;
mod cop0_narrow_addresses;
mod cop0_reserved;
mod cop0_software_exceptions;
mod cop0_status_cause;
mod cop0_timer;
mod cop0_tlb_exceptions;
mod cop0_watch;
mod cop0_write_latch;
mod cpu_bootstrap_vectors;
mod reference_tlb;

fn run(machine: &mut Machine, instruction_budget: u64) -> RunReport {
    run_until(machine, None, instruction_budget)
}

fn run_until(machine: &mut Machine, pc: Option<u64>, instruction_budget: u64) -> RunReport {
    machine.run(RunRequest {
        stop_at: pc.map(VirtualAddress),
        instruction_budget,
        event_at: None,
    })
}
