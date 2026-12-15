// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_8000_1000);
const DATA: VirtualAddress = VirtualAddress(0xffff_ffff_8000_2000);
const WORD: PhysicalAddress = PhysicalAddress(0x2000);

fn budget(instruction_budget: u64) -> RunRequest {
    RunRequest {
        stop_at: None,
        instruction_budget,
        event_at: None,
    }
}

/// Start with a warm instruction view and one resident data line.
fn warm(words: &[u32]) -> Machine {
    let code: Vec<_> = words.iter().copied().flat_map(u32::to_be_bytes).collect();
    let mut m = Machine::load_kernel_test_program(PhysicalAddress(0x1000), ENTRY, &code).unwrap();
    m.cop0.as_mut().unwrap().config |= 1;
    m.cpu.gpr[8] = DATA.0;
    for offset in (0..code.len()).step_by(LINE_BYTES) {
        m.fetch_instruction(VirtualAddress(ENTRY.0 + offset as u64))
            .unwrap();
    }
    m.cached_data_line(DATA, WORD, Access::Load).unwrap();
    m.cpu_stall = Some(Default::default());
    m.advance_tick(m.cpu.time, false);
    m
}

fn copy(m: &Machine) -> Machine {
    let mut other = Machine::new(ENTRY);
    other.restore(&m.snapshot());
    other
}

#[test]
fn dispatcher_counts_only_the_waits_it_consumes() {
    let mut guest = warm(&[
        0,
        0x0108_0019, // multu t0, t0
        0x0000_4812, // mflo t1
    ]);
    let mut control = copy(&guest);
    let report = guest.run(budget(3));
    assert_eq!(report.retired, 3);
    assert_eq!(guest.cpu.time.ticks(), 7);
    assert_eq!(guest.stall_ticks_skipped(), 4);
    assert_eq!(control.run_integer_ir(budget(3)).run, report);
    assert_eq!(control.stall_ticks_skipped(), 0);
    assert_eq!(guest.state_digest(), control.state_digest());
}

#[test]
fn dirty_bytes_and_interlocks_survive_a_cut_after_a_reload() {
    let mut guest = warm(&[
        0xfd09_0000, // sd t1, 0(t0)
        0x810a_0000, // lb t2, 0(t0)
        0x910b_0000, // lbu t3, 0(t0)
        0x850c_0002, // lh t4, 2(t0)
        0x950d_0002, // lhu t5, 2(t0)
        0x8d0e_0004, // lw t6, 4(t0)
        0x9d0f_0004, // lwu t7, 4(t0)
        0xdd10_0000, // ld s0, 0(t0)
        0xa109_0008, // sb t1, 8(t0)
        0xa509_000a, // sh t1, 10(t0)
        0xad09_000c, // sw t1, 12(t0)
        0xdd11_0008, // ld s1, 8(t0)
        0x0220_902d, // daddu s2, s1, zero
    ]);
    guest.cpu.gpr[9] = 0x80ee_fedc_89ab_cdef;
    let mut control = copy(&guest);
    let run = guest.run_resident::<false>(&budget(12), 0).unwrap();
    assert_eq!(run.retired, 12);
    assert_eq!(run.completed_slot, Ok(None));
    // Each store has a cached data successor. Only retirements advance
    // Random. The final load's dependent consumer still owes one clock.
    assert_eq!(guest.cpu.time.ticks(), 16);
    assert_eq!(guest.stall_ticks_skipped(), 4);
    assert_eq!(
        guest
            .cop0
            .as_ref()
            .unwrap()
            .read_word(1, guest.cpu.time, false),
        Some(19)
    );
    assert_eq!(guest.cpu_stall.unwrap().pending, 1);
    assert_eq!(
        &guest.cpu.gpr[10..18],
        &[
            0xffff_ffff_ffff_ff80,
            0x80,
            0xffff_ffff_ffff_fedc,
            0xfedc,
            0xffff_ffff_89ab_cdef,
            0x89ab_cdef,
            0x80ee_fedc_89ab_cdef,
            0xef00_cdef_89ab_cdef,
        ]
    );
    assert_eq!(&guest.ram[0x2000..0x2010], &[0; 16]);
    assert_eq!(control.run_integer_ir(budget(12)).run.retired, 12);
    assert_eq!(guest.state_digest(), control.state_digest());
    assert_eq!(guest.run(budget(1)), control.run_integer_ir(budget(1)).run);
    assert_eq!(guest.cpu.time.ticks(), 18);
    assert_eq!(guest.cpu.gpr[18], 0xef00_cdef_89ab_cdef);
    assert_eq!(guest.state_digest(), control.state_digest());
}

#[test]
fn overflow_in_a_slot_is_delivered_once_after_the_prefix() {
    let mut guest = warm(&[
        0x254a_0001, // addiu t2, t2, 1
        0x1000_0002, // b +2
        0x2129_0001, // addi t1, t1, 1
        0,
        0,
    ]);
    guest.cpu.gpr[9] = 0x7fff_ffff;
    let mut control = copy(&guest);
    let run = guest.run_resident::<false>(&budget(5), 0).unwrap();
    assert_eq!(run.retired, 2);
    assert_eq!(
        run.completed_slot,
        Err(ExecutionExit::ArithmeticOverflowDelivered)
    );
    let cop0 = guest.cop0.as_ref().unwrap();
    assert_eq!(cop0.epc, VirtualAddress(ENTRY.0 + 4));
    assert_eq!(cop0.cause, 0x8000_0030); // BD and exception 12
    assert_eq!(guest.cpu.gpr[9], 0x7fff_ffff);
    assert_eq!(guest.cpu.gpr[10], 1);
    assert_eq!(guest.cpu.time.ticks(), 2);
    assert_eq!(guest.cpu_stall.unwrap().pending, 5);
    assert_eq!(control.run_integer_ir(budget(5)).run.retired, 2);
    assert_eq!(guest.state_digest(), control.state_digest());
}

#[test]
fn count_interlock_and_annul_reach_compare_on_the_exact_clock() {
    let mut initial = warm(&[
        0,
        0x4009_4800, // mfc0 t1, Count (issue sample 0, surviving result 1)
        0x0120_5021, // addu t2, t1, zero
        0x5400_0001, // bnel zero, zero, +1
        0x240b_0001, // addiu t3, zero, 1 (annulled)
        0,
    ]);
    let cop0 = initial.cop0.as_mut().unwrap();
    cop0.compare = 3;
    cop0.status = 0x8001;
    // The timer fires on the annulled clock. Stop before every possible
    // resume, including with Count writeback or the annul still owed.
    for tick in 1..=6 {
        let mut guest = copy(&initial);
        let mut control = copy(&initial);
        let cut = RunRequest {
            event_at: Some(GuestTime::from_ticks(tick)),
            ..budget(20)
        };
        assert_eq!(guest.run(cut), control.run_integer_ir(cut).run);
        assert_eq!(guest.cpu.time.ticks(), tick);
        assert_eq!(guest.state_digest(), control.state_digest());
        let mut restored = copy(&guest);
        let report = restored.run(budget(20));
        assert_eq!(report, control.run_integer_ir(budget(20)).run);
        assert_eq!(report.exit, ExecutionExit::InterruptDelivered);
        assert_eq!(restored.cpu.time.ticks(), 6);
        assert_eq!(&restored.cpu.gpr[9..=11], &[1, 0, 0]);
        assert_eq!(
            restored.cop0.as_ref().unwrap().epc,
            VirtualAddress(ENTRY.0 + 20)
        );
        assert_eq!(restored.state_digest(), control.state_digest());
    }
}

#[test]
fn a_cop1_dependency_precedes_a_faulting_control_write() {
    let mut guest = warm(&[
        0x4624_1000, // add.d f0, f2, f4
        0x4624_0180, // add.d f6, f0, f4
        0x4422_3000, // dmfc1 v0, f6
        0x44c9_f800, // ctc1 t1, FCSR
        0x4403_0000, // mfc1 v1, f0 (selects CE, never issues)
    ]);
    guest.cop0.as_mut().unwrap().status = 0x2400_0000;
    guest.cop1.write_doubleword(2, true, 5.0f64.to_bits());
    guest.cop1.write_doubleword(4, true, 3.0f64.to_bits());
    guest.cpu.gpr[9] = 0x4200; // overflow cause and enable
    let mut control = copy(&guest);
    let run = guest.run_resident::<false>(&budget(5), 0).unwrap();
    assert_eq!(run.retired, 3);
    assert_eq!(
        run.completed_slot,
        Err(ExecutionExit::FloatingPointExceptionDelivered)
    );
    assert_eq!(guest.cpu.time.ticks(), 8); // 3 + 4 + 1
    assert_eq!(guest.stall_ticks_skipped(), 5);
    assert_eq!(guest.cpu.gpr[2], 11.0f64.to_bits());
    assert_eq!(guest.cpu.gpr[3], 0);
    assert_eq!(guest.cop0.as_ref().unwrap().cause, 0x1000_003c);
    assert_eq!(control.run_integer_ir(budget(5)).run.retired, 3);
    assert_eq!(guest.state_digest(), control.state_digest());
}

#[test]
fn refusal_leaves_the_first_unavailable_access_untouched() {
    for (address, watch) in [
        (DATA.0 + 16, 0),           // cold line
        (DATA.0 + 2, 0),            // misaligned
        (DATA.0, 0x2001),           // watched
        (0xffff_ffff_a000_2000, 0), // uncached
        (0xffff_ffff_a404_0010, 0), // SP_STATUS
    ] {
        let mut guest = warm(&[0x2529_0001, 0xad09_0000]); // addiu t1, t1, 1 / sw t1, 0(t0)
        guest.cpu.gpr[8] = address;
        guest.cop0.as_mut().unwrap().watch_lo = watch;
        let mut control = copy(&guest);
        let run = guest.run_resident::<false>(&budget(2), 0).unwrap();
        assert_eq!(run.retired, 1);
        assert_eq!(run.completed_slot, Ok(None));
        assert_eq!(control.run_integer_ir(budget(1)).run.retired, 1);
        assert_eq!(guest.state_digest(), control.state_digest());
        assert!(guest.run_resident::<false>(&budget(1), 0).is_none());
        assert_eq!(guest.state_digest(), control.state_digest());
        assert_eq!(guest.run(budget(1)), control.run_integer_ir(budget(1)).run);
        assert_eq!(guest.state_digest(), control.state_digest());
    }
}

#[test]
fn an_annul_at_the_end_of_a_local_lead_precedes_break() {
    use crate::rsp::Rsp;

    let mut guest = warm(&[
        0,
        0x8d09_0000, // lw t1, 0(t0)
        0x252a_0001, // addiu t2, t1, 1
        0x5400_0001, // bnel zero, zero, +1
        0x240b_0002, // annulled
        0x256b_0003, // addiu t3, t3, 3
    ]);
    let mut rsp = Rsp::default();
    rsp.enable_cpu_clock();
    // Four NOPs at 2, 3, 5 and 6. The next issue is BREAK at 8.
    assert!(rsp.write_local_word(PhysicalAddress(0x0400_1010), 0x0d));
    assert!(rsp.write_reg(Rsp::SP_STATUS, 0x105)); // interrupt on BREAK
    guest.rsp = Some(rsp);
    guest.cpu.time = GuestTime::from_ticks(1);
    let mut control = copy(&guest);
    guest.rsp_lead.open(true, None);
    guest.step::<false, false>().unwrap();
    assert!(guest.advance_rsp_clock().unwrap());
    assert_eq!(guest.rsp_lead.through(), 7);
    let run = guest.run_resident::<false>(&budget(5), 1).unwrap();
    assert_eq!(run.retired, 3);
    assert_eq!(guest.cpu.time.ticks(), 6);
    assert_eq!(guest.cpu_stall.unwrap().pending, 1);
    assert!(guest.advance_cpu_stall());
    assert!(!guest.advance_rsp_clock().unwrap());
    assert!(guest.run_resident::<false>(&budget(5), 4).is_none());
    assert!(!guest.rsp.as_ref().unwrap().interrupt_pending());
    guest.catch_up_rsp_lead(false);
    guest.rsp_lead.close();
    assert_eq!(guest.run(budget(1)).retired, 1);
    assert_eq!(guest.cpu.gpr[11], 3);
    assert_eq!(guest.cpu.time.ticks(), 8);
    assert!(guest.rsp.as_ref().unwrap().interrupt_pending());
    assert_eq!(control.run_integer_ir(budget(5)).run.retired, 5);
    assert_eq!(guest.state_digest(), control.state_digest());
}

#[test]
fn the_live_instruction_view_and_request_stop_bound_the_run() {
    let mut guest = warm(&[0x2529_0001; 9]); // addiu t1, t1, 1
    let last = VirtualAddress(ENTRY.0 + 32);
    // Overwrite backing RAM on both sides of the line boundary, but
    // invalidate only the second line. The first eight words stay live.
    for offset in [0x101c, 0x1020] {
        guest.ram[offset..offset + 4].copy_from_slice(&0x2529_0002u32.to_be_bytes());
    }
    guest
        .icache
        .as_mut()
        .unwrap()
        .hit_invalidate(last, PhysicalAddress(0x1020));
    let stop = RunRequest {
        stop_at: Some(VirtualAddress(ENTRY.0 + 12)),
        ..budget(9)
    };
    assert!(guest.run_resident::<false>(&stop, 0).is_none());
    let mut control = copy(&guest);
    let run = guest.run_resident::<false>(&budget(9), 0).unwrap();
    assert_eq!(run.retired, 8);
    assert_eq!(guest.cpu.gpr[9], 8);
    assert_eq!(guest.cpu.pc, last);
    assert_eq!(guest.run(budget(1)).retired, 1);
    assert_eq!(guest.cpu.gpr[9], 10);
    assert_eq!(control.run_integer_ir(budget(9)).run.retired, 9);
    assert_eq!(guest.state_digest(), control.state_digest());
}

#[test]
fn cop1_words_alias_the_high_half_only_in_paired_mode() {
    let words = [
        0xfd09_0000, // sd t1, 0(t0)
        0xd502_0000, // ldc1 f2, 0(t0)
        0xc503_0004, // lwc1 f3, 4(t0)
        0xf502_0008, // sdc1 f2, 8(t0)
        0xe503_0000, // swc1 f3, 0(t0)
        0xdd0a_0008, // ld t2, 8(t0)
        0xdd0b_0000, // ld t3, 0(t0)
    ];
    let both = 0x4455_aabb_4455_aabb;
    let original = 0x8001_0203_4455_aabb;
    for (status, stored) in [(0x2000_0000, both), (0x2400_0000, original)] {
        let mut guest = warm(&words);
        guest.cop0.as_mut().unwrap().status = status;
        guest.cpu.gpr[9] = original;
        let mut control = copy(&guest);
        let run = guest.run_resident::<false>(&budget(7), 0).unwrap();
        assert_eq!(run.retired, 7);
        assert_eq!(guest.cpu.time.ticks(), 10); // three store interlocks
        assert_eq!(&guest.cpu.gpr[10..12], &[stored, both]);
        assert_eq!(control.run_integer_ir(budget(7)).run.retired, 7);
        assert_eq!(guest.state_digest(), control.state_digest());
    }
    let mut disabled = warm(&words[3..]);
    let before = disabled.state_digest();
    assert!(disabled.run_resident::<false>(&budget(1), 0).is_none());
    assert_eq!(disabled.state_digest(), before);
    assert_eq!(
        disabled.run(budget(1)).exit,
        ExecutionExit::Cop1UnusableDelivered
    );
}

#[test]
fn mixed_issues_survive_short_requests_and_the_last_guest_clock() {
    use proptest::prelude::*;
    use proptest::test_runner::{Config, RngAlgorithm, RngSeed, TestRunner};
    let ops = prop::sample::select(vec![
        0x8d09_0000,
        0x252a_0001,
        0xad0a_0004, // lw, addiu, sw
        0x012a_0019,
        0x0000_5812, // multu, mflo
        0x4009_4800,
        0x4009_6000, // mfc0 Count, Status
        0x512a_0002,
        0x1520_0001, // beql, bne
        0xc502_0004,
        0x4602_1080,
        0xe502_0000, // lwc1, add.s, swc1
    ]);
    let mut runner = TestRunner::new(Config {
        cases: 32,
        failure_persistence: None,
        rng_algorithm: RngAlgorithm::ChaCha,
        rng_seed: RngSeed::Fixed(0x8d09_0000),
        ..Config::default()
    });
    runner
        .run(
            &(prop::collection::vec(ops, 24), any::<u32>()),
            |(words, value)| {
                for start in [1, u64::MAX - 12] {
                    let mut guest = warm(&words);
                    guest.cop0.as_mut().unwrap().status = 0x2400_0000;
                    guest.cpu.gpr[9] = u64::from(value);
                    guest.cpu.time = GuestTime::from_ticks(start);
                    let mut control = copy(&guest);
                    for (count, ticks) in [(5, 8), (2, 10), (9, 25)] {
                        let cut = RunRequest {
                            event_at: Some(GuestTime::from_ticks(start.saturating_add(ticks))),
                            ..budget(count)
                        };
                        let expected = control.run_integer_ir(cut).run;
                        prop_assert_eq!(guest.run(cut), expected);
                        prop_assert_eq!(guest.state_digest(), control.state_digest());
                    }
                }
                Ok(())
            },
        )
        .unwrap();
}
