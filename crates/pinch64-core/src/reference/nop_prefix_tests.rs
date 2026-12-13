// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::GuestTime;

const PHYSICAL: PhysicalAddress = PhysicalAddress(0x1000);
const LOOP: VirtualAddress = VirtualAddress(0xffff_ffff_8000_1000);
const PATCH_INDEX: usize = 11;
const BRANCH: VirtualAddress = VirtualAddress(LOOP.0 + 29 * 4);

fn warm_to_branch(patch: u32) -> Machine {
    let mut words = [0u32; 31];
    words[PATCH_INDEX] = patch;
    words[28] = 0x2442_0001; // addiu $2, $2, 1
    words[29] = 0x1000_ffe2; // beq $zero, $zero, LOOP
    let program: Vec<_> = words.into_iter().flat_map(u32::to_be_bytes).collect();
    let mut machine = Machine::load_kernel_test_program(PHYSICAL, LOOP, &program).unwrap();
    machine.cop0.as_mut().unwrap().config |= 1; // Cached KSEG0.
    assert_eq!(
        machine.run_integer_ir(request(29)).run,
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: 29,
        }
    );
    assert_eq!(machine.cpu.pc, BRANCH);
    assert_eq!(machine.cpu.register(2), Some(1));
    machine
}

fn request(instruction_budget: u64) -> RunRequest {
    RunRequest {
        stop_at: None,
        instruction_budget,
        event_at: None,
    }
}

fn check_run(machine: &mut Machine, request: RunRequest, exit: ExecutionExit, retired: u64) {
    let snapshot = machine.snapshot();
    let mut control = Machine::new(LOOP);
    control.restore(&snapshot);
    let expected = RunReport { exit, retired };
    assert_eq!(control.run_integer_ir(request).run, expected);
    let skipped = machine.idle_ticks_skipped();
    assert_eq!(machine.run(request), expected);
    assert!(machine.idle_ticks_skipped() > skipped);
    assert_eq!(machine.state_digest(), control.state_digest());

    #[cfg(feature = "native-cpu")]
    {
        let mut candidate = Machine::new(LOOP);
        candidate.restore(&snapshot);
        let mut engine = native::NativeCpu::default();
        assert_eq!(candidate.run_native(request, &mut engine), expected);
        assert!(candidate.idle_ticks_skipped() > 0);
        assert_eq!(candidate.state_digest(), control.state_digest());
    }
}

#[test]
fn cached_nop_prefix_respects_request_boundaries() {
    let mut machine = warm_to_branch(0);
    let snapshot = machine.snapshot();
    let start = machine.cpu.time.ticks();
    let event = GuestTime::from_ticks(start + 16);
    let stop = VirtualAddress(LOOP.0 + 15 * 4);
    for (request, exit, nops) in [
        (request(15), ExecutionExit::BudgetExhausted, 13),
        (
            RunRequest {
                event_at: Some(event),
                ..request(40)
            },
            ExecutionExit::EventDue { at: event },
            14,
        ),
        (
            RunRequest {
                stop_at: Some(stop),
                ..request(40)
            },
            ExecutionExit::ReachedPc,
            15,
        ),
    ] {
        machine.restore(&snapshot);
        // Retire the real branch and delay slot before entering the NOP prefix.
        check_run(&mut machine, request, exit, 2 + nops);
        assert_eq!(machine.cpu.time.ticks(), start + 2 + nops);
        assert_eq!(machine.cpu.pc, VirtualAddress(LOOP.0 + 4 * nops));
        assert_eq!(machine.cpu.delay_slot, None);
        assert_eq!(machine.cpu.register(2), Some(1));
    }
}

#[test]
fn cached_nop_prefix_preserves_nonzero_cached_instruction() {
    let mut machine = warm_to_branch(0x2463_0001); // addiu $3, $3, 1
    let word = PHYSICAL.0 as usize + PATCH_INDEX * 4;
    machine.ram[word..word + 4].fill(0);
    let start = machine.cpu.time.ticks();
    assert_eq!(machine.cpu.register(3), Some(1));

    // Retire the branch and slot, all 29 body instructions, and the branch and slot again.
    check_run(
        &mut machine,
        request(33),
        ExecutionExit::BudgetExhausted,
        33,
    );
    assert_eq!(machine.cpu.time.ticks(), start + 33);
    assert_eq!(machine.cpu.pc, LOOP);
    assert_eq!(machine.cpu.delay_slot, None);
    assert_eq!(machine.cpu.register(2), Some(2));
    assert_eq!(machine.cpu.register(3), Some(2));
}

#[cfg(feature = "native-cpu")]
#[test]
fn short_padded_backedge_still_enters_native_code() {
    let mut words = [0u32; 18];
    words[15] = 0x2442_ffff; // addiu $2, $2, -1
    words[16] = 0x1440_ffef; // bne $2, $zero, LOOP
    let bytes: Vec<_> = words.into_iter().flat_map(u32::to_be_bytes).collect();
    let mut machine = Machine::load_kernel_test_program(PHYSICAL, LOOP, &bytes).unwrap();
    machine.cop0.as_mut().unwrap().config |= 1;
    machine.cpu.gpr[2] = 10;
    let mut engine = native::NativeCpu::default();
    let report = machine.run_native(request(180), &mut engine);
    assert_eq!(report.retired, 180);
    assert_eq!(machine.cpu.register(2), Some(0));
    assert_eq!(machine.cpu.pc, VirtualAddress(LOOP.0 + 72));
    assert_eq!(engine.stats().retired, 9 * 18, "{:?}", engine.stats());
}
