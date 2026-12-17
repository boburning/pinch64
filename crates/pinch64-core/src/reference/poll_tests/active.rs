// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::rsp::Rsp;

const STATUS: u64 = 0xffff_ffff_a404_0010;
const START: u64 = 302;

// The fourth issue samples SP_STATUS at clock residue 2. JR uses only
// ra, so LW owes 21 clocks and each lap takes 30. The link points one
// word before the branch.
fn caller(slot: u32) -> Machine {
    let program: Vec<u8> = [
        0x2404_0001, // addiu a0, zero, 1
        0x0c00_0110, // jal 0x80000440
        0x0160_2821, // addu a1, t3, zero
        0x0044_7024, // and t6, v0, a0
        0x11c0_fffb, // beq t6, zero, loop
        slot,
        0,
        0,
        0x8ca2_0010, // lw v0, 16(a1)
        0x03e0_0008, // jr ra
        0,
    ]
    .into_iter()
    .flat_map(u32::to_be_bytes)
    .collect();
    let mut m = Machine::load_kernel_test_program(CODE, LOOP_PC, &program).unwrap();
    m.cop0.as_mut().unwrap().config |= 1;
    let mut rsp = Rsp::default();
    assert!(rsp.write_reg(Rsp::SP_STATUS, 5));
    m.rsp = Some(rsp);
    m.cpu.gpr[11] = STATUS - 16;
    // Warm both instruction lines with the RSP still manually clocked.
    assert_eq!(m.run_integer_ir(budget(9)).run.retired, 9);
    assert_eq!(m.cpu.pc, LOOP_PC);
    assert_eq!(m.cpu.gpr[31], LOOP_PC.0 + 12);
    m.cpu.gpr[15] = 0;
    m.cpu.time = GuestTime::from_ticks(START);
    m.cpu_stall = Some(Default::default());
    m.rsp.as_mut().unwrap().enable_cpu_clock();
    m
}

fn until(elapsed: u64) -> RunRequest {
    RunRequest {
        event_at: Some(GuestTime::from_ticks(START + elapsed)),
        ..budget(2000)
    }
}

#[test]
fn active_poll_caller_samples_before_break_and_resumes_with_its_debt() {
    let mut before = caller(0);
    // From 302 to 606 there are 404 - 201 = 203 RSP clocks.
    // BREAK at +304 lands exactly when LW retires on lap 11.
    assert!(
        before
            .rsp
            .as_mut()
            .unwrap()
            .write_local_word(PhysicalAddress(0x0400_1000 + 202 * 4), 0x0000_000d)
    );
    for (elapsed, retired, status, sample, debt) in [
        (303, 93, 0, 0, 0),
        (304, 94, 3, 0, 21),
        (305, 94, 3, 0, 20),
        (334, 103, 3, 3, 21),
        (360, 108, 3, 3, 0),
    ] {
        let mut m = copy(&before);
        let mut stepped = copy(&before);
        let request = until(elapsed);
        let expected = RunReport {
            exit: ExecutionExit::EventDue {
                at: request.event_at.unwrap(),
            },
            retired,
        };
        assert_eq!(stepped.run_integer_ir(request).run, expected);
        check_run(&mut m, request, expected);
        assert_eq!(m.cpu.time.ticks(), START + elapsed);
        assert_eq!(
            m.rsp.as_ref().unwrap().status_or_pc(Rsp::SP_STATUS),
            Some(status)
        );
        assert_eq!(m.cpu.gpr[2], sample);
        assert_eq!(m.cpu_stall.unwrap().pending, debt);
        assert_eq!(m.state_digest(), stepped.state_digest());
        // One lap observed, then exactly nine full laps before BREAK.
        assert_eq!(m.idle_ticks_skipped(), 9 * 9);
        let mut restored = copy(&m);
        let tail = budget(108 - retired);
        assert_eq!(restored.run(tail), stepped.run_integer_ir(tail).run);
        assert_eq!(restored.cpu.pc, VirtualAddress(LOOP_PC.0 + 24));
        assert_eq!(restored.state_digest(), stepped.state_digest());
    }
}

#[test]
fn active_poll_caller_rechecks_the_lead_and_every_sp_address() {
    let mut m = caller(0);
    let request = until(2000);
    assert!(m.cached_poll_cost(&request, 1000).is_none());
    m.rsp_lead.open(true, request.event_at);
    assert!(m.start_rsp_lead());
    m.device_deadlines = m.next_device_deadlines();
    // Keep a genuine status read in the caller. Replace the return slot
    // in the resident callee with another LW into t7, leaving RAM alone.
    // All local data is zero and SP_PC wraps to zero at the end of the
    // 1,536-tick lead. Matching a projected value does not permit the read.
    let pc = VirtualAddress(LOOP_PC.0 + 32);
    let physical = PhysicalAddress(CODE.0 + 32);
    let mut line = *m.icache.as_ref().unwrap().line_bytes(pc, physical).unwrap();
    line[8..12].copy_from_slice(&0x8d4f_0000u32.to_be_bytes()); // lw t7, 0(t2)
    let original = m.icache.as_mut().unwrap().fill(pc, physical, line);
    for address in [
        0xffff_ffff_a400_0000, // DMEM
        0xffff_ffff_a400_1000, // IMEM
        0xffff_ffff_a408_0000, // SP_PC
        0xffff_ffff_a404_001c, // semaphore
        STATUS + 1,
    ] {
        m.cpu.gpr[10] = address;
        assert!(m.cached_poll_cost(&request, 1000).is_none(), "{address:x}");
    }
    m.cpu.gpr[10] = 0xffff_ffff_a407_fff0;
    assert!(m.cached_poll_cost(&request, 1000).is_some());
    m.cop0.as_mut().unwrap().watch_lo = 0x0407_fff0 | 2;
    assert_eq!(m.skip_idle_loop(&request, 0), 0);
    m.cop0.as_mut().unwrap().watch_lo = 0;
    // Changing the return target must also invalidate the proof.
    line[4..8].copy_from_slice(&0x00c0_0008u32.to_be_bytes()); // jr a2
    m.icache.as_mut().unwrap().fill(pc, physical, line);
    m.cpu.gpr[6] = LOOP_PC.0 + 12;
    assert!(m.cached_poll_cost(&request, 1000).is_some());
    for target in [
        0xffff_ffff_8000_0800, // missing line
        0xffff_ffff_a000_042c, // uncached alias of the return
        LOOP_PC.0 + 31,        // unaligned, at the end of a resident line
    ] {
        m.cpu.gpr[6] = target;
        assert_eq!(m.skip_idle_loop(&request, 0), 0, "{target:x}");
    }
    m.icache.as_mut().unwrap().restore_line(pc, original);
    let through = m.rsp_lead.through();
    let laps = (through - START) / 30;
    assert_eq!(m.skip_idle_loop(&request, 0), laps * 9);
    assert_eq!(m.cpu.time.ticks(), START + laps * 30);
    assert_eq!(m.stall_ticks_skipped(), laps * 21);
    assert_eq!(m.skip_idle_loop(&request, 0), 0);
    m.catch_up_rsp_lead(false);
    m.rsp_lead.close();
}

#[test]
fn active_poll_caller_keeps_real_slot_work_and_stops_inside_the_call() {
    let mut m = caller(0x01e4_7821); // addu t7, t7, a0
    let mut stepped = copy(&m);
    let expected = stepped.run_integer_ir(until(20 * 30)).run;
    check_run(&mut m, until(20 * 30), expected);
    assert_eq!(m.idle_ticks_skipped(), 0);
    assert_eq!(m.cpu.gpr[15], 20);
    assert_eq!(m.state_digest(), stepped.state_digest());

    let mut m = caller(0);
    let request = RunRequest {
        stop_at: Some(VirtualAddress(LOOP_PC.0 + 32)),
        ..budget(2000)
    };
    check_run(
        &mut m,
        request,
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: 3,
        },
    );
    assert_eq!(m.cpu.time.ticks(), START + 3);
    assert_eq!(m.idle_ticks_skipped(), 0);
}

#[test]
fn active_poll_caller_takes_compare_after_the_uncached_wait() {
    let mut m = caller(0);
    let cop0 = m.cop0.as_mut().unwrap();
    cop0.status = 0x8001;
    cop0.cause &= !0x8000;
    cop0.count_origin = START;
    cop0.count_offset = 0;
    cop0.compare = 155; // Tick 310, inside lap 11's LW at 304.
    let mut stepped = copy(&m);
    let request = budget(2000);
    let expected = RunReport {
        exit: ExecutionExit::InterruptDelivered,
        retired: 94,
    };
    assert_eq!(stepped.run_integer_ir(request).run, expected);
    check_run(&mut m, request, expected);
    assert_eq!(m.cpu.time.ticks(), START + 304 + 21);
    assert_eq!(m.cop0.as_ref().unwrap().epc, VirtualAddress(LOOP_PC.0 + 36));
    assert_eq!(m.idle_ticks_skipped(), 9 * 9);
    assert_eq!(m.state_digest(), stepped.state_digest());
}

#[test]
fn active_poll_caller_uses_the_visible_callee_across_sp_dma() {
    let mut m = caller(0);
    // DMA replaces the return slot in RAM. Keep executing the cached copy
    // until invalidation, then observe the new slot. Repeat in reverse.
    for (replacement, counts) in [
        (0x01e4_7821u32, [0, 40]), // nop -> addu t7, t7, a0
        (0, [81, 81]),             // addu -> nop, after one more lap while draining
    ] {
        let rsp = m.rsp.as_mut().unwrap();
        assert!(rsp.write_local_word(PhysicalAddress(0x0400_0080), replacement));
        assert!(rsp.write_reg(PhysicalAddress(0x0404_0000), 0x80));
        assert!(rsp.write_reg(PhysicalAddress(0x0404_0004), 0x448));
        assert!(rsp.write_reg(PhysicalAddress(0x0404_000c), 7));
        // Let the beat land and return to the loop head first. The loop
        // polls SP_STATUS, so a lap sampled while DMA_BUSY was set makes
        // the first inspection miss, which defers the next one at this
        // site past the request. That path still matches stepping.
        let (mut early, mut stepped) = (copy(&m), copy(&m));
        let request = budget(40 * 9);
        let before = early.idle_ticks_skipped();
        assert_eq!(early.run(request), stepped.run_integer_ir(request).run);
        assert_eq!(early.state_digest(), stepped.state_digest());
        assert_eq!(
            early.idle_ticks_skipped(),
            before,
            "deferred after the miss"
        );
        while m.rsp.as_ref().unwrap().dma_active() || m.cpu.pc != LOOP_PC {
            assert_eq!(m.run_integer_ir(budget(1)).run.retired, 1);
        }
        for (refill, count) in [false, true].into_iter().zip(counts) {
            if refill {
                m.icache
                    .as_mut()
                    .unwrap()
                    .hit_invalidate(VirtualAddress(LOOP_PC.0 + 32), PhysicalAddress(0x440));
            }
            let mut stepped = copy(&m);
            let request = budget(40 * 9);
            let expected = stepped.run_integer_ir(request).run;
            let before = m.idle_ticks_skipped();
            let stable = m.cpu.gpr[15] == count;
            assert_eq!(m.run(request), expected);
            assert_eq!(
                m.observe_bytes(PhysicalAddress(0x448), 4),
                Some(replacement.to_be_bytes().as_slice())
            );
            assert_eq!(m.idle_ticks_skipped() > before, stable);
            assert_eq!(m.cpu.gpr[15], count);
            assert_eq!(m.state_digest(), stepped.state_digest());
        }
    }
}
