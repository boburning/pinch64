// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    ExecutionExit, GuestTime, Machine, PhysicalAddress, RunRequest, VirtualAddress,
};

#[test]
fn observes_reset_without_mutating_the_machine() {
    let entry = VirtualAddress(0xffff_ffff_a000_1000);
    let first = Machine::new(entry);
    let second = Machine::new(entry);
    let cpu = first.observe_cpu();

    assert_eq!(cpu.pc, entry);
    assert_eq!(cpu.time.retired(), 0);
    assert_eq!(cpu.delay_slot, None);
    assert_eq!(cpu.registers(), &[0; 32]);
    assert_eq!(cpu.register(32), None);
    assert_eq!(first.observe_word(PhysicalAddress(0x3ffc)), Some(0));
    assert_eq!(first.observe_word(PhysicalAddress(0x3ffd)), None);
    assert_eq!(first.observe_word(PhysicalAddress(0x4000)), None);
    assert_eq!(first.observe_bytes(PhysicalAddress(0x3fff), 2), None);
    assert_eq!(first.observe_bytes(PhysicalAddress(1), usize::MAX), None);
    assert_eq!(first.observe_cpu(), cpu);
    assert_eq!(first.observe_cpu(), second.observe_cpu());
}

#[test]
fn translates_only_sign_extended_kseg1_and_checks_retirement_exhaustion() {
    assert_eq!(
        VirtualAddress(0xffff_ffff_a000_0000).kseg1_physical(),
        Some(PhysicalAddress(0))
    );
    assert_eq!(
        VirtualAddress(0xffff_ffff_bfff_ffff).kseg1_physical(),
        Some(PhysicalAddress(0x1fff_ffff))
    );
    for outside in [0xa000_0000, 0xffff_ffff_9fff_ffff, 0xffff_ffff_c000_0000] {
        assert_eq!(VirtualAddress(outside).kseg1_physical(), None);
    }
    let last = GuestTime::from_retired(u64::MAX);
    assert_eq!(
        GuestTime::from_retired(u64::MAX - 1).checked_next(),
        Some(last)
    );
    assert_eq!(last.checked_next(), None);
}

#[test]
fn stops_at_a_due_event_before_completion_and_budget() {
    let entry = VirtualAddress(0xffff_ffff_a000_1000);
    let cpu = Machine::new(entry).observe_cpu();
    let mut request = RunRequest {
        stop_at: Some(entry),
        instruction_budget: 0,
        event_at: Some(GuestTime::from_retired(0)),
    };
    assert_eq!(
        request.boundary(&cpu, 0),
        Some(ExecutionExit::EventDue { at: cpu.time })
    );
    request.event_at = Some(GuestTime::from_retired(1));
    assert_eq!(request.boundary(&cpu, 0), Some(ExecutionExit::ReachedPc));
    request.stop_at = None;
    assert_eq!(
        request.boundary(&cpu, 0),
        Some(ExecutionExit::BudgetExhausted)
    );
    request.instruction_budget = 1;
    assert_eq!(request.boundary(&cpu, 0), None);

    let mut exhausted = cpu;
    exhausted.time = GuestTime::from_retired(u64::MAX);
    request.event_at = None;
    assert_eq!(
        request.boundary(&exhausted, 0),
        Some(ExecutionExit::RetirementExhausted)
    );
    request.stop_at = Some(entry);
    assert_eq!(
        request.boundary(&exhausted, 0),
        Some(ExecutionExit::ReachedPc)
    );
}
