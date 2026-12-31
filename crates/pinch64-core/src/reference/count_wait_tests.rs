// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::{GuestTime, rsp::Rsp, vi::Vi};

const PHYSICAL: PhysicalAddress = PhysicalAddress(0x1000);
const LOOP: VirtualAddress = VirtualAddress(0xffff_ffff_8000_1000);
const BRANCH: VirtualAddress = VirtualAddress(LOOP.0 + 12);
const SLOT: VirtualAddress = VirtualAddress(LOOP.0 + 16);
const AFTER: VirtualAddress = VirtualAddress(LOOP.0 + 20);
const WORDS: [u32; 5] = [
    0x4002_4800, // mfc0 $2, Count
    0x0043_1023, // subu $2, $2, $3
    0x0044_102b, // sltu $2, $2, $4
    0x1440_fffc, // bne $2, $zero, LOOP
    0,
];

fn setup(words: [u32; 5], start: u64, count: u32, limit: u64) -> Machine {
    let program: Vec<_> = words.into_iter().flat_map(u32::to_be_bytes).collect();
    let mut machine = Machine::load_kernel_test_program(PHYSICAL, LOOP, &program).unwrap();
    machine.cpu.time = GuestTime::from_ticks(start);
    machine.cpu.gpr[3] = u64::from(count);
    machine.cpu.gpr[4] = limit;
    let cop0 = machine.cop0.as_mut().unwrap();
    cop0.config |= 1; // Cached KSEG0.
    cop0.count_offset = count.wrapping_sub((start / 2) as u32);
    cop0.compare = count.wrapping_add(1000);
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
    let mut control = Machine::new(LOOP);
    control.restore(&machine.snapshot());
    let expected = RunReport { exit, retired };
    assert_eq!(control.run_integer_ir(request).run, expected);
    assert_eq!(machine.run(request), expected);
    assert_eq!(machine.state_digest(), control.state_digest());
}

fn warm_cartridge_wait(start: u64) -> Machine {
    let mut machine = setup(WORDS, start, 0xffff_fff7, 13);
    machine.cpu_stall = Some(Default::default());
    let line = PHYSICAL.0 as usize;
    let bytes = machine.ram[line..line + LINE_BYTES].try_into().unwrap();
    machine
        .icache
        .get_or_insert_with(Box::default)
        .fill(LOOP, PHYSICAL, bytes);
    machine
}

#[test]
fn cartridge_wait_counts_six_clocks_but_five_retirements() {
    for start in [20, 21] {
        // The fifth MFC0 samples base + 12 = 3, across Count wrap.
        // Its consumer must wait one more tick in either divider phase.
        for (offset, pending) in [(25, 1), (26, 0)] {
            let mut machine = warm_cartridge_wait(start);
            let at = GuestTime::from_ticks(start + offset);
            let run = RunRequest {
                event_at: Some(at),
                ..request(80)
            };
            check_run(&mut machine, run, ExecutionExit::EventDue { at }, 21);
            assert!(machine.stall_ticks_skipped() > 0);
            assert_eq!(machine.cpu_stall.unwrap().pending, pending);
            assert_eq!(machine.cpu.time, at);
            assert_eq!(machine.cpu.pc, VirtualAddress(LOOP.0 + 4));
            assert_eq!(machine.cpu.register(2), Some(3));
        }

        // 0, 3, 6, 9, 12, 15: the sixth sample ends the wait.
        let mut machine = warm_cartridge_wait(start);
        let run = RunRequest {
            stop_at: Some(AFTER),
            ..request(80)
        };
        check_run(&mut machine, run, ExecutionExit::ReachedPc, 30);
        assert!(machine.idle_ticks_skipped() > 0);
        assert_eq!(machine.cpu.time.ticks(), start + 36);
        assert_eq!(machine.cpu.register(2), Some(0));
        let cop0 = machine.cop0.as_ref().unwrap();
        assert_eq!(cop0.read_word(1, machine.cpu.time, false), Some(1)); // Random
    }
}

#[test]
fn compare_during_a_cartridge_wait_interlock_interrupts_before_subu() {
    let mut machine = warm_cartridge_wait(20);
    let cop0 = machine.cop0.as_mut().unwrap();
    cop0.status = 0x8001;
    cop0.compare = 4; // Base + 13, at the end of the fifth interlock.
    check_run(
        &mut machine,
        request(80),
        ExecutionExit::InterruptDelivered,
        21,
    );
    assert!(machine.stall_ticks_skipped() > 0);
    assert_eq!(machine.cpu.time.ticks(), 46);
    assert_eq!(machine.cpu.register(2), Some(3));
    let cop0 = machine.cop0.as_ref().unwrap();
    assert_eq!(cop0.epc, VirtualAddress(LOOP.0 + 4));
    assert_eq!(cop0.cause & 0x8000_8000, 0x8000);
}

#[test]
fn count_wait_preserves_each_request_phase_and_count_wrap() {
    // At tick start + 20, the fifth MFC0 samples base + 10 in both clock phases.
    for (start, base, sample, expiry) in [
        (20, 0x7fff_fff7, 0xffff_ffff_8000_0001, 35),
        (21, 0xffff_fff7, 1, 30),
    ] {
        for (phase, value) in [1, sample, 10, 1, 1].into_iter().enumerate() {
            let mut machine = setup(WORDS, start, base, 13);
            let retired = 20 + phase as u64;
            let at = GuestTime::from_ticks(start + retired);
            let mut run = request(retired);
            let exit = if phase == 4 {
                run.event_at = Some(at);
                ExecutionExit::EventDue { at }
            } else {
                ExecutionExit::BudgetExhausted
            };
            check_run(&mut machine, run, exit, retired);
            assert!(machine.idle_ticks_skipped() > 0);
            assert_eq!(machine.cpu.time, at);
            assert_eq!(machine.cpu.pc, VirtualAddress(LOOP.0 + 4 * phase as u64));
            assert_eq!(machine.cpu.register(2), Some(value));
            assert_eq!(
                machine.cpu.delay_slot,
                (phase == 4).then_some(DelaySlot {
                    branch_pc: BRANCH,
                    resume_pc: LOOP,
                })
            );
        }

        // The first sample at least 13 Count increments later is on
        // iteration seven from an even start or iteration six from an odd start.
        let mut machine = setup(WORDS, start, base, 13);
        let run = RunRequest {
            stop_at: Some(AFTER),
            ..request(80)
        };
        check_run(&mut machine, run, ExecutionExit::ReachedPc, expiry);
        assert!(machine.idle_ticks_skipped() > 0);
        assert_eq!(machine.cpu.time.ticks(), start + expiry);
        assert_eq!(machine.cpu.register(2), Some(0));
        assert_eq!(machine.cpu.pc, AFTER);
        assert_eq!(machine.cpu.delay_slot, None);
    }
}

#[test]
fn count_wait_delivers_compare_in_the_real_branch_phase() {
    for (start, delay_slot) in [(20, true), (21, false)] {
        let mut machine = setup(WORDS, start, 100, 80);
        let cop0 = machine.cop0.as_mut().unwrap();
        cop0.status = 0x8001; // IE and IM7.
        cop0.compare = 117;

        check_run(
            &mut machine,
            request(80),
            ExecutionExit::InterruptDelivered,
            54 - start,
        );
        assert!(machine.idle_ticks_skipped() > 0);
        assert_eq!(machine.cpu.time.ticks(), 54);
        let cop0 = machine.cop0.as_ref().unwrap();
        assert_eq!(cop0.epc, BRANCH);
        assert_eq!(cop0.cause >> 31, u32::from(delay_slot));
        assert_eq!(cop0.cause & 0x8000, 0x8000);
    }
}

#[test]
fn count_wait_respects_an_odd_count_origin_and_timer_deadline() {
    // The write at 19 places the first increment at 23. Compare=117
    // arrives at tick 55, in the delay slot of iteration seven.
    let mut machine = setup(WORDS, 21, 100, 80);
    let cop0 = machine.cop0.as_mut().unwrap();
    cop0.write_cartridge_count(100, GuestTime::from_ticks(19));
    cop0.status = 0x8001;
    cop0.compare = 117;
    check_run(
        &mut machine,
        request(80),
        ExecutionExit::InterruptDelivered,
        34,
    );
    assert!(machine.idle_ticks_skipped() > 0);
    assert_eq!(machine.cpu.time.ticks(), 55);
    let cop0 = machine.cop0.as_ref().unwrap();
    assert_eq!(cop0.epc, BRANCH);
    assert_eq!(cop0.cause >> 31, 1);
    assert_eq!(cop0.cause & 0x8000, 0x8000);
}

#[test]
fn count_wait_services_the_vi_deadline_before_the_slot() {
    let mut vi = Vi::cartridge(crate::Television::Ntsc);
    vi.write(0, 2); // Enable VI.
    vi.write(3, 2); // Interrupt on line 1.
    vi.write(6, 0x20d); // Progressive NTSC field.
    let first_line = vi.next_line_tick();
    let mut machine = setup(WORDS, first_line - 24, 100, 80);
    machine.vi = Some(vi);
    let mi = machine.mi.get_or_insert_with(Default::default);
    assert!(mi.write_word(PhysicalAddress(0x0430_000c), 0x0080)); // Unmask VI.
    machine.cop0.as_mut().unwrap().status = 0x0401; // IE and IM2.

    check_run(
        &mut machine,
        request(80),
        ExecutionExit::InterruptDelivered,
        24,
    );
    assert!(machine.idle_ticks_skipped() > 0);
    assert_eq!(machine.cpu.time.ticks(), first_line);
    assert!(machine.vi.as_ref().unwrap().interrupt_pending());
    let cop0 = machine.cop0.as_ref().unwrap();
    assert_eq!(cop0.epc, BRANCH);
    assert_eq!(cop0.cause >> 31, 1);
}

#[test]
fn count_wait_respects_stop_and_declines_aliased_operands() {
    let mut stopped = setup(WORDS, 20, 100, 80);
    let run = RunRequest {
        stop_at: Some(SLOT),
        ..request(80)
    };
    check_run(&mut stopped, run, ExecutionExit::ReachedPc, 4);
    assert_eq!(stopped.idle_ticks_skipped(), 0);
    assert_eq!(stopped.cpu.delay_slot.unwrap().resume_pc, LOOP);

    let mut words = WORDS;
    words[1] = 0x0042_1023; // subu $2, $2, $2 always makes the difference zero.
    let mut aliased = setup(words, 20, 0, 80);
    check_run(
        &mut aliased,
        request(40),
        ExecutionExit::BudgetExhausted,
        40,
    );
    assert_eq!(aliased.idle_ticks_skipped(), 0);
    assert_eq!(aliased.cpu.register(2), Some(1));
}

#[test]
fn count_wait_declines_while_the_rsp_is_running() {
    let mut machine = setup(WORDS, 20, 100, 80);
    let mut rsp = Rsp::default();
    rsp.enable_cpu_clock();
    let microcode = [0x2421_0001, 0xac01_0000, 0x1000_fffd, 0]; // Increment, store, loop.
    for (index, word) in microcode.into_iter().enumerate() {
        assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000 + 4 * index as u32), word));
    }
    assert!(rsp.write_reg(Rsp::SP_STATUS, 1));
    machine.rsp = Some(rsp);

    check_run(
        &mut machine,
        request(40),
        ExecutionExit::BudgetExhausted,
        40,
    );
    assert_eq!(machine.idle_ticks_skipped(), 0);
    let rsp = machine.rsp.as_ref().unwrap();
    assert!(!rsp.cpu_clock_idle());
    assert!(rsp.read_local_word(PhysicalAddress(0x0400_0000)).unwrap() > 0);
}

#[test]
fn count_wait_uses_current_cached_words() {
    let mut machine = setup(WORDS, 20, 100, 13);
    assert_eq!(machine.run_integer_ir(request(5)).run.retired, 5);
    assert_eq!(machine.cpu.pc, LOOP);
    let slot = PHYSICAL.0 as usize + 16;
    let patch = 0x24a5_0001u32; // addiu $5, $5, 1
    machine.ram[slot..slot + 4].copy_from_slice(&patch.to_be_bytes());
    let run = RunRequest {
        stop_at: Some(AFTER),
        ..request(80)
    };
    let snapshot = machine.snapshot();

    check_run(&mut machine, run, ExecutionExit::ReachedPc, 30);
    let skipped = machine.idle_ticks_skipped();
    assert!(skipped > 0);
    assert_eq!(machine.cpu.register(5), Some(0));

    machine.restore(&snapshot);
    machine
        .icache
        .as_mut()
        .unwrap()
        .hit_invalidate(LOOP, PHYSICAL);
    check_run(&mut machine, run, ExecutionExit::ReachedPc, 30);
    assert_eq!(machine.idle_ticks_skipped(), skipped);
    assert_eq!(machine.cpu.register(5), Some(6));
}
