// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::rsp::Rsp;

const COUNT: u32 = 0xffff_ffc0;
const WORDS: u64 = 30;
// At residue 1 the STATUS, PC, DMEM and IMEM loads issue at lap
// offsets 1, 23, 62 and 99. Only IMEM meets the long return phase.
// Each local result and the first Count sample have an immediate
// consumer. The full 147-clock lap preserves the opening phase.
const PERIOD: u64 = WORDS + 21 + 38 + 27 + 28 + 3;
// All the waits and 13 issues have passed at the second MFC0.
const SAMPLE: u64 = 13 + PERIOD - WORDS;

fn program() -> [u32; 33] {
    let mut p = [0; 33];
    p[..14].copy_from_slice(&[
        0x2409_0003, // addiu t1, zero, 3
        0x8d6a_0010, // lw t2, SP_STATUS(t3)
        0x8dac_0000, // lw t4, SP_PC(t5)
        0x8dee_0000, // lw t6, DMEM(t7)
        0x31ce_000f, // andi t6, t6, 15
        0x4010_4800, // mfc0 s0, Count
        0x0230_8023, // subu s0, s1, s0
        0x1a00_0005, // blez s0, expired
        0x2410_0009, // addiu s0, zero, 9
        0x0c00_0118, // jal word 16
        0,
        0x1520_fff4, // bne t1, zero, word 0
        0x0240_9025, // or s2, s2, zero
        0x2409_0000, // expired: addiu t1, zero, 0
    ]);
    p[16..23].copy_from_slice(&[
        0x8df5_1000, // lw s5, IMEM(t7)
        0x26b5_0001, // addiu s5, s5, 1
        0x4013_4800, // mfc0 s3, Count
        0x8d14_0004, // lw s4, 4(t0)
        0xad13_0000, // sw s3, 0(t0)
        0x0280_b025, // or s6, s4, zero
        0x2413_0011, // addiu s3, zero, 17
    ]);
    p[31] = 0x03e0_0008; // jr ra
    p
}

fn warm(p: [u32; 33]) -> Machine {
    let code: Vec<_> = p.into_iter().flat_map(u32::to_be_bytes).collect();
    let mut m = Machine::load_kernel_test_program(CODE, LOOP_PC, &code).unwrap();
    m.cop0.as_mut().unwrap().config |= 1;
    m.cpu_stall = Some(Default::default());
    let mut rsp = Rsp::default();
    rsp.enable_cpu_clock();
    assert!(rsp.write_reg(PhysicalAddress(0x0408_0000), 4));
    assert!(rsp.write_local_word(PhysicalAddress(0x0400_0000), 0x7654_321a));
    assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000), 0x8000_0000));
    m.rsp = Some(rsp);
    m.ram[0x2000..0x2008].copy_from_slice(&ORIGINAL);
    m.cpu.gpr[8] = ADDRESS.0;
    m.cpu.gpr[11] = 0xffff_ffff_a404_0000;
    m.cpu.gpr[13] = 0xffff_ffff_a408_0000;
    m.cpu.gpr[15] = 0xffff_ffff_a400_0000;
    m.cpu.gpr[17] = 50_000;
    assert_eq!(m.run_integer_ir(budget(WORDS)).run.retired, WORDS);
    assert_eq!(m.cpu.pc, LOOP_PC);
    assert_eq!(m.cpu_stall.unwrap().pending, 0);
    // Start the warmed test at a fixed RCP phase, independent of the
    // cold cache fills. The Count write also starts a new divider.
    m.cpu.time = GuestTime::from_ticks(1024);
    let cop0 = m.cop0.as_mut().unwrap();
    cop0.write_cartridge_count(COUNT, m.cpu.time);
    assert!(cop0.write_word(11, 0x7000_0000, m.cpu.time));
    m
}

fn check_stamp(m: &Machine, iteration: u64) {
    // Count wraps and holds for two clocks after the write. An odd
    // iteration length changes the phase on every pass.
    let age = PERIOD * (iteration - 1) + SAMPLE;
    let value = COUNT.wrapping_add(((age - 2) / 2) as u32);
    let mut expected = ORIGINAL;
    expected[..4].copy_from_slice(&value.to_be_bytes());
    check_dirty(m, &expected);
    assert_eq!(m.observe_bytes(DATA, 8), Some(ORIGINAL.as_slice()));
}

#[test]
fn timed_poll_short_caller_requires_a_link_back_to_the_branch() {
    let mut m = warm(program());
    let slot = crate::DelaySlot {
        branch_pc: VirtualAddress(LOOP_PC.0 + 11 * 4),
        resume_pc: LOOP_PC,
    };
    m.idle_hint = false;
    m.completed_slot_hint(slot, program()[12]);
    assert!(m.idle_hint);
    // The same ADDIU head and SPECIAL slot also occur on arithmetic
    // loops. Avoid probing the entire body on every such backedge.
    m.cpu.gpr[31] = LOOP_PC.0 - 4;
    m.completed_slot_hint(slot, program()[12]);
    assert!(!m.idle_hint);
}

#[test]
fn timed_poll_retries_a_changing_caller_without_remembering_a_skip() {
    use crate::reference::poll::Probes;

    let mut m = warm(program());
    m.device_deadlines = m.next_device_deadlines();
    let req = budget(10_000);
    let mut probes = Probes::default();
    // The callee overwrites s6. A different entry value defeats the proof.
    m.cpu.gpr[22] ^= 1;
    let changing = m.state_digest();
    assert_eq!(probes.try_skip(&mut m, &req, 0), 0);
    assert_eq!(m.state_digest(), changing);
    m.cpu.gpr[22] ^= 1;
    assert!(m.cached_poll_cost(&req, 500).is_some());
    let now = m.cpu.time.ticks();
    m.idle_hint = true;
    assert!(!probes.take_hint(&mut m));
    assert!(!m.idle_hint);
    // Another PC and a new run request each qualify independently.
    let mut other = copy(&m);
    other.cpu.pc = VirtualAddress(LOOP_PC.0 + 4);
    other.idle_hint = true;
    assert!(probes.take_hint(&mut other));
    let mut fresh = copy(&m);
    assert_eq!(fresh.run(budget(500)).retired, 500);
    assert!(fresh.idle_ticks_skipped() >= WORDS);

    m.cpu.time = GuestTime::from_ticks(now + 8191);
    m.idle_hint = true;
    assert!(!probes.take_hint(&mut m));
    m.cpu.time = GuestTime::from_ticks(now + 8192);
    m.idle_hint = true;
    assert!(probes.take_hint(&mut m));
    m.device_deadlines = m.next_device_deadlines();
    assert!(probes.try_skip(&mut m, &req, 1) > 0);
    // Even immediately after success the next probe must recheck the watch.
    m.cop0.as_mut().unwrap().watch_lo = DATA.0 | 1;
    m.idle_hint = true;
    assert!(probes.take_hint(&mut m));
    assert_eq!(probes.try_skip(&mut m, &req, 2), 0);

    let mut m = warm(program());
    let mut probes = Probes::default();
    m.device_deadlines = m.next_device_deadlines();
    m.device_deadlines.idle = m.cpu.time.ticks() + 100;
    assert_eq!(probes.try_skip(&mut m, &req, 0), 0);
    m.device_deadlines = m.next_device_deadlines();
    m.idle_hint = true;
    assert!(probes.take_hint(&mut m));
    assert!(probes.try_skip(&mut m, &req, 1) > 0);
}

#[test]
fn timed_poll_keeps_only_the_final_count_in_the_dirty_line() {
    let before = warm(program());
    for n in [2, 3, 9, 32] {
        let mut m = copy(&before);
        let mut stepped = copy(&before);
        let deadline = before.cpu.time.ticks() + n * PERIOD;
        let req = RunRequest {
            event_at: Some(GuestTime::from_ticks(deadline + 1)),
            ..budget(10_000)
        };
        m.device_deadlines = m.next_device_deadlines();
        assert_eq!(
            stepped.run_integer_ir(budget(n * WORDS)).run.retired,
            n * WORDS
        );
        assert_eq!(stepped.cpu.time.ticks(), deadline);
        check_stamp(&stepped, n);
        assert_eq!(m.skip_idle_loop(&req, 0), n * WORDS);
        assert_eq!(m.cpu.time.ticks(), deadline);
        assert_eq!(m.idle_ticks_skipped(), n * WORDS);
        assert_eq!(m.stall_ticks_skipped(), n * (PERIOD - WORDS));
        check_stamp(&m, n);
        assert_eq!(m.state_digest(), stepped.state_digest());
    }
}

#[test]
fn timed_poll_keeps_a_first_long_read_outside_the_repeating_pair() {
    let mut p = program();
    p[2] = 0x314a_0003; // andi t2, t2, 3 immediately after SP_STATUS
    let mut before = warm(p);
    // Start two ticks after writing Count, at residue 0. Four
    // interlocks and three short reads give 109 ticks. The first
    // status read is long, then the IMEM read is long every other
    // lap starting on lap two. The final stamp precedes the end of
    // its lap by 17 issues without any further stalls.
    const START: u64 = 1026;
    before.cpu.time = GuestTime::from_ticks(START);
    let pair = 110 + 109;
    for (limit, laps, elapsed) in [
        (110 + pair, 2, 220),
        (110 + pair + 1, 3, 110 + pair),
        (220 + 7 * pair, 15, 110 + 7 * pair),
        (220 + 7 * pair + 1, 16, 220 + 7 * pair),
    ] {
        let mut m = copy(&before);
        m.device_deadlines = m.next_device_deadlines();
        let request = RunRequest {
            event_at: Some(GuestTime::from_ticks(START + limit)),
            ..budget(10_000)
        };
        assert_eq!(m.skip_idle_loop(&request, 0), laps * WORDS);
        assert_eq!(m.cpu.time.ticks(), START + elapsed);
        let mut expected = ORIGINAL;
        expected[..4].copy_from_slice(
            &COUNT
                .wrapping_add(((elapsed - 17) / 2) as u32)
                .to_be_bytes(),
        );
        check_dirty(&m, &expected);
        let mut stepped = copy(&before);
        assert_eq!(
            stepped.run_integer_ir(budget(laps * WORDS)).run.retired,
            laps * WORDS
        );
        assert_eq!(m.state_digest(), stepped.state_digest());
    }
}

#[test]
fn timed_poll_resumes_inside_a_status_wait_before_expiry() {
    let mut initial = warm(program());
    let start = initial.cpu.time.ticks();
    // The first Count sample in iteration 14 occurs after 5 issues,
    // two register waits, one DMEM wait and the ANDI interlock.
    let due = 13 * PERIOD + 5 + 21 + 38 + 27 + 1;
    initial.cpu.gpr[17] = u64::from(COUNT.wrapping_add(((due - 2) / 2) as u32));
    let at = GuestTime::from_ticks(start + 11 * PERIOD + 12);
    let req = RunRequest {
        event_at: Some(at),
        ..budget(10_000)
    };
    let mut stepped = copy(&initial);
    let expected = stepped.run_integer_ir(req).run;
    assert_eq!(expected.exit, ExecutionExit::EventDue { at });
    assert_eq!(expected.retired, 11 * WORDS + 2);
    assert_eq!(stepped.cpu_stall.unwrap().pending, 11);
    for native in [false, true] {
        let mut m = copy(&initial);
        let outcome = if native {
            #[cfg(not(feature = "native-cpu"))]
            continue;
            #[cfg(feature = "native-cpu")]
            m.run_native(req, &mut Default::default())
        } else {
            m.run(req)
        };
        assert_eq!(outcome, expected);
        assert!(m.idle_ticks_skipped() >= WORDS);
        check_stamp(&m, 11);
        assert_eq!(m.state_digest(), stepped.state_digest());
        let mut resumed = copy(&m);
        let mut control = copy(&stepped);
        let rest = budget(2 * WORDS - 2 + 10);
        assert_eq!(resumed.run(rest), control.run_integer_ir(rest).run);
        assert_eq!(resumed.cpu.pc, VirtualAddress(LOOP_PC.0 + 14 * 4));
        assert_eq!(resumed.cpu.gpr[9], 0);
        check_stamp(&resumed, 13);
        assert_eq!(resumed.state_digest(), control.state_digest());
    }
}

#[test]
fn timed_poll_bounds_the_skip_even_when_the_request_runs_past_expiry() {
    let before = warm(program());
    for (until, laps) in [(4 * PERIOD - 2, 3), (4 * PERIOD, 4), (4 * PERIOD + 2, 4)] {
        let mut m = copy(&before);
        m.cpu.gpr[17] = u64::from(COUNT.wrapping_add(((until - 2) / 2) as u32));
        let mut scalar = copy(&m);
        m.device_deadlines = m.next_device_deadlines();
        assert_eq!(m.skip_idle_loop(&budget(2000), 0), laps * WORDS);
        for _ in 0..laps * WORDS {
            assert_eq!(scalar.run(budget(1)).retired, 1);
        }
        check_stamp(&m, laps);
        assert_eq!(m.state_digest(), scalar.state_digest());
        // The sample 92 clocks into lap five sees the expired deadline.
        let rest = budget((4 - laps) * WORDS + 10);
        assert_eq!(m.run(rest), scalar.run_integer_ir(rest).run);
        assert_eq!(m.cpu.pc, VirtualAddress(LOOP_PC.0 + 14 * 4));
        check_stamp(&m, 4);
        assert_eq!(m.state_digest(), scalar.state_digest());
    }
}

#[test]
fn timed_poll_rejects_escaping_samples_and_overlapping_accesses() {
    for (case, index, word) in [
        ("deadline result survives the slot", 8, 0),
        ("earlier LW", 19, 0x8d14_0000),
        ("earlier LD", 19, 0xdd14_0000),
        ("later LHU", 23, 0x9517_0002),
        ("second SW", 21, 0xad13_0008),
        ("arithmetic use", 21, 0x3673_0000), // ori s3, s3, 0
        ("live at backedge", 22, 0),
    ] {
        let mut p = program();
        p[index] = word;
        // Kill the alias loads. A register mismatch alone would also
        // reject them, masking a missing cache overlap check.
        p[24] = 0x2414_0000;
        p[25] = 0x2416_0000;
        p[26] = 0x2417_0000;
        let mut m = warm(p);
        if index == 8 {
            m.cpu.gpr[16] = u64::from(50_000u32.wrapping_sub(COUNT));
        } else if index == 22 {
            m.cpu.gpr[19] = COUNT as i32 as i64 as u64;
        }
        check_refusal(&mut m, case);
    }
    // Without the intervening load the SW would owe a Count interlock
    // before s3 is overwritten. The ordinary timed poll has a gap.
    let mut adjacent = program();
    adjacent[19] = adjacent[20];
    adjacent[20] = 0;
    check_refusal(&mut warm(adjacent), "immediate SW of Count");
    let mut m = warm(program());
    m.dcache = None;
    m.cached_data_line(ADDRESS, DATA, crate::Access::Load)
        .unwrap();
    check_refusal(&mut m, "timestamp would dirty a clean line");
    for delta in [0, 1, 0x8000_0000, u32::MAX] {
        let mut m = warm(program());
        m.cpu.gpr[17] = u64::from(COUNT.wrapping_add(delta));
        check_refusal(&mut m, "no full period before expiry");
    }
}

#[test]
fn timed_poll_leaves_a_recent_status_write_to_ordinary_execution() {
    let mut m = warm(program());
    m.sp_status_write.post(m.cpu.time.ticks() - 1);
    check_refusal(&mut m, "first status read has extra service");
    let mut stepped = copy(&m);
    assert_eq!(m.run(budget(WORDS)).retired, WORDS);
    m.device_deadlines = m.next_device_deadlines();
    let skipped = m.skip_idle_loop(&budget(500), 0);
    assert!(skipped >= WORDS);
    let n = WORDS + skipped;
    assert_eq!(stepped.run_integer_ir(budget(n)).run.retired, n);
    assert_eq!(m.state_digest(), stepped.state_digest());
}

#[test]
fn timed_poll_leaves_the_dmem_turnaround_to_ordinary_execution() {
    // One CPU-issued beat rewrites the polled DMEM word with its own
    // value on the tick that ends at the loop head. The RSP and DMA are
    // idle, but the turnaround is still open, so the projection declines
    // (conservatively: this lap's DMEM load issues after it closes) and
    // ordinary execution agrees with a projection started after it.
    let before = warm(program());
    let mut m = copy(&before);
    m.ram[0x3000..0x3004].copy_from_slice(&0x7654_321a_u32.to_be_bytes());
    let now = m.cpu.time.ticks();
    let rsp = m.rsp.as_mut().unwrap();
    for (offset, value) in [(0, 0), (4, 0x3000), (8, 7)] {
        assert!(rsp.write_reg(PhysicalAddress(0x0404_0000 + offset), value));
    }
    while rsp.dma_active() {
        let layout = || crate::ri::RdramMap::Linear(0x80_0000);
        rsp.advance_dma(now, &mut m.ram, None, layout, None);
    }
    assert_ne!(rsp.dmem_turnaround(now), 0);
    check_refusal(&mut m, "DMEM turnaround after the final beat");
    let mut stepped = copy(&m);
    assert_eq!(m.run(budget(WORDS)).retired, WORDS);
    m.device_deadlines = m.next_device_deadlines();
    let skipped = m.skip_idle_loop(&budget(500), 0);
    assert!(skipped >= WORDS);
    let n = WORDS + skipped;
    assert_eq!(stepped.run_integer_ir(budget(n)).run.retired, n);
    assert_eq!(m.state_digest(), stepped.state_digest());
}

#[test]
fn timed_poll_requires_idle_unwatched_side_effect_free_sp_reads() {
    let before = warm(program());
    for addr in [0x0404_0010, 0x0408_0000, 0x0400_0000, 0x0400_1000] {
        let mut m = copy(&before);
        m.cop0.as_mut().unwrap().watch_lo = addr | 2;
        check_refusal(&mut m, "watched SP word");
    }
    let mut p = program();
    p[1] = 0x8d6a_001c; // lw t2, SP_SEMAPHORE(t3)
    let mut m = warm(p);
    let semaphore = PhysicalAddress(0x0404_001c);
    assert!(m.rsp.as_mut().unwrap().write_reg(semaphore, 0));
    check_refusal(&mut m, "semaphore read sets the bit");
    assert_eq!(m.rsp.as_mut().unwrap().read_reg(semaphore), Some(0));

    for (addr, command) in [(Rsp::SP_STATUS, 1), (PhysicalAddress(0x0404_0008), 0xff)] {
        let mut m = copy(&before);
        assert!(m.rsp.as_mut().unwrap().write_reg(addr, command));
        assert!(m.rsp_or_dma_active());
        assert!(m.cached_poll_cost(&budget(500), 500).is_none());
    }
}

#[test]
fn active_poll_caller_checks_count_expiry_and_commits_only_the_last_stamp() {
    let mut p = program();
    p[2] = 0x8d6c_0010; // lw t4, SP_STATUS(t3)
    p[3] = 0;
    p[16..18].fill(0);
    let mut m = warm(p);
    assert!(m.rsp.as_mut().unwrap().write_reg(Rsp::SP_STATUS, 5));
    // Both status reads add 21 clocks on lap one, but on lap two
    // the second costs 22. With the Count interlock the laps alternate
    // between 73 and 74 clocks. The deadline hits the first sample
    // of lap nine, after Count wraps.
    let pair = 73 + 74;
    let due = 4 * pair + 5 + 2 * 21;
    m.cpu.gpr[17] = u64::from(COUNT.wrapping_add(((due - 2) / 2) as u32));
    let now = m.cpu.time.ticks();
    let request = RunRequest {
        event_at: Some(GuestTime::from_ticks(now + 4 * pair + 10 + 2 * 21 + 1)),
        ..budget(2000)
    };
    let mut stepped = copy(&m);
    let expected = stepped.run_integer_ir(request).run;
    assert_eq!(expected.retired, 8 * WORDS + 10);
    check_run(&mut m, request, expected);
    assert_eq!(m.idle_ticks_skipped(), 7 * WORDS);
    assert_eq!(m.cpu.pc, VirtualAddress(LOOP_PC.0 + 14 * 4));
    assert_eq!(m.cpu.gpr[9], 0);
    let sample = 3 * pair + 73 + 13 + 21 + 22 + 1;
    let value = COUNT.wrapping_add(((sample - 2) / 2) as u32);
    let mut bytes = ORIGINAL;
    bytes[..4].copy_from_slice(&value.to_be_bytes());
    check_dirty(&m, &bytes);
    assert_eq!(m.state_digest(), stepped.state_digest());
}
