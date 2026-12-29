// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::CartridgeImage;

mod arithmetic;
mod backedges;
mod chip_move;
mod code_patch;
mod count_refill;
mod deferral;
mod generated;
mod merge;
mod nested;
mod overlay;
mod unmask;

const LOOP_PC: VirtualAddress = VirtualAddress(0xffff_ffff_8000_0420);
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

/// Boot `payload` through the authored cartridge's IPL3 and stop at `pc`.
/// The payload starts at 0x80000400.
fn boot_payload_at(payload: &[u32], pc: VirtualAddress) -> Machine {
    let mut rom = include_bytes!("../../../tests/fixtures/libdragon-ipl3-compat.z64").to_vec();
    // IPL3's copy length affects the first blank VI deadline seen by each
    // loop. Give the short fixtures the same 320-byte transfer. Tests
    // that require a specific number of passes may still need to run
    // through a nearby line first as device timing changes.
    let bytes = size_of_val(payload).max(320);
    rom[0x10..0x14].copy_from_slice(&(bytes as u32).to_be_bytes());
    let end = rom.len() + bytes;
    rom.extend(payload.iter().copied().flat_map(u32::to_be_bytes));
    rom.resize(end, 0);
    let mut machine = Machine::start_cartridge_ipl3(CartridgeImage::from_bytes(rom).unwrap())
        .expect("authentic libdragon compatibility IPL3");
    assert_eq!(
        machine
            .run(RunRequest {
                stop_at: Some(pc),
                ..budget(2_000_000)
            })
            .exit,
        ExecutionExit::ReachedPc
    );
    machine
}

fn copy(m: &Machine) -> Machine {
    let mut other = Machine::new(ENTRY);
    other.restore(&m.snapshot());
    other
}

#[test]
fn dependent_register_writes_stop_at_each_budget_and_event_cut() {
    let words = [
        0x3c09_7fff, // lui t1, 0x7fff
        0x3529_ffff, // ori t1, t1, 0xffff
        0x2529_0001, // addiu t1, t1, 1 (wrap and sign-extend)
        0x0009_4882, // srl t1, t1, 2 (discard the sign extension)
        0x0129_4821, // addu t1, t1, t1
        0x0129_4827, // nor t1, t1, t1
        0x2d29_ffff, // sltiu t1, t1, -1
        0x0129_0021, // addu zero, t1, t1
        0x0129_4821, // addu t1, t1, t1 (new line)
    ];
    let expected = [
        0x7fff_0000,
        0x7fff_ffff,
        0xffff_ffff_8000_0000,
        0x2000_0000,
        0x4000_0000,
        0xffff_ffff_bfff_ffff,
        1,
        1,
        2,
    ];
    let start = || {
        let mut guest = warm(&words);
        // An earlier COP1 result cannot stay live past the first integer issue.
        guest.cpu_stall.as_mut().unwrap().cop1_result = Some(9);
        guest
    };
    let mut control = start();
    for (i, value) in expected.into_iter().enumerate() {
        let n = i as u64 + 1;
        assert_eq!(control.run_integer_ir(budget(1)).run.retired, 1);
        for at_event in [false, true] {
            // With only one tick of room, ordinary stepping owns the cut.
            if n == 1 && at_event {
                continue;
            }
            let mut guest = start();
            let request = RunRequest {
                event_at: at_event.then(|| GuestTime::from_ticks(n + 1)),
                ..budget(if at_event { 20 } else { n + 3 })
            };
            let run = guest.run_resident(&request, 3).unwrap();
            assert_eq!(run.retired, n);
            assert_eq!(run.completed_slot, Ok(None));
            assert_eq!(guest.cpu.time.ticks(), n);
            assert_eq!(guest.cpu.pc.0, ENTRY.0 + 4 * n);
            assert_eq!(guest.cpu.gpr[0], 0);
            assert_eq!(guest.cpu.gpr[9], value);
            assert_eq!(guest.cpu_stall.unwrap().cop1_result, None);
            assert_eq!(guest.state_digest(), control.state_digest());
        }
    }
}

#[test]
fn count_consumer_and_branch_slot_end_their_own_instructions() {
    let mut guest = warm(&[
        0,
        0x4009_4800, // mfc0 t1, Count
        0x0120_5021, // addu t2, t1, zero (sees the earlier sample)
        0x012a_5821, // addu t3, t1, t2 (sees the completed writeback)
        0x156a_0002, // bne t3, t2, +2
        0x256b_0005, // addiu t3, t3, 5 (slot)
        0x240b_0063, // skipped
        0x256b_0002, // addiu t3, t3, 2
    ]);
    let mut control = copy(&guest);
    let run = guest.run_resident(&budget(6), 0).unwrap();
    assert_eq!(run.retired, 6);
    assert_eq!(run.completed_slot, Ok(None));
    assert_eq!(guest.cpu.pc.0, ENTRY.0 + 28);
    assert_eq!(guest.cpu.time.ticks(), 7);
    assert_eq!(&guest.cpu.gpr[9..=11], &[1, 0, 6]);
    assert_eq!(control.run_integer_ir(budget(6)).run.retired, 6);
    assert_eq!(guest.state_digest(), control.state_digest());

    let mut restored = copy(&guest);
    assert_eq!(
        restored.run(budget(1)),
        control.run_integer_ir(budget(1)).run
    );
    assert_eq!(restored.cpu.gpr[11], 8);
    assert_eq!(restored.state_digest(), control.state_digest());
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
    let run = guest.run_resident(&budget(12), 0).unwrap();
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
fn transfer_wait_at_a_cut_uses_the_live_successor_and_survives_restore() {
    const USE: u32 = 0x252a_0001; // addiu t2, t1, 1
    for (transfer, dependent, result) in [
        (0x8d09_0000, USE, 0xffff_ffff_8000_0002), // lw t1, 0(t0)
        (0x9109_0000, USE, 0x81),                  // lbu t1, 0(t0)
        (0xad09_0000, 0x8d0a_0000, 0xffff_ffff_8000_0081), // sw t1 / lw t2
        (0xa109_0000, 0x910a_0000, 0x81),          // sb t1 / lbu t2
    ] {
        // Put the dependent operation last in a line, first in the
        // next line, or at a branch target beyond an independent word.
        for (index, slot) in [(6, false), (7, false), (1, true)] {
            for wait in [false, true] {
                let mut code = [0; 10];
                code[index] = transfer;
                let successor = if slot {
                    code[0] = 0x0800_0404; // j 0x80001010
                    code[2] = if wait { 0 } else { dependent };
                    4
                } else {
                    index + 1
                };
                if wait {
                    code[successor] = dependent;
                }
                let mut m = warm(&code);
                let issues = if slot { 2 } else { 1 };
                if !slot {
                    m.cpu.pc = VirtualAddress(ENTRY.0 + index as u64 * 4);
                }
                if dependent == USE {
                    m.cached_data_line(DATA, WORD, Access::Load)
                        .unwrap()
                        .write(WORD, &0x8000_0001u32.to_be_bytes());
                } else {
                    m.cpu.gpr[9] = 0x8000_0081;
                }
                let mut ordinary = copy(&m);
                let run = m.run_resident(&budget(issues), 0).unwrap();
                assert_eq!(run.retired, issues);
                assert_eq!(m.cpu.time.ticks(), issues);
                assert_eq!(m.cpu.pc.0, ENTRY.0 + successor as u64 * 4);
                assert_eq!(m.cpu_stall.unwrap().pending, u32::from(wait));
                assert_eq!(ordinary.run_integer_ir(budget(issues)).run.retired, issues);
                assert_eq!(m.state_digest(), ordinary.state_digest());

                let mut resumed = copy(&m);
                assert_eq!(
                    resumed.run(budget(1)),
                    ordinary.run_integer_ir(budget(1)).run
                );
                assert_eq!(resumed.cpu.time.ticks(), issues + u64::from(wait) + 1);
                assert_eq!(resumed.cpu.gpr[10], if wait { result } else { 0 });
                assert_eq!(resumed.state_digest(), ordinary.state_digest());
            }
        }
    }
}

#[test]
fn a_store_before_a_watched_load_leaves_the_fault_to_the_next_issue() {
    let mut guest = warm(&[
        0xa109_0000, // sb t1, 0(t0)
        0x910a_0000, // lbu t2, 0(t0)
    ]);
    guest.cpu.gpr[9] = 0x81;
    guest.cop0.as_mut().unwrap().watch_lo = WORD.0 | 2; // reads only
    let mut control = copy(&guest);
    let run = guest.run_resident(&budget(2), 0).unwrap();
    assert_eq!(run.retired, 1);
    assert_eq!(guest.cpu.time.ticks(), 1);
    assert_eq!(guest.cpu_stall.unwrap().pending, 0);
    assert_eq!(control.run_integer_ir(budget(1)).run.retired, 1);
    assert_eq!(guest.state_digest(), control.state_digest());

    let mut resumed = copy(&guest);
    let report = resumed.run(budget(1));
    assert_eq!(report.retired, 0);
    assert_eq!(
        report.exit,
        ExecutionExit::WatchpointDelivered {
            address: DATA,
            access: Access::Load,
        }
    );
    assert_eq!(report, control.run_integer_ir(budget(1)).run);
    assert_eq!(resumed.state_digest(), control.state_digest());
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
    let run = guest.run_resident(&budget(5), 0).unwrap();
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
    let run = guest.run_resident(&budget(5), 0).unwrap();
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
fn posted_stores_leave_the_fifth_wait_and_the_cached_alias_intact() {
    let mut guest = warm(&[
        0xa109_0001, // sb t1, 1(t0)
        0xa509_0002, // sh t1, 2(t0)
        0xad09_0004, // sw t1, 4(t0)
        0xfd09_0008, // sd t1, 8(t0)
        0xad09_0010, // sw t1, 16(t0)
        0x8d6a_0000, // lw t2, 0(t3) via the original cached alias
    ]);
    guest.cpu.gpr[8] = 0xffff_ffff_a000_2000;
    guest.cpu.gpr[9] = 0x0123_4567_89ab_cdef;
    guest.cpu.gpr[11] = DATA.0;
    guest.hidden_rdram = Some(crate::hidden_rdram::HiddenRdram::new(
        vec![0; guest.ram.len() / 2].into_boxed_slice(),
    ));
    let mut control = copy(&guest);
    let run = guest.run_resident(&budget(5), 0).unwrap();
    assert_eq!(run.retired, 5);
    assert_eq!(guest.cpu.time.ticks(), 5);
    // Four services of 33, 33, 33 and 36 half clocks. At tick four
    // the oldest has 25 left, four beyond the allowed overlap.
    assert_eq!(guest.cpu_stall.unwrap().pending, 2);
    assert_eq!(guest.store_buffer.remaining(5), [56, 89, 125, 158]);
    assert_eq!(guest.observe_word(WORD), Some(0x00ef_cdef));
    assert_eq!(&guest.ram[0x2004..0x2008], &0x89ab_cdefu32.to_be_bytes());
    assert_eq!(&guest.ram[0x2008..0x2010], &guest.cpu.gpr[9].to_be_bytes());
    assert_eq!(&guest.ram[0x2010..0x2014], &0x89ab_cdefu32.to_be_bytes());
    // The single byte sets just one bit. Every full half has an odd LSB.
    assert_eq!(
        &guest.hidden_rdram.as_ref().unwrap().values()[0x1000..0x100a],
        &[1, 3, 3, 3, 3, 3, 3, 3, 3, 3]
    );
    assert_eq!(control.run_integer_ir(budget(5)).run.retired, 5);
    assert_eq!(guest.state_digest(), control.state_digest());
    let cut = RunRequest {
        event_at: Some(GuestTime::from_ticks(6)),
        ..budget(1)
    };
    assert_eq!(guest.run(cut), control.run_integer_ir(cut).run);
    assert_eq!(guest.cpu_stall.unwrap().pending, 1);
    let mut resumed = copy(&guest);
    assert_eq!(
        resumed.run(budget(1)),
        control.run_integer_ir(budget(1)).run
    );
    assert_eq!(resumed.cpu.time.ticks(), 8);
    assert_eq!(resumed.cpu.gpr[10], 0);
    assert_eq!(resumed.state_digest(), control.state_digest());
}

#[test]
fn sw_slot_fetches_the_old_target_before_a_posted_store_or_dirty_writeback() {
    // Both stores capture the old instruction. The second also pays
    // for writing back the dirty data line and filling its replacement.
    for (posted, wait) in [(true, 44), (false, 132)] {
        let mut guest = warm(&[
            0x1000_0007, // beq zero, zero, word 8
            0xad09_0000, // sw t1, 0(t0)
        ]);
        let target = VirtualAddress(ENTRY.0 + 32);
        let victim = PhysicalAddress(0x1020);
        guest.hidden_rdram = Some(crate::hidden_rdram::HiddenRdram::new(
            vec![0; guest.ram.len() / 2].into_boxed_slice(),
        ));
        guest.ram[0x1020..0x1024].copy_from_slice(&0x340a_1111u32.to_be_bytes());
        if posted {
            guest.cpu.gpr[8] = 0xffff_ffff_a000_1020;
            guest.cpu.gpr[9] = 0x340a_2223;
        } else {
            guest
                .cached_data_line(target, victim, Access::Store)
                .unwrap()
                .write(victim, &0x340a_2223u32.to_be_bytes());
            guest.cpu.gpr[8] = target.0 + 0x2000;
            guest.cpu.gpr[9] = 0x55;
        }
        assert_eq!(guest.cached_kernel_instruction(target), None);
        let mut control = copy(&guest);
        let run = guest.run_resident(&budget(2), 0).unwrap();
        assert_eq!(run.retired, 2);
        assert_eq!(run.completed_slot, Ok(None));
        assert_eq!(guest.cpu.pc, target);
        assert_eq!(guest.cpu_stall.unwrap().pending, wait);
        assert_eq!(guest.observe_word(victim), Some(0x340a_2223));
        // The written halfwords have even then odd low bits.
        assert_eq!(
            &guest.hidden_rdram.as_ref().unwrap().values()[0x810..0x812],
            &[0, 3]
        );
        assert_eq!(guest.cached_kernel_instruction(target), Some(0x340a_1111));
        assert_eq!(control.run_integer_ir(budget(2)).run.retired, 2);
        assert_eq!(guest.state_digest(), control.state_digest());
        assert_eq!(guest.run(budget(1)), control.run_integer_ir(budget(1)).run);
        assert_eq!(guest.cpu.gpr[10], 0x1111);
        assert_eq!(guest.state_digest(), control.state_digest());
    }
}

#[test]
fn cold_loads_service_each_row_at_its_issue_clock() {
    let mut guest = warm(&[
        0x8d09_0010, // lw t1, 16(t0)
        0x8d0a_0020, // lw t2, 32(t0)
        0x012a_5821, // addu t3, t1, t2
    ]);
    // The two invalid lines read the same 2 KiB row.
    guest.ri = Some(Default::default());
    guest.ram[0x2010..0x2014].copy_from_slice(&0x8000_0001u32.to_be_bytes());
    guest.ram[0x2020..0x2024].copy_from_slice(&3u32.to_be_bytes());
    let mut control = copy(&guest);
    let run = guest.run_resident(&budget(3), 0).unwrap();
    // The first fill waits 41. At clock 42, the next costs 22 RCP
    // clocks (33 CPU clocks), followed by the one-clock load interlock.
    assert_eq!(run.retired, 3);
    assert_eq!(guest.cpu.time.ticks(), 78);
    assert_eq!(guest.stall_ticks_skipped(), 75);
    assert_eq!(guest.cpu.gpr[11], 0xffff_ffff_8000_0004);
    assert_eq!(control.run_integer_ir(budget(3)).run.retired, 3);
    assert_eq!(guest.state_digest(), control.state_digest());
}

#[test]
fn timer_in_a_dirty_fill_waits_for_the_next_issue() {
    for tick in [3, 17, 18, 19, 45, 46] {
        let mut guest = warm(&[
            0xad09_0000, // sw t1, 0(t0)
            0x254a_0001, // addiu t2, t2, 1
        ]);
        // Incoming line zero replaces dirty line 0x2000 in the same bank.
        guest.ri = Some(Default::default());
        guest.cpu.gpr[8] = DATA.0 - 0x2000;
        guest.cpu.gpr[9] = 5;
        guest
            .dcache
            .as_mut()
            .unwrap()
            .hit_mut(DATA, WORD)
            .unwrap()
            .write(WORD, &0x1234_5679u32.to_be_bytes());
        let cop0 = guest.cop0.as_mut().unwrap();
        cop0.compare = 9;
        cop0.status = 0x8001;
        let mut control = copy(&guest);
        let cut = RunRequest {
            event_at: Some(GuestTime::from_ticks(tick)),
            ..budget(2)
        };
        // Use the established deadlines directly. A new run request
        // would issue the first instruction by ordinary stepping.
        let run = guest.run_resident(&cut, 0).unwrap();
        assert_eq!(run.retired, 1);
        assert_eq!(guest.cpu.time.ticks(), 1);
        assert_eq!(guest.cpu_stall.unwrap().pending, 45);
        assert_eq!(control.run_integer_ir(budget(1)).run.retired, 1);
        assert_eq!(guest.state_digest(), control.state_digest());

        let report = guest.run(cut);
        assert_eq!(report.retired, 0);
        assert_eq!(report, control.run_integer_ir(cut).run);
        assert_eq!(guest.cpu.time.ticks(), tick);
        assert_eq!(guest.cpu_stall.unwrap().pending as u64, 46 - tick);
        // The same-bank service lasts 47 RCP clocks. Each CPU tick
        // pays two thirds of one. Only the dirty victim reached RAM.
        assert_eq!(
            u64::from(guest.dirty_refill.remaining(tick)),
            141 - 2 * tick
        );
        assert_eq!(guest.observe_word(WORD), Some(0x1234_5679));
        assert_eq!(guest.observe_word(PhysicalAddress(0)), Some(0));
        assert_eq!(guest.state_digest(), control.state_digest());
        let mut resumed = copy(&guest);
        let report = resumed.run(budget(1));
        assert_eq!(report.exit, ExecutionExit::InterruptDelivered);
        assert_eq!(report, control.run_integer_ir(budget(1)).run);
        assert_eq!(resumed.cpu.time.ticks(), 46);
        assert_eq!(resumed.cpu.gpr[10], 0);
        assert_eq!(resumed.state_digest(), control.state_digest());
    }
}

#[test]
fn cold_cop1_load_and_store_use_the_selected_register_lane() {
    for (status, expected) in [(0x2000_0000, 0x1122_3344), (0x2400_0000, 0)] {
        let mut guest = warm(&[
            0xd502_0010, // ldc1 f2, 16(t0)
            0xe503_0020, // swc1 f3, 32(t0)
            0x8d09_0020, // lw t1, 32(t0)
        ]);
        // Only paired f3 takes the high word of the loaded doubleword.
        guest.cop0.as_mut().unwrap().status = status;
        guest.ram[0x2010..0x2018].copy_from_slice(&0x1122_3344_5566_7788u64.to_be_bytes());
        let mut control = copy(&guest);
        let run = guest.run_resident(&budget(3), 0).unwrap();
        assert_eq!(run.retired, 3);
        assert_eq!(guest.cpu.time.ticks(), 3 + 41 + 45 + 1);
        assert_eq!(guest.cpu.gpr[9], expected);
        assert_eq!(guest.observe_word(PhysicalAddress(0x2020)), Some(0));
        assert_eq!(control.run_integer_ir(budget(3)).run.retired, 3);
        assert_eq!(guest.state_digest(), control.state_digest());
    }
}

#[test]
fn unsupported_dirty_victim_refuses_a_fill_before_effects() {
    let mut guest = warm(&[0xad09_0000]); // sw t1, 0(t0)
    let cache = guest.dcache.as_mut().unwrap();
    cache.hit_mut(DATA, WORD).unwrap().write(WORD, &[0x55]);
    cache.write_indexed_tag(DATA, 0x1_0000, true); // outside RDRAM
    let mut control = copy(&guest);
    assert!(guest.run_resident(&budget(1), 0).is_none());
    assert_eq!(guest.state_digest(), control.state_digest());
    let report = guest.run(budget(1));
    assert_eq!(report.retired, 0);
    assert_eq!(
        report.exit,
        ExecutionExit::UnsupportedAddress {
            address: DATA,
            access: Access::Store,
        }
    );
    assert_eq!(report, control.run_integer_ir(budget(1)).run);
    assert_eq!(guest.state_digest(), control.state_digest());
}

#[test]
fn inactive_chip_bus_refuses_a_cold_store() {
    let mut guest = warm(&[0xad09_0010]); // sw t1, 16(t0)
    guest.ri = Some(Default::default());
    guest.ri.as_mut().unwrap().enable_chip_routing();
    assert!(!guest.rdram_map().is_identity(guest.ram.len()));
    let before = guest.state_digest();
    assert!(guest.run_resident(&budget(1), 0).is_none());
    assert_eq!(guest.state_digest(), before);
}

#[test]
fn refusal_leaves_the_first_unavailable_access_untouched() {
    for (address, watch) in [
        (DATA.0 + 16, 0x2011),           // watched cold line
        (DATA.0 + 2, 0),                 // misaligned
        (DATA.0, 0x2001),                // watched
        (0xffff_ffff_a000_2000, 0x2001), // watched uncached alias
        (0xffff_ffff_a000_2002, 0),      // misaligned uncached alias
        (0xffff_ffff_a100_2000, 0),      // outside installed RAM
        (0xffff_ffff_a404_0010, 0),      // SP_STATUS
    ] {
        let mut guest = warm(&[0x2529_0001, 0xad09_0000]); // addiu t1, t1, 1 / sw t1, 0(t0)
        guest.cpu.gpr[8] = address;
        guest.cop0.as_mut().unwrap().watch_lo = watch;
        let mut control = copy(&guest);
        let run = guest.run_resident(&budget(2), 0).unwrap();
        assert_eq!(run.retired, 1);
        assert_eq!(run.completed_slot, Ok(None));
        assert_eq!(control.run_integer_ir(budget(1)).run.retired, 1);
        assert_eq!(guest.state_digest(), control.state_digest());
        assert!(guest.run_resident(&budget(1), 0).is_none());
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
    guest.step::<false, false>(None).unwrap();
    assert!(guest.advance_rsp_clock().unwrap());
    assert_eq!(guest.rsp_lead.through(), 7);
    let run = guest.run_resident(&budget(5), 1).unwrap();
    assert_eq!(run.retired, 3);
    assert_eq!(guest.cpu.time.ticks(), 6);
    assert_eq!(guest.cpu_stall.unwrap().pending, 1);
    assert!(guest.advance_cpu_stall());
    assert!(!guest.advance_rsp_clock().unwrap());
    assert!(guest.run_resident(&budget(5), 4).is_none());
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

/// Optionally add an RDRAM interface whose bank 0 has an open read row,
/// so that the digest also compares the row a fill releases.
fn with_read_row(mut guest: Machine, row: bool) -> Machine {
    if row {
        let mut ri = crate::ri::RdramInterface::default();
        ri.read_fill(PhysicalAddress(0x2000), 0x2000);
        guest.ri = Some(ri);
        assert!(guest.rdram_map().is_identity(guest.ram.len()));
    }
    guest
}

#[test]
fn a_request_stop_bounds_the_run_and_a_missed_line_fills_from_ram() {
    for row in [false, true] {
        let mut guest = with_read_row(warm(&[0x2529_0001; 9]), row); // addiu t1, t1, 1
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
        assert!(guest.run_resident(&stop, 0).is_none());
        let mut control = copy(&guest);
        let before = guest.state_digest();
        // The run fills the second line as a step would, owing its fill
        // clocks and releasing the bank's read row, and executes the word
        // now in RAM.
        let run = guest.run_resident(&budget(9), 0).unwrap();
        assert_eq!(run.retired, 9);
        assert_eq!(guest.cpu.gpr[9], 10);
        assert_eq!(guest.cpu.pc, VirtualAddress(last.0 + 4));
        assert_eq!(control.run_integer_ir(budget(9)).run.retired, 9);
        assert_eq!(guest.cpu.time, control.cpu.time);
        assert_eq!(guest.state_digest(), control.state_digest());
        assert_ne!(guest.state_digest(), before);
    }
}

#[test]
fn a_filled_word_that_steps_returns_the_line_and_row() {
    // Eight increments, then TLBP on a line that is not yet resident.
    let mut words = [0x2529_0001; 9];
    words[8] = 0x4200_0008;
    for row in [false, true] {
        let mut guest = with_read_row(warm(&words), row);
        let last = VirtualAddress(ENTRY.0 + 32);
        guest
            .icache
            .as_mut()
            .unwrap()
            .hit_invalidate(last, PhysicalAddress(0x1020));
        let mut control = copy(&guest);
        let run = guest.run_resident(&budget(9), 0).unwrap();
        assert_eq!(run.retired, 8);
        assert_eq!(guest.cpu.pc, last);
        // The step that follows misses, fills and charges the fill again.
        assert!(
            guest
                .icache
                .as_ref()
                .unwrap()
                .read(last, PhysicalAddress(0x1020))
                .is_none()
        );
        assert_eq!(
            guest.ri.map(|mut ri| ri.forget_read_row(0x1000).is_some()),
            row.then_some(true),
        );
        assert_eq!(control.run_integer_ir(budget(8)).run.retired, 8);
        assert_eq!(guest.state_digest(), control.state_digest());
        assert_eq!(guest.run(budget(1)).retired, 1);
        assert_eq!(control.run_integer_ir(budget(1)).run.retired, 1);
        assert_eq!(guest.state_digest(), control.state_digest());
    }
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
        let run = guest.run_resident(&budget(7), 0).unwrap();
        assert_eq!(run.retired, 7);
        assert_eq!(guest.cpu.time.ticks(), 10); // three store interlocks
        assert_eq!(&guest.cpu.gpr[10..12], &[stored, both]);
        assert_eq!(control.run_integer_ir(budget(7)).run.retired, 7);
        assert_eq!(guest.state_digest(), control.state_digest());
    }
    let mut disabled = warm(&words[3..]);
    let before = disabled.state_digest();
    assert!(disabled.run_resident(&budget(1), 0).is_none());
    assert_eq!(disabled.state_digest(), before);
    assert_eq!(
        disabled.run(budget(1)).exit,
        ExecutionExit::Cop1UnusableDelivered
    );
}

/// Two non-global 4 KiB page pairs with the warm lines' virtual indices
/// and physical tags. Code uses the first odd page, data the second even.
fn mapped() -> Machine {
    let mut guest = warm(&[
        0x8d09_0000, // lw t1, 0(t0)
        0x2529_0001, // addiu t1, t1, 1
        0xad09_0000, // sw t1, 0(t0)
        0x8d0a_0000, // lw t2, 0(t0)
    ]);
    guest.cpu.pc = VirtualAddress(0x0040_1000);
    guest.cpu.gpr[8] = 0x0040_2000;
    let cop0 = guest.cop0.as_mut().unwrap();
    cop0.status = 0;
    let tlb = &mut cop0.tlb;
    for (index, hi, even, odd) in [
        (0, 0x0040_002a, 0, (1 << 6) | 0x1a),
        (1, 0x0040_202a, (2 << 6) | 0x1e, 0),
    ] {
        assert!(tlb.write_word(0, index));
        assert!(tlb.write_word(10, hi));
        assert!(tlb.write_word(2, even));
        assert!(tlb.write_word(3, odd));
        assert!(tlb.execute(TlbOperation::WriteIndexed));
    }
    guest
}

#[test]
fn mapped_code_reads_kseg0_data_uncached_after_k0_changes() {
    let mut guest = mapped();
    guest.cpu.gpr[8] = 0xffff_ffff_8000_2000;
    guest.ram[0x2000..0x2004].copy_from_slice(&77u32.to_be_bytes());
    let cop0 = guest.cop0.as_mut().unwrap();
    cop0.config = cop0.config & !7 | 2;
    let mut control = copy(&guest);
    assert_eq!(guest.run(budget(4)), control.run_integer_ir(budget(4)).run);
    assert_eq!(guest.cpu.gpr[9], 78);
    assert_eq!(guest.state_digest(), control.state_digest());
}

#[test]
fn mapped_load_and_store_use_the_live_translation() {
    let mut guest = mapped();
    let mut control = copy(&guest);
    let run = guest.run_resident(&budget(4), 0).unwrap();
    assert_eq!(run.retired, 4);
    assert_eq!(guest.cpu.time.ticks(), 6); // load use, then store to load
    assert_eq!(guest.cpu.gpr[10], 1);
    assert_eq!(&guest.ram[0x2000..0x2004], &[0; 4]);
    assert_eq!(control.run_integer_ir(budget(4)).run.retired, 4);
    assert_eq!(guest.state_digest(), control.state_digest());

    for lo in [
        (2 << 6) | 0x1a, // now read only
        (2 << 6) | 0x1c, // invalid
        (2 << 6) | 0x16, // uncached
        (3 << 6) | 0x1e, // a different physical tag
    ] {
        let mut guest = mapped();
        assert_eq!(guest.run_resident(&budget(2), 0).unwrap().retired, 2);
        let tlb = &mut guest.cop0.as_mut().unwrap().tlb;
        assert!(tlb.write_word(2, lo));
        assert!(tlb.execute(TlbOperation::WriteIndexed));
        let mut control = copy(&guest);
        assert!(guest.run_resident(&budget(1), 0).is_none());
        assert_eq!(guest.state_digest(), control.state_digest());
        let report = guest.run(budget(1));
        if lo == (2 << 6) | 0x1a {
            assert_eq!(
                report.exit,
                ExecutionExit::TlbFaultDelivered {
                    address: VirtualAddress(0x0040_2000),
                    access: Access::Store,
                    fault: TlbFault::Modification,
                }
            );
        }
        assert_eq!(report, control.run_integer_ir(budget(1)).run);
        assert_eq!(guest.state_digest(), control.state_digest());
    }
}

#[test]
fn mapped_fetch_requires_the_current_asid_and_address_mode() {
    for status in [0, 4, 0x80] {
        let mut guest = mapped();
        assert_eq!(guest.run_resident(&budget(2), 0).unwrap().retired, 2);
        let cop0 = guest.cop0.as_mut().unwrap();
        if status == 0 {
            assert!(cop0.tlb.write_word(10, 0x2b));
        } else {
            cop0.status = status; // ERL bypasses the TLB, KX permits extended addresses.
        }
        let mut control = copy(&guest);
        assert!(guest.run_resident(&budget(1), 0).is_none());
        assert_eq!(guest.state_digest(), control.state_digest());
        assert_eq!(guest.run(budget(1)), control.run_integer_ir(budget(1)).run);
        assert_eq!(guest.state_digest(), control.state_digest());
    }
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

/// The whole-cache writeback loop of a common SDK routine, here over 64
/// lines. Three dirty victims sit at different indices, one with a tag
/// outside the swept range and one in the code's own line.
fn index_writeback_loop() -> Machine {
    let mut guest = warm(&[
        0x3c08_8000, // lui t0, 0x8000
        0x240a_0400, // addiu t2, zero, 0x400
        0x010a_4821, // addu t1, t0, t2
        0x2529_fff0, // addiu t1, t1, -16
        0xbd01_0000, // cache Index Writeback Invalidate D, 0(t0)
        0x0109_082b, // sltu at, t0, t1
        0x1420_fffd, // bnez at, -3
        0x2508_0010, // addiu t0, t0, 16 (slot)
        0x2529_0001, // addiu t1, t1, 1
    ]);
    let cache = guest.dcache.as_mut().unwrap();
    cache.hit_mut(DATA, WORD).unwrap().write(WORD, &[0x55; 4]);
    for (address, value) in [(0x8000_2230u64, 0x66), (0x8000_0300, 0x77)] {
        let (address, physical) = (
            VirtualAddress(address | !0 << 32),
            PhysicalAddress(address as u32 & 0x1fff_ffff),
        );
        guest
            .cached_data_line(address, physical, Access::Store)
            .unwrap()
            .write(physical, &[value; 4]);
    }
    guest
}

#[test]
fn index_writeback_loop_stays_resident_and_matches_stepping_at_every_cut() {
    let total = 4 + 64 * 4 + 1;
    let mut control = index_writeback_loop();
    let mut reference = Vec::new();
    for _ in 0..total {
        assert_eq!(control.run_integer_ir(budget(1)).run.retired, 1);
        reference.push((control.cpu.time.ticks(), control.state_digest()));
    }
    assert_eq!(&control.ram[0x2000..0x2004], &[0x55; 4]);
    assert_eq!(&control.ram[0x2230..0x2234], &[0x66; 4]);
    assert_eq!(&control.ram[0x300..0x304], &[0x77; 4]);
    assert_eq!(control.cpu.gpr[9], 0xffff_ffff_8000_03f1);

    // Past the setup, one resident run retires CACHE and continues.
    let mut guest = index_writeback_loop();
    assert_eq!(guest.run_integer_ir(budget(4)).run.retired, 4);
    let run = guest.run_resident(&budget(40), 4).unwrap();
    assert_eq!(run.retired, 36);
    assert_eq!(guest.state_digest(), reference[39].1);

    // Every budget cut, then cuts at event clocks across the stalls.
    for n in 1..=total as u64 {
        let mut guest = index_writeback_loop();
        let report = guest.run(budget(n));
        assert_eq!(report.retired, n);
        assert_eq!(
            guest.state_digest(),
            reference[n as usize - 1].1,
            "budget {n}"
        );
    }
    let end = reference.last().unwrap().0;
    for at in (2..end).step_by(7) {
        let request = RunRequest {
            event_at: Some(GuestTime::from_ticks(at)),
            ..budget(total as u64)
        };
        let mut guest = index_writeback_loop();
        let mut control = index_writeback_loop();
        assert_eq!(
            guest.run(request),
            control.run_integer_ir(request).run,
            "event {at}"
        );
        assert_eq!(guest.state_digest(), control.state_digest(), "event {at}");
    }
}

#[test]
fn index_writeback_with_a_dirty_victim_outside_ram_steps() {
    let mut guest = index_writeback_loop();
    assert_eq!(guest.run_integer_ir(budget(4)).run.retired, 4);
    let cache = guest.dcache.as_mut().unwrap();
    cache.write_indexed_tag(DATA, 0x1_0000, true); // outside RDRAM
    let mut control = copy(&guest);
    assert!(guest.run_resident(&budget(4), 4).is_none());
    assert_eq!(guest.state_digest(), control.state_digest());
    let report = guest.run(budget(1));
    assert_eq!(report, control.run_integer_ir(budget(1)).run);
    assert_eq!(guest.state_digest(), control.state_digest());
}
