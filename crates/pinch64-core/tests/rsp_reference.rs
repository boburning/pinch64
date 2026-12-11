// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    CartridgeImage, ExecutionExit, Machine, RspExit, RspRunReport, RunRequest, VirtualAddress,
};

const ENTRY: u64 = 0xffff_ffff_b000_1000;
const BEFORE_READBACK: u64 = ENTRY + 0x44;
const DONE: u64 = ENTRY + 0x58;

fn load(microcode: &[u32]) -> Machine {
    load_with_readback(microcode, &[0x8de4_0000, 0x8de5_0004])
}

fn load_with_readback(microcode: &[u32], readback: &[u32]) -> Machine {
    // The CPU copies the independent microcode case through the SP interface,
    // writes SP_PC while halted, and releases halt. Readback is guest code.
    let mut loader = vec![
        0x3c08_b000,                          // lui t0, $b000
        0x3508_1100,                          // ori t0, t0, $1100
        0x3c09_a400,                          // lui t1, $a400
        0x3529_1000,                          // ori t1, t1, $1000
        0x240a_0000 | microcode.len() as u32, // addiu t2, zero, word count
        0x8d0b_0000,                          // lw t3, 0(t0)
        0xad2b_0000,                          // sw t3, 0(t1)
        0x2508_0004,                          // addiu t0, t0, 4
        0x2529_0004,                          // addiu t1, t1, 4
        0x254a_ffff,                          // addiu t2, t2, -1
        0x1540_fffa,                          // bne t2, zero, -6 words
        0,                                    // nop
        0x3c0c_a408,                          // lui t4, $a408
        0xad80_0000,                          // sw zero, 0(t4) (SP_PC)
        0x3c0d_a404,                          // lui t5, $a404
        0x240e_0001,                          // addiu t6, zero, 1
        0xadae_0010,                          // sw t6, $10(t5) (SP_STATUS: CLR_HALT)
        0x8da2_0010,                          // lw v0, $10(t5) (SP_STATUS)
        0x8d83_0000,                          // lw v1, 0(t4) (SP_PC)
        0x3c0f_a400,                          // lui t7, $a400
    ];
    loader.extend_from_slice(readback); // load DMEM result words
    loader.push(0);
    let mut rom = vec![0; 0x1100 + 4 * microcode.len()];
    rom[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    for (offset, words) in [(0x1000, loader.as_slice()), (0x1100, microcode)] {
        for (index, word) in words.iter().enumerate() {
            let start = offset + 4 * index;
            rom[start..start + 4].copy_from_slice(&word.to_be_bytes());
        }
    }
    Machine::load_cartridge_test_program(
        CartridgeImage::from_bytes(rom).unwrap(),
        VirtualAddress(ENTRY),
    )
    .unwrap()
}

fn run_cpu(machine: &mut Machine, pc: u64) {
    assert_eq!(
        machine
            .run(RunRequest {
                stop_at: Some(VirtualAddress(pc)),
                instruction_budget: 100,
                event_at: None,
            })
            .exit,
        ExecutionExit::ReachedPc
    );
}

#[test]
fn runs_uploaded_microcode_to_break_after_live_slot_restore() {
    // N64brew CPU Core rev. 5539 and RSP Interface rev. 5376.
    // Also run with the pinned paraLLEl-RSP runner during #73.
    let mut machine = load(&[
        0x2401_0005, // addiu r1, zero, 5
        0x1000_0002, // beq zero, zero, +2 words
        0x2421_0007, // addiu r1, r1, 7 (slot)
        0x2421_0063, // addiu r1, r1, 99 (skipped)
        0xac01_0000, // sw r1, 0(zero)
        0x0000_000d, // break
    ]);
    assert_eq!(
        machine.run_rsp(8),
        Some(RspRunReport {
            exit: RspExit::Halted,
            retired: 0
        })
    );
    run_cpu(&mut machine, BEFORE_READBACK);
    let cpu_time = machine.observe_cpu().time;
    assert_eq!(
        machine.run_rsp(2),
        Some(RspRunReport {
            exit: RspExit::BudgetExhausted,
            retired: 2
        })
    );
    let digest = machine.state_digest();
    let snapshot = machine.snapshot();

    for _ in 0..2 {
        assert_eq!(
            machine.run_rsp(10),
            Some(RspRunReport {
                exit: RspExit::Break,
                retired: 3
            })
        );
        assert_eq!(machine.observe_cpu().time, cpu_time);
        assert_eq!(
            machine.run_rsp(8),
            Some(RspRunReport {
                exit: RspExit::Halted,
                retired: 0
            })
        );
        run_cpu(&mut machine, DONE);
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(2), Some(3)); // HALT and BROKE
        assert_eq!(cpu.register(3), Some(0x18)); // instruction after BREAK
        assert_eq!(cpu.register(4), Some(12));
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&snapshot);
        assert_eq!(machine.state_digest(), digest);
    }
}

#[test]
fn unsupported_rsp_instruction_leaves_state_at_the_faulting_pc() {
    let word = 0x0000_000c; // SYSCALL is unavailable in the RSP's scalar unit
    let mut machine = load(&[word]);
    run_cpu(&mut machine, BEFORE_READBACK);
    let digest = machine.state_digest();
    assert_eq!(
        machine.run_rsp(1),
        Some(RspRunReport {
            exit: RspExit::UnsupportedInstruction { pc: 0, word },
            retired: 0,
        })
    );
    assert_eq!(machine.state_digest(), digest);
}

#[test]
fn rsp_unaligned_words_wrap_within_dmem() {
    let mut machine = load(&[
        0x2401_ffff, // addiu r1, zero, -1 (effective address $fff)
        0x2402_0123, // addiu r2, zero, $0123
        0xac22_0000, // sw r2, 0(r1): bytes 00 00 01 23 at $fff, $000–$002
        0x8c23_0000, // lw r3, 0(r1)
        0xac03_0004, // sw r3, 4(zero)
        0x0000_000d, // break
    ]);
    run_cpu(&mut machine, BEFORE_READBACK);
    assert_eq!(
        machine.run_rsp(20),
        Some(RspRunReport {
            exit: RspExit::Break,
            retired: 6
        })
    );
    run_cpu(&mut machine, DONE);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(4), Some(0x0001_2300));
    assert_eq!(cpu.register(5), Some(0x0000_0123));
}

#[test]
fn rsp_lwu_reads_a_full_wrapping_dmem_word_and_discards_r0() {
    // The pinned RSP LWU probe reads all four bytes even across $fff.
    let words = [
        0x3c01_1234, // lui r1, $1234
        0x3421_5678, // ori r1, r1, $5678
        0xac01_0000, // sw r1, DMEM[$000]
        0x3c02_cdef, // lui r2, $cdef
        0x3442_ab89, // ori r2, r2, $ab89
        0xac02_0ffc, // sw r2, DMEM[$ffc]
        0x9c03_fffe, // lwu r3, -2(zero), DMEM[$ffe] crossing the boundary
        0x9c04_0ffc, // lwu r4, $ffc(zero), aligned word with bit 31 set
        0x9c00_0000, // lwu zero, 0(zero)
        0xac03_0010, // sw r3, DMEM[$010]
        0xac04_0014, // sw r4, DMEM[$014]
        0xac00_0018, // sw zero, DMEM[$018]
        0x0000_000d, // break
    ];
    let mut machine = load_with_readback(&words, &[0x8de4_0010, 0x8de5_0014, 0x8de6_0018]);
    run_upload(&mut machine, words.len());
    assert_eq!(
        machine.run_rsp(words.len() as u64),
        Some(RspRunReport {
            exit: RspExit::Break,
            retired: words.len() as u64,
        })
    );
    run_cpu(&mut machine, DONE + 4);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(4), Some(0xffff_ffff_ab89_1234));
    assert_eq!(cpu.register(5), Some(0xffff_ffff_cdef_ab89));
    assert_eq!(cpu.register(6), Some(0));
}

#[test]
fn break_in_a_taken_delay_slot_leaves_pc_at_the_target() {
    // Cross-checked using the pinned Lightning and debug C JIT runner.
    let mut machine = load(&[
        0x1000_0002, // beq zero, zero, +2 words
        0x0000_000d, // break (slot)
        0,
        0x0000_000d, // target, remains unretired
    ]);
    run_cpu(&mut machine, BEFORE_READBACK);
    assert_eq!(
        machine.run_rsp(20),
        Some(RspRunReport {
            exit: RspExit::Break,
            retired: 2
        })
    );
    run_cpu(&mut machine, DONE);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(2), Some(3));
    assert_eq!(cpu.register(3), Some(12));
}

#[test]
fn rsp_bne_executes_its_nop_slot_on_both_paths() {
    let mut machine = load(&[
        0x2401_0002, // addiu r1, zero, 2
        0x2421_ffff, // addiu r1, r1, -1
        0x1420_fffe, // bne r1, zero, back to the decrement
        0,           // nop (slot)
        0xac01_0000, // sw r1, 0(zero)
        0x0000_000d, // break
    ]);
    run_cpu(&mut machine, BEFORE_READBACK);
    assert_eq!(
        machine.run_rsp(8),
        Some(RspRunReport {
            exit: RspExit::BudgetExhausted,
            retired: 8
        })
    );
    assert_eq!(
        machine.run_rsp(1),
        Some(RspRunReport {
            exit: RspExit::Break,
            retired: 1
        })
    );
    run_cpu(&mut machine, DONE);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(2), Some(3));
    assert_eq!(cpu.register(3), Some(0x18));
    assert_eq!(cpu.register(4), Some(0));
}

#[test]
fn rsp_signed_branches_expose_link_values_in_the_delay_slot() {
    // SGI RSP Programmer's Guide pp. 163–168 and nemu64-test's
    // signed branch and link cases, including the r31 source alias.
    for (branch, source, value, taken, link) in [
        (0x1820_0002, 1, 0x0000_0000u32, true, 0x5a5a), // BLEZ
        (0x1820_0002, 1, 1, false, 0x5a5a),
        (0x1820_0002, 1, 0x8000_0000, true, 0x5a5a),
        (0x1c20_0002, 1, 0, false, 0x5a5a), // BGTZ
        (0x1c20_0002, 1, 0x7fff_ffff, true, 0x5a5a),
        (0x1c20_0002, 1, 0xffff_ffff, false, 0x5a5a),
        (0x0420_0002, 1, 0x8000_0000, true, 0x5a5a), // BLTZ
        (0x0420_0002, 1, 0, false, 0x5a5a),
        (0x0421_0002, 1, 0xffff_ffff, false, 0x5a5a), // BGEZ
        (0x0421_0002, 1, 0, true, 0x5a5a),
        (0x0430_0002, 1, 0x8000_0000, true, 0x14), // BLTZAL
        (0x0430_0002, 1, 0, false, 0x14),
        (0x0431_0002, 1, 0x8000_0000, false, 0x14), // BGEZAL
        (0x0431_0002, 1, 0, true, 0x14),
        (0x07f0_0002, 31, 0xffff_fffe, true, 0x14), // BLTZAL r31
        (0x07f1_0002, 31, 0xffff_fffe, false, 0x14), // BGEZAL r31
    ] {
        let words = [
            0x341f_5a5a,
            0x3c00_0000 | (source << 16) | (value >> 16),
            0x3400_0000 | (source << 21) | (source << 16) | (value & 0xffff),
            branch,
            0xac1f_0004, // store RA in the slot, before either successor
            0x3404_0001, // only on fallthrough
            0xac04_0000,
            0x0000_000d,
        ];
        let mut machine = load(&words);
        run_upload(&mut machine, words.len());
        assert_eq!(
            machine.run_rsp(4),
            Some(RspRunReport {
                exit: RspExit::BudgetExhausted,
                retired: 4,
            }),
            "branch {branch:08x} with value {value:08x}"
        );
        let snapshot = machine.snapshot();
        let remaining = if taken { 3 } else { 4 };
        for attempt in 0..2 {
            if attempt == 1 {
                machine = Machine::new(VirtualAddress(0));
                machine.restore(&snapshot);
            }
            assert_eq!(
                machine.run_rsp(remaining),
                Some(RspRunReport {
                    exit: RspExit::Break,
                    retired: remaining
                }),
                "branch {branch:08x} with value {value:08x}"
            );
            run_cpu(&mut machine, DONE);
            let cpu = machine.observe_cpu();
            assert_eq!(cpu.register(3), Some(0x20));
            assert_eq!(cpu.register(4), Some(u64::from(!taken)));
            assert_eq!(cpu.register(5), Some(link));
        }
    }
}

#[test]
fn rsp_calls_latch_jump_targets_and_expose_links_in_delay_slots() {
    // SGI RSP Programmer's Guide pp. 173–176. Both register jumps
    // use the target sampled before the instruction in the delay slot.
    let words = [
        0x0c12_3408, // 00: jal $20 (upper target bits are outside IMEM)
        0xac1f_0000, // 04: sw ra, 0(zero), observing link $08
        0x3401_502c, // 08: ori r1, zero, $502c
        0x0020_2809, // 0c: jalr r5, r1
        0x34a1_0000, // 10: ori r1, r5, 0, reads the link and overwrites the target
        0x0800_000e, // 14: j $38
        0xac01_0004, // 18: sw r1, 4(zero), observing link $14
        0x0000_000d,
        0x03e0_0008, // 20: jr ra
        0x341f_0040, // 24: ori ra, zero, $40, changes the source after JR
        0x0000_000d,
        0x00a0_0008, // 2c: jr r5
        0,
        0x0000_000d,
        0x0000_000d, // 38: intended BREAK
    ];
    let mut machine = load(&words);
    run_upload(&mut machine, words.len());
    assert_eq!(
        machine.run_rsp(6),
        Some(RspRunReport {
            exit: RspExit::BudgetExhausted,
            retired: 6,
        })
    );
    let snapshot = machine.snapshot();
    for attempt in 0..2 {
        if attempt == 1 {
            machine = Machine::new(VirtualAddress(0));
            machine.restore(&snapshot);
        }
        assert_eq!(
            machine.run_rsp(6),
            Some(RspRunReport {
                exit: RspExit::Break,
                retired: 6,
            })
        );
        run_cpu(&mut machine, DONE);
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(2), Some(3)); // HALT | BROKE
        assert_eq!(cpu.register(3), Some(0x3c));
        assert_eq!(cpu.register(4), Some(8));
        assert_eq!(cpu.register(5), Some(0x14));
    }
}

#[test]
fn rsp_register_jumps_mask_target_bits_and_latch_an_aliased_source() {
    // Pinned RSP JR/JALR hardware tests use an address with high and low
    // bits outside the IMEM PC, including JALR with the same src and dst.
    for (jump, target, slot, slot_result, result) in [
        (0x0020_0008, 0xf026, 0x3401_0018, 0, 0x18), // JR, slot rewrites r1
        (
            0x0020_2809,
            0xf027,
            0xac05_0000,
            0x10,
            0xffff_ffff_ffff_f027,
        ), // JALR r5,r1, slot stores r5
        (0x0020_0809, 0xf024, 0xac01_0000, 0x10, 0x10), // JALR r1,r1
    ] {
        let mut words = [0x0000_000d; 11]; // unselected PCs break early
        words[..4].copy_from_slice(&[0x3c01_ffff, 0x3421_0000 | target, jump, slot]);
        words[9] = 0xac01_0004; // $024: sw r1, 4(zero)
        let mut machine = load(&words);
        run_upload(&mut machine, words.len());
        assert_eq!(
            machine.run_rsp(3),
            Some(RspRunReport {
                exit: RspExit::BudgetExhausted,
                retired: 3,
            }),
            "jump {jump:08x}",
        );
        let snapshot = machine.snapshot();
        let mut digest = None;
        for _ in 0..2 {
            assert_eq!(
                machine.run_rsp(3),
                Some(RspRunReport {
                    exit: RspExit::Break,
                    retired: 3,
                })
            );
            run_cpu(&mut machine, DONE);
            let cpu = machine.observe_cpu();
            assert_eq!(cpu.register(3), Some(0x2c));
            assert_eq!(cpu.register(4), Some(slot_result));
            assert_eq!(cpu.register(5), Some(result));
            let end = machine.state_digest();
            assert_eq!(*digest.get_or_insert(end), end);
            machine = Machine::new(VirtualAddress(0));
            machine.restore(&snapshot);
        }
    }
}

#[test]
fn rsp_jump_and_link_wraps_the_return_address_at_the_end_of_imem() {
    let mut words = [0; 1024];
    words[..5].copy_from_slice(&[
        0x341f_4321, // ori ra, zero, $4321
        0x0800_03fe, // j $ff8
        0xac1f_0004, // sw ra, 4(zero), seeds the final slot's destination
        0xac1f_0000, // sw ra, 0(zero)
        0x0000_000d, // break
    ]);
    words[1022] = 0x0c00_0003; // jal $c, link wraps to 0
    words[1023] = 0xac1f_0004; // sw ra, 4(zero) in final IMEM slot
    let mut machine = load(&words);
    run_upload(&mut machine, words.len());
    assert_eq!(
        machine.run_rsp(7),
        Some(RspRunReport {
            exit: RspExit::Break,
            retired: 7,
        })
    );
    run_cpu(&mut machine, DONE);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(3), Some(0x14));
    assert_eq!(cpu.register(4), Some(0));
    assert_eq!(cpu.register(5), Some(0));
}

#[test]
fn rsp_nested_jump_stops_before_linking_or_consuming_the_slot() {
    let nested_jal = 0x0c00_0004;
    let words = [
        0x0800_0003, // j $c
        nested_jal,  // the jump's pending delay slot
        0,
        0x0000_000d,
    ];
    let mut machine = load(&words);
    run_upload(&mut machine, words.len());
    assert_eq!(
        machine.run_rsp(1),
        Some(RspRunReport {
            exit: RspExit::BudgetExhausted,
            retired: 1,
        })
    );
    let pending = machine.state_digest();
    assert_eq!(
        machine.run_rsp(1),
        Some(RspRunReport {
            exit: RspExit::UnsupportedInstruction {
                pc: 4,
                word: nested_jal
            },
            retired: 0,
        })
    );
    assert_eq!(machine.state_digest(), pending);
}

#[test]
fn sp_semaphore_shares_cpu_and_rsp_access_and_restores_while_held() {
    // SGI RSP Programmer's Guide pp. 88, 94 and nemu64-test's
    // CPU-only, RSP-only, and mixed semaphore tests (9a8b9f7).
    let cpu_readback = [
        0x8da4_001c, // lw r4, SP_SEMAPHORE
        0x8da5_001c, // lw r5, SP_SEMAPHORE
        0xadae_001c, // sw r14 (nonzero), SP_SEMAPHORE
        0x8da6_001c, // lw r6, SP_SEMAPHORE
        0x8da7_001c, // lw r7, SP_SEMAPHORE
        0x8de8_0000, // lw r8, first RSP readback
        0x8de9_0004, // lw r9, second RSP readback
        0xadae_001c, // release the semaphore from the CPU
        0x340b_0008, // ori r11, zero, $8
        0xad8b_0000, // sw r11, SP_PC (skip the RSP's initial release and acquire)
        0xadae_0010, // write SP_STATUS to clear HALT
        0x8dea_0000, // lw r10, RSP readback after the CPU's release
    ];
    let before_final_read = ENTRY + 0x50 + 4 * (cpu_readback.len() as u64 - 1);
    for (release, first_cpu_read) in [(0x0000_0000, 1), (0x4084_3800, 0)] {
        let words = [
            0x4080_3800, // mtc0 zero, SP_SEMAPHORE
            0x4000_3800, // mfc0 zero, SP_SEMAPHORE (take even with discarded result)
            0x4004_3800, // mfc0 r4, SP_SEMAPHORE (held from the first read)
            0xac04_0000, // sw r4, 0(zero)
            0x4084_3800, // mtc0 r4 (nonzero), SP_SEMAPHORE
            0x4005_3800, // mfc0 r5, SP_SEMAPHORE (take again, previous state was clear)
            0xac05_0004, // sw r5, 4(zero)
            release,     // either leave held or clear for the CPU
            0x0000_000d, // break
        ];
        let mut machine = load_with_readback(&words, &cpu_readback);
        run_upload(&mut machine, words.len());
        assert_eq!(
            machine.run_rsp(2),
            Some(RspRunReport {
                exit: RspExit::BudgetExhausted,
                retired: 2
            })
        );
        let snapshot = machine.snapshot();
        let held_digest = machine.state_digest();
        for attempt in 0..2 {
            if attempt == 1 {
                machine = Machine::new(VirtualAddress(0));
                machine.restore(&snapshot);
                assert_eq!(machine.state_digest(), held_digest);
            }
            assert_eq!(
                machine.run_rsp(7),
                Some(RspRunReport {
                    exit: RspExit::Break,
                    retired: 7
                })
            );
            run_cpu(&mut machine, before_final_read);
            let cpu = machine.observe_cpu();
            for (index, expected) in [first_cpu_read, 1, 0, 1, 1, 0].into_iter().enumerate() {
                assert_eq!(cpu.register(4 + index as u8), Some(expected));
            }
            assert_eq!(
                machine.run_rsp(7),
                Some(RspRunReport {
                    exit: RspExit::Break,
                    retired: 7,
                })
            );
            run_cpu(&mut machine, before_final_read + 4);
            assert_eq!(machine.observe_cpu().register(10), Some(0));
        }
    }
}

#[test]
fn sp_status_signals_are_shared_and_paired_commands_preserve_bits() {
    // SGI RSP Programmer's Guide pp. 85–86 and the pinned
    // nemu64-test SP Set/Clear Signal and RSP status read cases.
    let words = [
        0x4004_2000, // mfc0 r4, SP_STATUS
        0xac04_0000, // sw r4, 0(zero)
        0x3c01_0121,
        0x3421_b600, // set 1/7, clear 2/6, both commands for 0/3
        0x4081_2000, // mtc0 r1, SP_STATUS
        0x4005_2000, // mfc0 r5, SP_STATUS
        0xac05_0004,
        0x0000_000d,
    ];
    let cpu_readback = [
        0x3c0b_0155,
        0x356b_5400, // set all eight signals
        0xadab_0010,
        0x8da6_0010, // read all signals alongside HALT and BROKE
        0x3c0b_0088,
        0x356b_8800, // clear odd signals
        0xadab_0010,
        0xad80_0000, // reset SP_PC
        0x3c0b_01ff,
        0x356b_fe05, // both commands for every signal, clear HALT and BROKE
        0xadab_0010,
        0x8da7_0010, // read status while the RSP is released
        0x8de8_0000, // read RSP status before its write
        0x8de9_0004, // read RSP status after its write
        0x8daa_0010, // read final SP_STATUS through CPU MMIO
    ];
    let before_final_read = ENTRY + 0x50 + 4 * (cpu_readback.len() as u64 - 3);
    let mut machine = load_with_readback(&words, &cpu_readback);
    run_upload(&mut machine, words.len());
    assert_eq!(
        machine.run_rsp(8),
        Some(RspRunReport {
            exit: RspExit::Break,
            retired: 8
        })
    );
    run_cpu(&mut machine, before_final_read);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(2), Some(0x4103));
    assert_eq!(cpu.register(6), Some(0x7f83));
    assert_eq!(cpu.register(7), Some(0x2a80));
    assert_eq!(
        machine.run_rsp(2),
        Some(RspRunReport {
            exit: RspExit::BudgetExhausted,
            retired: 2
        })
    );
    let snapshot = machine.snapshot();
    for attempt in 0..2 {
        if attempt == 1 {
            machine = Machine::new(VirtualAddress(0));
            machine.restore(&snapshot);
        }
        assert_eq!(
            machine.run_rsp(6),
            Some(RspRunReport {
                exit: RspExit::Break,
                retired: 6
            })
        );
        run_cpu(&mut machine, before_final_read + 12);
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(8), Some(0x2a80));
        assert_eq!(cpu.register(9), Some(0x4980));
        assert_eq!(cpu.register(10), Some(0x4983));
    }
}

#[test]
fn rspq_status_command_tag_is_ignored_in_a_live_slot() {
    // libdragon RSPQ command 0x06 shares the upper byte with SP_STATUS
    // clear SIG4/set SIG3. The flags must still update in the jump slot.
    let words = [
        0x0000_000d, // initial break before CPU setups can read SP_PC
        0x3c01_0603, // lui r1, $0603 (RSPQ WriteStatus tag and signal commands)
        0x1000_0002, // beq zero, zero, +2
        0x4081_2000, // mtc0 r1, SP_STATUS
        0x0000_000d, // skipped break
        0x4002_2000, // mfc0 r2, SP_STATUS
        0xac02_0000, // sw r2, 0(zero)
        0x0000_000d,
    ];
    let cpu_readback = [
        0x3c0b_0004, // prepare SET_SIG4
        0x356b_0005, // also clear HALT and BROKE
        0xadab_0010, // sw t3, SP_STATUS
        0x8da6_0010, // CPU status before the RSP command
        0x8de4_0000, // status as read and stored by the RSP
        0x8da5_0010, // final CPU status including BREAK
    ];
    let mut machine = load_with_readback(&words, &cpu_readback);
    run_upload(&mut machine, words.len());
    assert_eq!(
        machine.run_rsp(1),
        Some(RspRunReport {
            exit: RspExit::Break,
            retired: 1,
        })
    );
    run_cpu(&mut machine, ENTRY + 0x60);
    assert_eq!(machine.observe_cpu().register(6), Some(0x0800));
    assert_eq!(
        machine.run_rsp(2),
        Some(RspRunReport {
            exit: RspExit::BudgetExhausted,
            retired: 2,
        })
    );
    let snapshot = machine.snapshot();
    let mut completed = None;
    for _ in 0..2 {
        let mut replay = Machine::new(VirtualAddress(0));
        replay.restore(&snapshot);
        assert_eq!(
            replay.run_rsp(1),
            Some(RspRunReport {
                exit: RspExit::BudgetExhausted,
                retired: 1,
            })
        );
        assert_eq!(
            replay.run_rsp(3),
            Some(RspRunReport {
                exit: RspExit::Break,
                retired: 3,
            })
        );
        run_cpu(&mut replay, ENTRY + 0x68);
        assert_eq!(replay.observe_cpu().register(4), Some(0x0400));
        assert_eq!(replay.observe_cpu().register(5), Some(0x0403));
        let state = replay.state_digest();
        assert_eq!(*completed.get_or_insert(state), state);
    }
}

#[test]
fn scalar_alu_uses_32_bit_registers_and_reads_back_through_the_cpu() {
    // N64brew RSP CPU Core rev. 5539 and MIPS IV rev. 3.2. Check the same
    // words and DMEM data against the pinned paraLLEl-RSP comparator.
    for (word, expected) in [
        (0x0022_2021, 0x7fff_9243u32), // addu r4, r1, r2
        (0x0022_2023, 0x8000_9225),    // subu r4, r1, r2
        (0x0022_2024, 0x8000_0004),    // and r4, r1, r2
        (0x0022_2025, 0xffff_923f),    // or r4, r1, r2
        (0x0022_2026, 0x7fff_923b),    // xor r4, r1, r2
        (0x0022_2027, 0x0000_6dc0),    // nor r4, r1, r2
        (0x0043_202a, 1),              // slt r4, r2, r3
        (0x0043_202b, 0),              // sltu r4, r2, r3
        (0x2824_8000, 1),              // slti r4, r1, -32768
        (0x2c24_8000, 1),              // sltiu r4, r1, sign-extended $8000
        (0x3024_f0f0, 0x0000_1030),    // andi r4, r1, $f0f0
        (0x3424_ff00, 0x8000_ff34),    // ori r4, r1, $ff00
        (0x3824_ff00, 0x8000_ed34),    // xori r4, r1, $ff00
        (0x0001_2100, 0x0001_2340),    // sll r4, r1, 4
        (0x0001_2102, 0x0800_0123),    // srl r4, r1, 4
        (0x0001_2103, 0xf800_0123),    // sra r4, r1, 4
        (0x0061_2004, 0x0000_2468),    // sllv r4, r1, r3
        (0x0061_2006, 0x4000_091a),    // srlv r4, r1, r3
        (0x0061_2007, 0xc000_091a),    // srav r4, r1, r3
        (0x3c04_800f, 0x800f_0000),    // lui r4, $800f
    ] {
        let mut machine = load(&[
            0x3c01_8000, // lui r1, $8000
            0x3421_1234, // ori r1, r1, $1234
            0x2402_800f, // addiu r2, zero, -32753
            0x2403_0021, // addiu r3, zero, 33
            word,
            0x3460_ffff, // ori zero, r3, $ffff (discard)
            0xac04_0000, // sw r4, 0(zero)
            0xac00_0004, // sw zero, 4(zero)
            0x0000_000d, // break
        ]);
        run_cpu(&mut machine, BEFORE_READBACK);
        let cpu_time = machine.observe_cpu().time;
        assert_eq!(
            machine.run_rsp(4),
            Some(RspRunReport {
                exit: RspExit::BudgetExhausted,
                retired: 4
            }),
            "setup for {word:08x}"
        );
        let snapshot = machine.snapshot();
        let before = machine.state_digest();
        for _ in 0..2 {
            assert_eq!(
                machine.run_rsp(5),
                Some(RspRunReport {
                    exit: RspExit::Break,
                    retired: 5
                }),
                "word {word:08x}"
            );
            assert_eq!(machine.observe_cpu().time, cpu_time);
            run_cpu(&mut machine, DONE);
            let cpu = machine.observe_cpu();
            assert_eq!(
                cpu.register(4),
                Some(expected as i32 as i64 as u64),
                "word {word:08x}"
            );
            assert_eq!(cpu.register(5), Some(0));
            machine = Machine::new(VirtualAddress(0));
            machine.restore(&snapshot);
            assert_eq!(machine.state_digest(), before);
        }
    }
}

#[test]
fn rsp_signed_scalar_arithmetic_wraps_and_replays_from_a_delay_slot() {
    // Pinned RSP hardware tests execute the signed encodings. The pinned
    // paraLLEl-RSP comparator uses the same 32-bit operations for both forms.
    let words = [
        0x3c01_7fff, // lui r1, $7fff
        0x3421_ffff, // ori r1, r1, $ffff, signed maximum
        0x3c02_8000, // lui r2, $8000, signed minimum
        0x2403_0001, // addiu r3, zero, 1
        0x0023_2020, // add r4, r1, r3, wraps negative
        0x0043_2822, // sub r5, r2, r3, wraps positive
        0x1000_0002, // beq zero, zero, +2 words
        0x2046_ffff, // addi r6, r2, -1 in the slot, wraps positive
        0x0000_000d, // skipped
        0x0042_3820, // add r7, r2, r2, wraps to 0
        0x0022_4022, // sub r8, r1, r2, wraps to -1
        0x2029_0001, // addi r9, r1, 1, wraps negative
        0x0023_0020, // add zero, r1, r3
        0x0043_0022, // sub zero, r2, r3
        0x2020_0001, // addi zero, r1, 1
        0xac04_0000, // sw r4, 0(zero)
        0xac05_0004, // sw r5, 4(zero)
        0xac06_0008, // sw r6, 8(zero)
        0xac07_000c, // sw r7, 12(zero)
        0xac08_0010, // sw r8, 16(zero)
        0xac09_0014, // sw r9, 20(zero)
        0xac00_0018, // sw zero, 24(zero)
        0x0000_000d, // break
    ];
    let readback =
        std::array::from_fn::<_, 7, _>(|i| 0x8de4_0000 + ((i as u32) << 16) + 4 * i as u32);
    let mut machine = load_with_readback(&words, &readback);
    run_upload(&mut machine, words.len());
    assert_eq!(
        machine.run_rsp(7),
        Some(RspRunReport {
            exit: RspExit::BudgetExhausted,
            retired: 7,
        })
    );
    let snapshot = machine.snapshot();
    let mut digest = None;
    for _ in 0..2 {
        assert_eq!(
            machine.run_rsp(15),
            Some(RspRunReport {
                exit: RspExit::Break,
                retired: 15,
            })
        );
        run_cpu(&mut machine, ENTRY + 0x50 + 4 * readback.len() as u64);
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(3), Some(0x5c));
        let expected = [
            0xffff_ffff_8000_0000,
            0x7fff_ffff,
            0x7fff_ffff,
            0,
            u64::MAX,
            0xffff_ffff_8000_0000,
            0,
        ];
        for (i, value) in expected.into_iter().enumerate() {
            assert_eq!(cpu.register(4 + i as u8), Some(value));
        }
        let end = machine.state_digest();
        assert_eq!(*digest.get_or_insert(end), end);
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&snapshot);
    }
}

#[test]
fn scalar_decoder_rejects_unqualified_encodings_before_effects() {
    for word in [
        0x0022_2060, // ADD with nonzero shift field
        0x0022_2061, // ADDU with nonzero shift field
        0x0022_2062, // SUB with nonzero shift field
        0x0021_2100, // immediate SLL with nonzero rs field
        0x0061_2044, // variable SLLV with nonzero shift field
        0x3c24_800f, // LUI with nonzero rs field
        0x0022_202d, // DADDU is a VR4300 operation
        0x0422_0001, // unsupported REGIMM selector
        0x1821_0001, // BLEZ with nonzero rt field
        0x1c21_0001, // BGTZ with nonzero rt field
    ] {
        let mut machine = load(&[word]);
        run_cpu(&mut machine, BEFORE_READBACK);
        let before = machine.state_digest();
        assert_eq!(
            machine.run_rsp(1),
            Some(RspRunReport {
                exit: RspExit::UnsupportedInstruction { pc: 0, word },
                retired: 0
            })
        );
        assert_eq!(machine.state_digest(), before);
    }
}

#[test]
fn rsp_scalar_byte_and_halfword_accesses_preserve_dmem_lanes() {
    // N64brew RSP CPU Core rev. 5539. Check the same byte patterns
    // against the pinned paraLLEl-RSP comparator.
    for (loads, expected) in [
        ([0x8424_0000, 0x9425_0000], [0xffff_cdefu32, 0x0000_cdef]), // LH/LHU at $fff
        ([0x8024_0002, 0x9025_0002], [0xffff_ff80, 0x0000_0080]),    // LB/LBU at $001
        ([0x8c24_fffd, 0x8c05_0000], [0x89ab_cdcd, 0xef80_5678]),    // raw neighbor words
    ] {
        let mut machine = load(&[
            0x2401_1fff, // addiu r1, zero, $1fff
            0x3c02_89ab, // lui r2, $89ab
            0x3442_cdef, // ori r2, r2, $cdef
            0x3403_9980, // ori r3, zero, $9980
            0x3c08_1234, // lui r8, $1234
            0x3508_5678, // ori r8, r8, $5678
            0xac08_0000, // sw r8, 0(zero)
            0xac22_fffd, // sw r2, -3(r1) (last DMEM word)
            0xa422_0000, // sh r2, 0(r1): cd at $fff, ef at $000
            0xa023_0002, // sb r3, 2(r1): 80 at $001
            loads[0],
            loads[1],
            0xac04_0000, // sw r4, 0(zero)
            0xac05_0004, // sw r5, 4(zero)
            0x0000_000d, // break
        ]);
        // Five setup instructions, seven per copied word, five to release HALT.
        let upload_retirements = 5 + 7 * 15 + 5;
        let uploaded = machine.run(RunRequest {
            stop_at: Some(VirtualAddress(BEFORE_READBACK)),
            instruction_budget: upload_retirements,
            event_at: None,
        });
        assert_eq!(uploaded.exit, ExecutionExit::ReachedPc);
        assert_eq!(uploaded.retired, upload_retirements);
        let cpu_time = machine.observe_cpu().time;
        assert_eq!(
            machine.run_rsp(9),
            Some(RspRunReport {
                exit: RspExit::BudgetExhausted,
                retired: 9,
            })
        );
        let before = machine.state_digest();
        let snapshot = machine.snapshot();
        for _ in 0..2 {
            assert_eq!(
                machine.run_rsp(6),
                Some(RspRunReport {
                    exit: RspExit::Break,
                    retired: 6,
                })
            );
            assert_eq!(machine.observe_cpu().time, cpu_time);
            run_cpu(&mut machine, DONE);
            let cpu = machine.observe_cpu();
            assert_eq!(cpu.register(2), Some(3));
            assert_eq!(cpu.register(3), Some(60));
            for (register, word) in (4..=5).zip(expected) {
                assert_eq!(cpu.register(register), Some(word as i32 as i64 as u64));
            }
            machine = Machine::new(VirtualAddress(0));
            machine.restore(&snapshot);
            assert_eq!(machine.state_digest(), before);
        }
    }
}

fn mtc2(rt: u32, vector: u32, byte: u32) -> u32 {
    0x4880_0000 | (rt << 16) | (vector << 11) | (byte << 7)
}

fn mfc2(rt: u32, vector: u32, byte: u32) -> u32 {
    0x4800_0000 | (rt << 16) | (vector << 11) | (byte << 7)
}

fn vector_op(function: u32, element: u32, vd: u32, vs: u32, vt: u32) -> u32 {
    0x4a00_0000 | (element << 21) | (vt << 16) | (vs << 11) | (vd << 6) | function
}

fn run_upload(machine: &mut Machine, words: usize) {
    // Five setup instructions, seven per copied word, five to release HALT.
    let retired = 5 + 7 * words as u64 + 5;
    assert_eq!(
        machine.run(RunRequest {
            stop_at: Some(VirtualAddress(BEFORE_READBACK)),
            instruction_budget: retired,
            event_at: None,
        }),
        pinch64_core::RunReport {
            exit: ExecutionExit::ReachedPc,
            retired
        }
    );
}

#[test]
fn vector_scalar_transfers_distinguish_the_final_byte_and_read_wrap() {
    // N64brew RSP CPU Core rev. 5539: MTC2 truncates the write at byte 15,
    // MFC2 wraps its second byte to byte 0 and sign-extends the result.
    let words = [
        0x3401_7e12, // ori r1, zero, $7e12
        mtc2(1, 1, 0),
        0x3401_81a5, // ori r1, zero, $81a5
        mtc2(1, 1, 15),
        mfc2(2, 1, 15),
        mfc2(3, 1, 0),
        0xac02_0000, // sw r2, 0(zero)
        0xac03_0004, // sw r3, 4(zero)
        0x0000_000d, // break
    ];
    let mut machine = load(&words);
    run_upload(&mut machine, words.len());
    assert_eq!(
        machine.run_rsp(words.len() as u64),
        Some(RspRunReport {
            exit: RspExit::Break,
            retired: words.len() as u64
        })
    );
    run_cpu(&mut machine, DONE);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(4), Some(0xffff_ffff_ffff_817e));
    assert_eq!(cpu.register(5), Some(0x7e12));
}

#[test]
fn vector_logic_routes_elements_and_restores_the_accumulator() {
    let lane_six_xor = [
        0xca34u16, 0xca34, 0xca34, 0xcb3b, 0xc836, 0xc935, 0xca34, 0xcb3b, 0xcc32, 0xcd31, 0xce30,
        0xcf37, 0xc836, 0xc935, 0xca34, 0xcb3b,
    ];
    let cases = lane_six_xor
        .into_iter()
        .enumerate()
        .map(|(element, expected)| (0x2c, element as u32, 10, expected, expected))
        .chain([
            (0x28, 12, 10, 0x0401, 0x0401), // VAND
            (0x29, 12, 10, 0xfbfe, 0xfbfe), // VNAND
            (0x2a, 12, 10, 0xcc37, 0xcc37), // VOR
            (0x2b, 12, 10, 0x33c8, 0x33c8), // VNOR
            (0x2d, 12, 10, 0x37c9, 0x37c9), // VNXOR
            (0x2c, 12, 8, 0xc836, 0),       // VSAR reads high
            (0x2c, 12, 9, 0xc836, 0),       // VSAR reads middle
            (0x2c, 12, 7, 0xc836, 0),       // unrelated VSAR selector gives zero
        ]);
    for (function, element, accumulator_element, vector, accumulator) in cases {
        // Initialize only lhs lane 6 to $cc33 and give rhs distinct lanes.
        let mut words = vec![0x3401_cc33, mtc2(1, 1, 12)];
        for (lane, value) in [
            0x0001, 0x0102, 0x0203, 0x0304, 0x0405, 0x0506, 0x0607, 0x0708,
        ]
        .into_iter()
        .enumerate()
        {
            words.extend([0x3401_0000 | value, mtc2(1, 2, 2 * lane as u32)]);
        }
        // Destination aliases vt, including in broadcast cases.
        words.push(vector_op(function, element, 2, 1, 2));
        let before_readback = words.len() as u64;
        words.extend([
            vector_op(0x1d, accumulator_element, 3, 0, 0), // vsar v3
            mfc2(4, 2, 12),
            mfc2(5, 3, 12),
            0xac04_0000, // sw r4, 0(zero)
            0xac05_0004, // sw r5, 4(zero)
            0x0000_000d, // break
        ]);
        let mut machine = load(&words);
        run_upload(&mut machine, words.len());
        assert_eq!(
            machine.run_rsp(before_readback),
            Some(RspRunReport {
                exit: RspExit::BudgetExhausted,
                retired: before_readback
            })
        );
        let digest = machine.state_digest();
        let saved = machine.snapshot();
        for _ in 0..2 {
            assert_eq!(
                machine.run_rsp(6),
                Some(RspRunReport {
                    exit: RspExit::Break,
                    retired: 6
                })
            );
            run_cpu(&mut machine, DONE);
            let cpu = machine.observe_cpu();
            assert_eq!(
                cpu.register(4),
                Some(vector as i16 as i64 as u64),
                "function {function:#04x}, element {element}"
            );
            assert_eq!(
                cpu.register(5),
                Some(accumulator as i16 as i64 as u64),
                "function {function:#04x}, accumulator selector {accumulator_element}"
            );
            machine = Machine::new(VirtualAddress(0));
            machine.restore(&saved);
            assert_eq!(machine.state_digest(), digest);
        }
    }
}

#[test]
fn vector_move_writes_one_lane_and_vnop_preserves_vector_state() {
    // SGI RSP Programmer's Guide pp. 75–76 and pinned nemu64-test
    // VMOV register/element combinations and VNOP expectations.
    let source = [
        0x1010, 0x2121, 0x3232, 0x4343, 0x5454, 0x6565, 0x7676, 0x8000,
    ];
    let initial = [
        0xaaaa, 0xbbbb, 0xcccc, 0xdddd, 0xeeee, 0xffff, 0x1111, 0x2222,
    ];
    for (element, destination, lane_field, selected, accumulator) in [
        (
            2,
            2,
            29,
            [
                0xaaaau16, 0xbbbb, 0xcccc, 0xdddd, 0xeeee, 0x5454, 0x1111, 0x2222,
            ],
            [
                0x1010u16, 0x1010, 0x3232, 0x3232, 0x5454, 0x5454, 0x7676, 0x7676,
            ],
        ),
        (
            15,
            1,
            16,
            [
                0x8000, 0x2121, 0x3232, 0x4343, 0x5454, 0x6565, 0x7676, 0x8000,
            ],
            [0x8000; 8],
        ),
        (
            5,
            2,
            31,
            [
                0xaaaa, 0xbbbb, 0xcccc, 0xdddd, 0xeeee, 0xffff, 0x1111, 0x6565,
            ],
            [
                0x2121, 0x2121, 0x2121, 0x2121, 0x6565, 0x6565, 0x6565, 0x6565,
            ],
        ),
    ] {
        let mut words = Vec::new();
        for (register, values) in [(1, source), (2, initial)] {
            for (lane, value) in values.into_iter().enumerate() {
                words.extend([0x3401_0000 | value, mtc2(1, register, 2 * lane as u32)]);
            }
        }
        words.extend([
            vector_op(0, 8, 7, 1, 1), // seed nonzero upper accumulator slices
            0x3401_81a5,
            0x48c1_0000, // VCO
            0x3401_8103,
            0x48c1_0800, // VCC
            0x3401_00fe,
            0x48c1_1000, // VCE
            vector_op(0x33, element, destination, lane_field, 1),
        ]);
        let checkpoint = words.len() as u64;
        words.extend([
            vector_op(0x37, 14, destination, 31, 1), // VNOP ignores the operand fields
            vector_op(0x1d, 10, 3, 0, 0),
            0xe800_2000 | (destination << 16), // sqv vd, 0(zero)
            0xe803_2001,                       // sqv low accumulator, $10(zero)
            0x4844_0000,                       // cfc2 r4, VCO
            0x4845_0800,                       // cfc2 r5, VCC
            0x4846_1000,                       // cfc2 r6, VCE
            0xac04_0020,
            0xac05_0024,
            0xac06_0028,
            vector_op(0x1d, 8, 3, 0, 0),
            mfc2(7, 3, 14),
            0xac07_002c,
            vector_op(0x1d, 9, 3, 0, 0),
            mfc2(7, 3, 14),
            0xac07_0030,
            0x0000_000d,
        ]);
        let registers: [u8; 13] = std::array::from_fn(|i| 4 + i as u8 + u8::from(i >= 11));
        let readback: [u32; 13] =
            std::array::from_fn(|i| 0x8de0_0000 | (u32::from(registers[i]) << 16) | (i as u32 * 4));
        let mut machine = load_with_readback(&words, &readback);
        run_upload(&mut machine, words.len());
        assert_eq!(
            machine.run_rsp(checkpoint),
            Some(RspRunReport {
                exit: RspExit::BudgetExhausted,
                retired: checkpoint
            })
        );
        let snapshot = machine.snapshot();
        for attempt in 0..2 {
            if attempt == 1 {
                machine = Machine::new(VirtualAddress(0));
                machine.restore(&snapshot);
            }
            assert_eq!(
                machine.run_rsp(17),
                Some(RspRunReport {
                    exit: RspExit::Break,
                    retired: 17
                })
            );
            run_cpu(&mut machine, ENTRY + 0x50 + 4 * readback.len() as u64);
            let cpu = machine.observe_cpu();
            for (vector, lanes) in [selected, accumulator].into_iter().enumerate() {
                for (pair, [hi, lo]) in lanes.as_chunks::<2>().0.iter().enumerate() {
                    let word = (u32::from(*hi) << 16) | u32::from(*lo);
                    assert_eq!(
                        cpu.register(registers[4 * vector + pair]),
                        Some(word as i32 as i64 as u64),
                        "element {element}, vector {vector}, pair {pair}"
                    );
                }
            }
            for (i, word) in [0xffff_81a5u32, 0xffff_8103, 0xfe, 0xffff_ffff, 0xffff_eff0]
                .into_iter()
                .enumerate()
            {
                assert_eq!(
                    cpu.register(registers[8 + i]),
                    Some(word as i32 as i64 as u64)
                );
            }
        }
    }
}

#[test]
fn unqualified_cop2_encodings_preserve_vector_state_and_the_pending_slot() {
    for word in [
        0x4842_1001,       // noncanonical CFC2
        0x48c1_1801,       // noncanonical CTC2
        mtc2(1, 1, 0) | 1, // noncanonical MTC2
        mfc2(2, 1, 0) | 1, // noncanonical MFC2
    ] {
        let words = [
            0x3401_7e12, // ori r1, zero, $7e12
            mtc2(1, 1, 0),
            0x1000_0001, // beq zero, zero, +1
            word,        // pending slot
            0x0000_000d, // break
        ];
        let mut machine = load(&words);
        run_upload(&mut machine, words.len());
        assert_eq!(
            machine.run_rsp(3),
            Some(RspRunReport {
                exit: RspExit::BudgetExhausted,
                retired: 3
            })
        );
        let digest = machine.state_digest();
        let snapshot = machine.snapshot();
        for _ in 0..2 {
            assert_eq!(
                machine.run_rsp(1),
                Some(RspRunReport {
                    exit: RspExit::UnsupportedInstruction { pc: 12, word },
                    retired: 0
                })
            );
            assert_eq!(machine.state_digest(), digest);
            machine = Machine::new(VirtualAddress(0));
            machine.restore(&snapshot);
            assert_eq!(machine.state_digest(), digest);
        }
    }
}

fn vector_memory_word(store: bool, right: bool, element: u32, offset: i8) -> u32 {
    let opcode = if store { 0x3a } else { 0x32 };
    let subtype = if right { 5 } else { 4 };
    (opcode << 26)
        | (8 << 21)
        | (1 << 16)
        | (subtype << 11)
        | (element << 7)
        | (u32::from(offset as u8) & 0x7f)
}

#[test]
fn rsp_quad_transfers_obey_dmem_boundaries_and_vector_element_rules() {
    // N64brew RSP CPU Core rev. 5539 and pinned nemu64-test LQV/LRV/SQV/SRV
    // expectations. Vector bytes start at $a0 and DMEM at $10 holds $10–$1f.
    for (store, right, address, offset, element, observations, expected) in [
        (
            false,
            false,
            0x10,
            0,
            0,
            [mfc2(4, 1, 0), mfc2(5, 1, 14)],
            [0x1011u32, 0x1e1f],
        ),
        (
            false,
            false,
            0x1d,
            0,
            0,
            [mfc2(4, 1, 0), mfc2(5, 1, 2)],
            [0x1d1e, 0x1fa3],
        ),
        (
            false,
            false,
            0x10,
            0,
            15,
            [mfc2(4, 1, 15), mfc2(5, 1, 14)],
            [0x10a0, 0xffff_ae10],
        ),
        (
            false,
            true,
            0x15,
            0,
            2,
            [mfc2(4, 1, 12), mfc2(5, 1, 14)],
            [0xffff_ac10, 0x1112],
        ),
        (
            false,
            true,
            0x11,
            0,
            5,
            [mfc2(4, 1, 14), mfc2(5, 1, 15)],
            [0xffff_aeaf, 0xffff_afa0],
        ),
        (
            false,
            false,
            0x20,
            -1,
            1,
            [mfc2(4, 1, 0), mfc2(5, 1, 14)],
            [0xffff_a010, 0x1d1e],
        ),
        (
            true,
            false,
            0x1b,
            0,
            14,
            [0x8c04_0018, 0x8c05_001c],
            [0x1819_1aae, 0xafa0_a1a2],
        ),
        (
            true,
            true,
            0x15,
            0,
            14,
            [0x8c04_0010, 0x8c05_0014],
            [0xa9aa_abac, 0xad15_1617],
        ),
        (
            true,
            false,
            0x0e,
            -1,
            4,
            [0x8c04_0ffc, 0x8c05_0000],
            [0x3c3d_a4a5, 0],
        ),
    ] {
        let mut words = Vec::new();
        for (address, value) in [
            (0x10, 0x1011_1213),
            (0x14, 0x1415_1617),
            (0x18, 0x1819_1a1b),
            (0x1c, 0x1c1d_1e1f),
            (0xffc, 0x3c3d_3e3f),
        ] {
            words.extend([
                0x3c01_0000 | (value >> 16),    // lui r1, upper
                0x3421_0000 | (value & 0xffff), // ori r1, r1, lower
                0xac01_0000 | address,          // sw r1, address(zero)
            ]);
        }
        for byte in (0..16).step_by(2) {
            let high = 0xa0 + byte;
            words.extend([0x3401_0000 | (high << 8) | (high + 1), mtc2(1, 1, byte)]);
        }
        words.push(0x3408_0000 | address); // ori r8, zero, address
        let prepared = words.len() as u64;
        let word = vector_memory_word(store, right, element, offset);
        words.extend([
            word,
            observations[0],
            observations[1],
            0xac04_0000, // sw r4, 0(zero)
            0xac05_0004, // sw r5, 4(zero)
            0x0000_000d, // break
        ]);
        let mut machine = load(&words);
        run_upload(&mut machine, words.len());
        assert_eq!(
            machine.run_rsp(prepared),
            Some(RspRunReport {
                exit: RspExit::BudgetExhausted,
                retired: prepared
            })
        );
        let digest = machine.state_digest();
        let snapshot = machine.snapshot();
        for _ in 0..2 {
            assert_eq!(
                machine.run_rsp(6),
                Some(RspRunReport {
                    exit: RspExit::Break,
                    retired: 6
                }),
                "word {word:08x}, base {address:04x}"
            );
            run_cpu(&mut machine, DONE);
            let observed = machine.observe_cpu();
            for (register, value) in [4, 5].into_iter().zip(expected) {
                assert_eq!(
                    observed.register(register),
                    Some(value as i32 as i64 as u64),
                    "word {word:08x}, base {address:04x}, register {register}"
                );
            }
            machine = Machine::new(VirtualAddress(0));
            machine.restore(&snapshot);
            assert_eq!(machine.state_digest(), digest);
        }
    }
}

#[test]
fn fractional_vector_transfers_respect_byte_ranges_and_store_selectors() {
    // Pinned nemu64-test LFV and SFV cases establish the odd first byte,
    // the clipped load range and the store lane choices. For LFV element 1
    // the first temporary lane may add or subtract the selector: the
    // hardware fixture cannot tell them apart, and paraLLEl-RSP subtracts.
    // Both candidate source bytes (0xffc and 0xffe) are odd, so this case
    // holds under either rule.
    let mut words = Vec::new();
    for (address, value) in [
        (0x020, 0xa0a1_a2a3u32),
        (0x024, 0xa4a5_a6a7),
        (0x028, 0xa8a9_aaab),
        (0x02c, 0xacad_aeaf),
        (0xff8, 0xe310_2030),
        (0xffc, 0x2350_8170),
        (0x000, 0xb190_a0b0),
        (0x004, 0xd2d0_e0f0),
    ] {
        words.extend([
            0x3c01_0000 | (value >> 16),
            0x3421_0000 | (value & 0xffff),
            0xac01_0000 | address,
        ]);
    }
    words.extend([
        0xc801_2002, // lqv v1, $20(zero)
        0xc803_2002, // lqv v3, $20(zero)
        0xc804_2002, // lqv v4, $20(zero)
        0x3408_100d,
        0xc901_48ff, // lfv v1[1], -16(r8)
        0xc904_4eff, // lfv v4[13], -16(r8)
        0xe801_2004, // sqv v1, $40(zero)
        0xe804_2005, // sqv v4, $50(zero)
    ]);
    for (lane, value) in [
        0xc000, 0x0880, 0x1100, 0x1980, 0x2200, 0x2a80, 0x3300, 0x3b80,
    ]
    .into_iter()
    .enumerate()
    {
        words.extend([0x3401_0000 | value, mtc2(1, 2, 2 * lane as u32)]);
    }
    let checkpoint = words.len() as u64;
    let mut expected = vec![
        (0x040, 0xa080_5880u32),
        (0x044, 0x6900_7180),
        (0x048, 0x69a9_aaab),
        (0x04c, 0xacad_aeaf),
        (0x050, 0xa0a1_a2a3),
        (0x054, 0xa4a5_a6a7),
        (0x058, 0xa8a9_aaab),
        (0x05c, 0xac80_6900),
    ];
    for (i, (element, [first, second, third, fourth])) in [
        (15, [0x80, 0x11, 0x22, 0x33]),
        (1, [0x66, 0x77, 0x44, 0x55]),
        (4, [0x11, 0x22, 0x33, 0x80]),
        (5, [0x77, 0x44, 0x55, 0x66]),
        (8, [0x44, 0x55, 0x66, 0x77]),
        (11, [0x33, 0x80, 0x11, 0x22]),
        (12, [0x55, 0x66, 0x77, 0x44]),
        (14, [0, 0, 0, 0]),
    ]
    .into_iter()
    .enumerate()
    {
        let start = 0x100 + 16 * i as u32;
        words.extend([
            0xe803_2000 | (start / 16), // Fill the window before each store.
            0x3408_0000 | (start + 21),
            0xe902_487f | (element << 7), // sfv v2[element], -16(r8)
        ]);
        expected.extend([
            (start, 0xa000_a2a3 | (fourth << 16)),
            (start + 4, 0xa400_a6a7 | (first << 16)),
            (start + 8, 0xa800_aaab | (second << 16)),
            (start + 12, 0xac00_aeaf | (third << 16)),
        ]);
    }
    words.push(0x0000_000d);
    let registers: [u8; 20] = std::array::from_fn(|i| 4 + i as u8 + u8::from(i >= 11));
    let readback: Vec<u32> = expected
        .iter()
        .zip(registers.into_iter().cycle())
        .map(|(&(address, _), register)| 0x8de0_0000 | (u32::from(register) << 16) | address)
        .collect();
    let mut machine = load_with_readback(&words, &readback);
    run_upload(&mut machine, words.len());
    assert_eq!(
        machine.run_rsp(checkpoint),
        Some(RspRunReport {
            exit: RspExit::BudgetExhausted,
            retired: checkpoint
        })
    );
    let snapshot = machine.snapshot();
    let remaining = words.len() as u64 - checkpoint;
    for restored in [false, true] {
        if restored {
            machine = Machine::new(VirtualAddress(0));
            machine.restore(&snapshot);
        }
        assert_eq!(
            machine.run_rsp(remaining),
            Some(RspRunReport {
                exit: RspExit::Break,
                retired: remaining
            })
        );
        for (batch, expected) in expected.chunks_exact(registers.len()).enumerate() {
            run_cpu(
                &mut machine,
                ENTRY + 0x50 + 4 * ((batch + 1) * registers.len()) as u64,
            );
            let cpu = machine.observe_cpu();
            for (&(address, word), register) in expected.iter().zip(registers) {
                assert_eq!(
                    cpu.register(register),
                    Some(word as i32 as i64 as u64),
                    "DMEM offset {address:#05x}"
                );
            }
        }
    }
}

#[test]
fn fractional_and_whole_vector_transfers_use_upper_offsets_and_wrap_at_dmem_end() {
    // Expected words follow the pinned nemu64-test (9a8b9f7) LFV, SFV and SWV
    // simulations. Those cases include misalignments of 8 or more, so the
    // 8-byte window start is hardware-backed; the SFV window across the end
    // of DMEM is inferred from 12-bit DMEM wrapping.
    let mut words = Vec::new();
    for (start, count, first) in [
        (0x120u32, 8u32, 0x10u32), // SFV v2[0] window and neighbors
        (0xff0, 8, 0x30),          // SFV v2[12] window across the end of DMEM
        (0x140, 4, 0x50),          // SFV v2[2] window
        (0x160, 7, 0x80),          // LFV v6[8] source window
        (0x180, 7, 0xa0),          // SWV v5[6] window and neighbors
        (0x200, 4, 0xc0),          // v5 contents
        (0x210, 4, 0x60),          // v6 contents before LFV
    ] {
        for index in 0..count {
            let byte = first + 4 * index;
            let value = u32::from_be_bytes([
                byte as u8,
                (byte + 1) as u8,
                (byte + 2) as u8,
                (byte + 3) as u8,
            ]);
            words.extend([
                0x3c01_0000 | (value >> 16),
                0x3421_0000 | (value & 0xffff),
                0xac01_0000 | ((start + 4 * index) & 0xfff),
            ]);
        }
    }
    for (lane, value) in [
        0x1234, 0x5678, 0x9abc, 0xdef0, 0x0f1e, 0x2d3c, 0x4b5a, 0x6978,
    ]
    .into_iter()
    .enumerate()
    {
        words.extend([0x3401_0000 | value, mtc2(1, 2, 2 * lane as u32)]);
    }
    words.extend([
        0xc805_2020, // lqv v5, $200(zero)
        0xc806_2021, // lqv v6, $210(zero)
        0x3408_012d,
        0xe902_4800, // sfv v2[0], 0(r8): misalignment 13 crosses $130
        0x3408_0ffe,
        0xe902_4e00, // sfv v2[12], 0(r8): window crosses $fff
        0x3408_0140,
        0xe902_4900, // sfv v2[2], 0(r8): unassigned selector stores zeros
        0x3408_016b,
        0xc906_4c00, // lfv v6[8], 0(r8): copies temporary lanes 4-7
        0xe806_2022, // sqv v6, $220(zero)
        0x3408_018b,
        0xe905_5300, // swv v5[6], 0(r8): address bit 3 set
        0x0000_000d,
    ]);
    let expected = [
        (0x124, 0x1415_1617u32),
        (0x128, 0x18bd_1a1b),
        (0x12c, 0x1c24_1e1f),
        (0x130, 0x20ac_2223),
        (0x134, 0x2435_2627),
        (0x138, 0x2829_2a2b),
        (0xff4, 0x3435_3637),
        (0xff8, 0x3839_1e3b),
        (0xffc, 0x3c3d_5a3f),
        (0x000, 0x4041_9643),
        (0x004, 0x4445_d247),
        (0x008, 0x4849_4a4b),
        (0x140, 0x0051_5253),
        (0x144, 0x0055_5657),
        (0x148, 0x0059_5a5b),
        (0x14c, 0x005d_5e5f),
        (0x220, 0x6061_6263),
        (0x224, 0x6465_6667),
        (0x228, 0x4580_4780),
        (0x22c, 0x4980_4b80),
        (0x184, 0xa4a5_a6a7),
        (0x188, 0xc3c4_c5c6),
        (0x18c, 0xc7c8_c9ca),
        (0x190, 0xcbcc_cdce),
        (0x194, 0xcfc0_c1c2),
        (0x198, 0xb8b9_babb),
    ];
    let registers: [u8; 20] = std::array::from_fn(|i| 4 + i as u8 + u8::from(i >= 11));
    let readback: Vec<u32> = expected
        .iter()
        .zip(registers.into_iter().cycle())
        .map(|(&(address, _), register)| 0x8de0_0000 | (u32::from(register) << 16) | address)
        .collect();
    let mut machine = load_with_readback(&words, &readback);
    run_upload(&mut machine, words.len());
    assert_eq!(
        machine.run_rsp(words.len() as u64),
        Some(RspRunReport {
            exit: RspExit::Break,
            retired: words.len() as u64
        })
    );
    let mut checked = 0;
    for batch in expected.chunks(registers.len()) {
        checked += batch.len();
        run_cpu(&mut machine, ENTRY + 0x50 + 4 * checked as u64);
        let cpu = machine.observe_cpu();
        for (&(address, word), register) in batch.iter().zip(registers) {
            assert_eq!(
                cpu.register(register),
                Some(word as i32 as i64 as u64),
                "DMEM offset {address:#05x}"
            );
        }
    }
}

#[test]
fn half_vector_transfers_stride_through_wrapping_byte_windows() {
    // Pinned nemu64-test LHV and SHV expectations establish stride, shifts,
    // and the odd source byte and following byte used by SHV.
    for start in [0x060u32, 0xff8] {
        let mut words = Vec::new();
        let initial = [0x1122_3344u32, 0x5566_7788, 0x99aa_bbcc, 0xddee_ff01];
        for base in [0xff8, start] {
            for (index, value) in initial.into_iter().enumerate() {
                let address = (base + 4 * index as u32) & 0xfff;
                words.extend([
                    0x3c01_0000 | (value >> 16),
                    0x3421_0000 | (value & 0xffff),
                    0xac01_0000 | address,
                ]);
            }
        }
        for (lane, value) in [
            0x1234, 0x807f, 0x2345, 0xff80, 0x01aa, 0x55fe, 0x1020, 0x3081,
        ]
        .into_iter()
        .enumerate()
        {
            words.extend([0x3401_0000 | value, mtc2(1, 2, 2 * lane as u32)]);
        }
        words.extend([
            vector_op(0x2a, 0, 1, 2, 2), // Start with nonzero V1 in every lane.
            0x3408_000d,
            0xc901_447f, // lhv v1[8], -16(r8), starting at $ffd after DMEM wrap
        ]);
        let checkpoint = words.len() as u64;
        words.extend([
            0xe801_2004, // sqv v1, $40(zero)
            0x3408_0000 | (start + 21),
            0xe902_47ff, // shv v2[15], -16(r8), starting five bytes into the window
            0x0000_000d,
        ]);
        let addresses = [
            0x40,
            0x44,
            0x48,
            0x4c,
            start,
            start + 4,
            (start + 8) & 0xfff,
            (start + 12) & 0xfff,
        ];
        let readback: [u32; 8] =
            std::array::from_fn(|i| 0x8de4_0000 + ((i as u32) << 16) + addresses[i]);
        let expected = [
            0x7700_0080u32,
            0x1100_2200,
            0x3300_4400,
            0x5500_6600,
            0x11fc_3340,
            0x5502_7769,
            0x99fe_bb8b,
            0xdd00_ff54,
        ];
        let mut machine = load_with_readback(&words, &readback);
        run_upload(&mut machine, words.len());
        assert_eq!(
            machine.run_rsp(checkpoint),
            Some(RspRunReport {
                exit: RspExit::BudgetExhausted,
                retired: checkpoint
            })
        );
        let snapshot = machine.snapshot();
        let remaining = words.len() as u64 - checkpoint;
        for restored in [false, true] {
            if restored {
                machine = Machine::new(VirtualAddress(0));
                machine.restore(&snapshot);
            }
            assert_eq!(
                machine.run_rsp(remaining),
                Some(RspRunReport {
                    exit: RspExit::Break,
                    retired: remaining
                })
            );
            run_cpu(&mut machine, ENTRY + 0x50 + 4 * readback.len() as u64);
            let cpu = machine.observe_cpu();
            for (i, word) in expected.into_iter().enumerate() {
                assert_eq!(
                    cpu.register(4 + i as u8),
                    Some(word as i32 as i64 as u64),
                    "window {start:#05x}, DMEM word {:#05x}",
                    addresses[i]
                );
            }
        }
    }
}

#[test]
fn transposed_vector_transfers_stay_within_the_eight_register_group() {
    // The pinned nemu64-test LTV/STV fixtures give the independent
    // destination register and lane rotations and the wrapped DMEM window.
    let seed = [0xa0a1_a2a3u32, 0xa4a5_a6a7, 0xa8a9_aaab, 0xacad_aeaf];
    let mut words = Vec::new();
    for (address, value) in [
        (0x020, seed[0]),
        (0x024, seed[1]),
        (0x028, seed[2]),
        (0x02c, seed[3]),
        (0xff8, 0x1011_1213),
        (0xffc, 0x1415_1617),
        (0x000, 0x1819_1a1b),
        (0x004, 0x1c1d_1e1f),
    ] {
        words.extend([
            0x3c01_0000 | (value >> 16),
            0x3421_0000 | (value & 0xffff),
            0xac01_0000 | address,
        ]);
    }
    words.extend((7..=16).map(|reg| 0xc800_2002 | (reg << 16)));
    words.extend([
        0x3408_100b,
        0xc90d_5fff, // ltv v13[15], -16(r8), from the window starting at $ff8
    ]);
    let checkpoint = words.len() as u64;
    words.extend([
        0x3408_0175,
        0xe90f_5f81, // stv v15[15], +16(r8), into the window starting at $180
        0x3408_100d,
        0xe90f_5fff, // stv v15[15], -16(r8), crosses the DMEM boundary
        mfc2(4, 7, 0),
        mfc2(5, 16, 0),
        0xac04_00c0,
        0xac05_00c4,
    ]);
    for reg in 8..16 {
        words.push(0xe800_2000 | (reg << 16) | (reg - 4));
    }
    words.push(0x0000_000d);

    let mut expected = Vec::new();
    for (vector, (word, value)) in [
        (0, 0xa0a1_191au32), // v8 lane 1
        (1, 0x1b1c_a6a7),
        (1, 0xa4a5_1d1e),
        (2, 0x1f10_aaab),
        (2, 0xa8a9_1112),
        (3, 0x1314_aeaf),
        (3, 0xacad_1516),
        (0, 0x1718_a2a3), // v15 lane 0
    ]
    .into_iter()
    .enumerate()
    {
        let mut lanes = seed;
        lanes[word] = value;
        expected.extend(
            lanes
                .into_iter()
                .enumerate()
                .map(|(i, value)| (0x40 + 0x10 * vector as u32 + 4 * i as u32, value)),
        );
    }
    expected.extend([(0xc0, 0xffff_a0a1), (0xc4, 0xffff_a0a1)]);
    for start in [0x180u32, 0xff8] {
        for (i, word) in [0x1213_1415, 0x1617_1819, 0x1a1b_1c1d, 0x1e1f_1011]
            .into_iter()
            .enumerate()
        {
            expected.push(((start + 4 * i as u32) & 0xfff, word));
        }
    }
    let registers: [u8; 21] = std::array::from_fn(|i| 4 + i as u8 + u8::from(i >= 11));
    let readback: Vec<u32> = expected
        .iter()
        .zip(registers.into_iter().cycle())
        .map(|(&(address, _), register)| 0x8de0_0000 | (u32::from(register) << 16) | address)
        .collect();
    let mut machine = load_with_readback(&words, &readback);
    run_upload(&mut machine, words.len());
    assert_eq!(
        machine.run_rsp(checkpoint),
        Some(RspRunReport {
            exit: RspExit::BudgetExhausted,
            retired: checkpoint
        })
    );
    let snapshot = machine.snapshot();
    let remaining = words.len() as u64 - checkpoint;
    for restored in [false, true] {
        if restored {
            machine = Machine::new(VirtualAddress(0));
            machine.restore(&snapshot);
        }
        assert_eq!(
            machine.run_rsp(remaining),
            Some(RspRunReport {
                exit: RspExit::Break,
                retired: remaining
            })
        );
        for (batch, expected) in expected.chunks_exact(registers.len()).enumerate() {
            run_cpu(
                &mut machine,
                ENTRY + 0x50 + 4 * ((batch + 1) * registers.len()) as u64,
            );
            let cpu = machine.observe_cpu();
            for (&(address, word), register) in expected.iter().zip(registers) {
                assert_eq!(
                    cpu.register(register),
                    Some(word as i32 as i64 as u64),
                    "DMEM offset {address:#05x}"
                );
            }
        }
    }
}

#[test]
fn packed_vector_transfers_wrap_the_load_window_and_store_elements() {
    // Pinned nemu64-test LPV/LUV and SPV/SUV cases establish 16-byte
    // load windows, full vector replacement, and the two store shifts.
    let mut words = Vec::new();
    for (offset, value) in [
        (0x020, 0x1020_3040u32),
        (0x024, 0x5060_7080),
        (0x028, 0x90a0_b0c0),
        (0x02c, 0xd0e0_f0ff),
        (0xff8, 0x5566_7788),
        (0xffc, 0x99aa_bbcc),
        (0x000, 0x1122_3344),
        (0x004, 0x5566_7788),
        (0x064, 0x1122_3344),
        (0x068, 0x5566_7788),
        (0x06c, 0x99aa_bbcc),
    ] {
        words.extend([
            0x3c01_0000 | (value >> 16),
            0x3421_0000 | (value & 0xffff),
            0xac01_0000 | offset,
        ]);
    }
    words.extend([
        0xc801_2002, // lqv v1, $20(zero)
        0xc802_2002, // lqv v2, $20(zero)
        0x3408_001b,
        0xc901_3301, // lpv v1[6], +8(r8), reading $2d..$2f then $20..$24
        0x3408_1003,
        0xc902_38ff, // luv v2[1], -8(r8), reading $ffa..$fff then $0..$1
        0xe801_2004, // sqv v1, $40(zero)
        0xe802_2005, // sqv v2, $50(zero)
    ]);
    for (lane, value) in [
        0x0180, 0x8240, 0x03ff, 0x0480, 0x8580, 0x06ff, 0x8740, 0x0880,
    ]
    .into_iter()
    .enumerate()
    {
        words.extend([0x3401_0000 | value, mtc2(1, 3, 2 * lane as u32)]);
    }
    let checkpoint = words.len() as u64;
    words.extend([
        0x3408_1005,
        0xe903_337f, // spv v3[6], -8(r8), crossing $fff
        0x3408_005d,
        0xe903_3b81, // suv v3[7], +8(r8), starting at $65
        0x0000_000d,
    ]);
    let expected = [
        (0x040, 0xe000_f000u32),
        (0x044, 0xff00_1000),
        (0x048, 0x2000_3000),
        (0x04c, 0x4000_5000),
        (0x050, 0x3b80_4400),
        (0x054, 0x4c80_5500),
        (0x058, 0x5d80_6600),
        (0x05c, 0x0880_1100),
        (0xffc, 0x9987_0803),
        (0x000, 0x0407_090b),
        (0x004, 0x0d66_7788),
        (0x064, 0x1111_0182),
        (0x068, 0x0304_8506),
        (0x06c, 0x87aa_bbcc),
    ];
    let registers: [u8; 14] = std::array::from_fn(|i| 4 + i as u8 + u8::from(i >= 11));
    let readback: [u32; 14] =
        std::array::from_fn(|i| 0x8de0_0000 | (u32::from(registers[i]) << 16) | expected[i].0);
    let mut machine = load_with_readback(&words, &readback);
    run_upload(&mut machine, words.len());
    assert_eq!(
        machine.run_rsp(checkpoint),
        Some(RspRunReport {
            exit: RspExit::BudgetExhausted,
            retired: checkpoint
        })
    );
    let snapshot = machine.snapshot();
    let remaining = words.len() as u64 - checkpoint;
    for restored in [false, true] {
        if restored {
            machine = Machine::new(VirtualAddress(0));
            machine.restore(&snapshot);
        }
        assert_eq!(
            machine.run_rsp(remaining),
            Some(RspRunReport {
                exit: RspExit::Break,
                retired: remaining
            })
        );
        run_cpu(&mut machine, ENTRY + 0x50 + 4 * readback.len() as u64);
        let cpu = machine.observe_cpu();
        for ((offset, word), register) in expected.into_iter().zip(registers) {
            assert_eq!(
                cpu.register(register),
                Some(word as i32 as i64 as u64),
                "DMEM offset {offset:#05x}"
            );
        }
    }
}

#[test]
fn whole_vector_store_rotates_while_the_lwv_encoding_leaves_vector_intact() {
    // The pinned nemu64-test LWV and SWV cases establish the inert load
    // encoding and the full-window store rotation, respectively.
    let mut words = Vec::new();
    for (address, value) in [
        (0x020, 0xa0a1_a2a3u32),
        (0x024, 0xa4a5_a6a7),
        (0x028, 0xa8a9_aaab),
        (0x02c, 0xacad_aeaf),
        (0xff4, 0x1122_3344),
        (0xffc, 0x4455_6677),
        (0x000, 0x8899_aabb),
        (0x008, 0xbbcc_ddee),
        (0x0fc, 0x8877_6655),
        (0x110, 0xccbb_aa99),
    ] {
        words.extend([
            0x3c01_0000 | (value >> 16),
            0x3421_0000 | (value & 0xffff),
            0xac01_0000 | address,
        ]);
    }
    words.extend([
        0xc801_2002, // lqv v1, $20(zero)
        0xc802_2002, // lqv v2, $20(zero)
        0x3408_100d,
        0xc901_50ff, // inert LWV encoding with element 1 and -16(r8)
    ]);
    let checkpoint = words.len() as u64;
    words.extend([
        0xe801_2004, // sqv v1, $40(zero)
        0x3408_00f5,
        0xe902_5381, // swv v2[7], +16(r8), window starts at $100
        0x3408_100d,
        0xe902_53ff, // swv v2[7], -16(r8), window crosses $fff
        0x0000_000d,
    ]);
    let expected = [
        (0x040, 0xa0a1_a2a3u32),
        (0x044, 0xa4a5_a6a7),
        (0x048, 0xa8a9_aaab),
        (0x04c, 0xacad_aeaf),
        (0x0fc, 0x8877_6655),
        (0x100, 0xa2a3_a4a5),
        (0x104, 0xa6a7_a8a9),
        (0x108, 0xaaab_acad),
        (0x10c, 0xaeaf_a0a1),
        (0x110, 0xccbb_aa99),
        (0xff4, 0x1122_3344),
        (0xff8, 0xa2a3_a4a5),
        (0xffc, 0xa6a7_a8a9),
        (0x000, 0xaaab_acad),
        (0x004, 0xaeaf_a0a1),
        (0x008, 0xbbcc_ddee),
    ];
    let registers: [u8; 16] = std::array::from_fn(|i| 4 + i as u8 + u8::from(i >= 11));
    let readback: [u32; 16] =
        std::array::from_fn(|i| 0x8de0_0000 | (u32::from(registers[i]) << 16) | expected[i].0);
    let mut machine = load_with_readback(&words, &readback);
    run_upload(&mut machine, words.len());
    assert_eq!(
        machine.run_rsp(checkpoint),
        Some(RspRunReport {
            exit: RspExit::BudgetExhausted,
            retired: checkpoint
        })
    );
    let snapshot = machine.snapshot();
    let remaining = words.len() as u64 - checkpoint;
    for restored in [false, true] {
        if restored {
            machine = Machine::new(VirtualAddress(0));
            machine.restore(&snapshot);
        }
        assert_eq!(
            machine.run_rsp(remaining),
            Some(RspRunReport {
                exit: RspExit::Break,
                retired: remaining
            })
        );
        run_cpu(&mut machine, ENTRY + 0x50 + 4 * readback.len() as u64);
        let cpu = machine.observe_cpu();
        for ((offset, word), register) in expected.into_iter().zip(registers) {
            assert_eq!(
                cpu.register(register),
                Some(word as i32 as i64 as u64),
                "DMEM offset {offset:#05x}"
            );
        }
    }
}

#[test]
fn sized_vector_transfers_wrap_dmem_and_keep_the_load_store_asymmetry() {
    // SGI RSP Programmer's Guide p. 49 gives width/scale. The pinned
    // n64-systemtest vector loads/stores (196f542) cover odd byte selectors,
    // truncating loads, unaligned DMEM wrap, and wrapping store elements.
    for (subtype, element, clipped, full, stores) in [
        (
            0,
            6,
            [0xa0a1_a2a3u32, 0xa4a5_44a7, 0xa8a9_aaab, 0xacad_aeaf],
            [0x44a1_a2a3, 0xa4a5_a6a7],
            [0x1122_33af, 0x5566_7788, 0x99aa_bbcc],
        ),
        (
            1,
            15,
            [0xa0a1_a2a3, 0xa4a5_a6a7, 0xa8a9_aaab, 0xacad_ae44],
            [0x4455_a2a3, 0xa4a5_a6a7],
            [0x1122_33af, 0xa066_7788, 0x99aa_bbcc],
        ),
        (
            2,
            14,
            [0xa0a1_a2a3, 0xa4a5_a6a7, 0xa8a9_aaab, 0xacad_4455],
            [0x4455_6677, 0xa4a5_a6a7],
            [0x1122_33af, 0xa0a1_a288, 0x99aa_bbcc],
        ),
        (
            3,
            11,
            [0xa0a1_a2a3, 0xa4a5_a6a7, 0xa8a9_aa44, 0x5566_7788],
            [0x4455_6677, 0x8899_aabb],
            [0x1122_33af, 0xa0a1_a2a3, 0xa4a5_a6cc],
        ),
    ] {
        let mut words = Vec::new();
        for (offset, value) in [
            (0x0ffc, 0x1122_3344u32),
            (0x0000, 0x5566_7788),
            (0x0004, 0x99aa_bbcc),
            (0x0020, 0xa0a1_a2a3),
            (0x0024, 0xa4a5_a6a7),
            (0x0028, 0xa8a9_aaab),
            (0x002c, 0xacad_aeaf),
        ] {
            words.extend([
                0x3c01_0000 | (value >> 16),
                0x3421_0000 | (value & 0xffff),
                0xac01_0000 | offset,
            ]);
        }
        let base = [0x1000, 0x1001, 0x1003, 0x1007][subtype as usize];
        let sized = (subtype << 11) | 0x7f; // signed displacement -1
        words.extend([
            0xc801_2002,                          // lqv v1, $20(zero)
            0xc802_2002,                          // lqv v2, $20(zero)
            0xc803_2002,                          // lqv v3, $20(zero)
            0x3408_0000 | base, // ori r8, zero, base, so the transfer starts at $fff
            0xc901_0000 | sized | (element << 7), // sized load into v1[element]
            0xc903_0000 | sized, // sized load into v3[0]
        ]);
        let checkpoint = words.len() as u64;
        words.extend([
            0xe801_2004,         // sqv v1, $40(zero)
            0xe803_2005,         // sqv v3, $50(zero)
            0xe902_0780 | sized, // sized store from v2[15]
            0x0000_000d,
        ]);
        let offsets = [0x40, 0x44, 0x48, 0x4c, 0x50, 0x54, 0x58, 0x5c, 0xffc, 0, 4];
        let readback: [u32; 11] =
            std::array::from_fn(|index| 0x8de0_0000 | ((4 + index as u32) << 16) | offsets[index]);
        let mut machine = load_with_readback(&words, &readback);
        run_upload(&mut machine, words.len());
        assert_eq!(
            machine.run_rsp(checkpoint),
            Some(RspRunReport {
                exit: RspExit::BudgetExhausted,
                retired: checkpoint
            }),
            "subtype {subtype}"
        );
        let snapshot = machine.snapshot();
        for attempt in 0..2 {
            if attempt == 1 {
                machine = Machine::new(VirtualAddress(0));
                machine.restore(&snapshot);
            }
            assert_eq!(
                machine.run_rsp(4),
                Some(RspRunReport {
                    exit: RspExit::Break,
                    retired: 4
                })
            );
            run_cpu(&mut machine, ENTRY + 0x50 + 4 * readback.len() as u64);
            let cpu = machine.observe_cpu();
            let expected = clipped
                .into_iter()
                .chain(full)
                .chain([0xa8a9_aaab, 0xacad_aeaf])
                .chain(stores);
            for (index, word) in expected.enumerate() {
                assert_eq!(
                    cpu.register(4 + index as u8),
                    Some(word as i32 as i64 as u64),
                    "subtype {subtype}, DMEM +{:#05x}",
                    offsets[index]
                );
            }
        }
    }
}

#[test]
fn sized_vector_transfers_preserve_bytes_at_contiguous_and_wrapped_boundaries() {
    // The sized load ends at $fff, writes from vector byte 3, and preserves
    // the other vector bytes. The same sized store begins at odd DMEM $61.
    // A second store at $fff wraps within DMEM and leaves IMEM word zero alone.
    for (subtype, last_span, vector_words, odd_store, wrapped_store) in [
        (
            1,
            0xffe,
            [0xa0a1_a277u32, 0x88a5_a6a7, 0xa8a9_aaab, 0xacad_aeaf],
            [0xd077_88d3, 0xd4d5_d6d7, 0xd8d9_dadb],
            [0x5566_7777, 0x8861_6263, 0x6465_6667],
        ),
        (
            2,
            0xffc,
            [0xa0a1_a255, 0x6677_88a7, 0xa8a9_aaab, 0xacad_aeaf],
            [0xd055_6677, 0x88d5_d6d7, 0xd8d9_dadb],
            [0x5566_7755, 0x6677_8863, 0x6465_6667],
        ),
        (
            3,
            0xff8,
            [0xa0a1_a211, 0x2233_4455, 0x6677_88ab, 0xacad_aeaf],
            [0xd011_2233, 0x4455_6677, 0x88d9_dadb],
            [0x5566_7711, 0x2233_4455, 0x6677_8867],
        ),
    ] {
        let mut words = Vec::new();
        for (address, value) in [
            (0x000, 0x6061_6263u32),
            (0x004, 0x6465_6667),
            (0x020, 0xa0a1_a2a3),
            (0x024, 0xa4a5_a6a7),
            (0x028, 0xa8a9_aaab),
            (0x02c, 0xacad_aeaf),
            (0x060, 0xd0d1_d2d3),
            (0x064, 0xd4d5_d6d7),
            (0x068, 0xd8d9_dadb),
            (0xff8, 0x1122_3344),
            (0xffc, 0x5566_7788),
        ] {
            words.extend([
                0x3c01_0000 | (value >> 16),
                0x3421_0000 | (value & 0xffff),
                0xac01_0000 | address,
            ]);
        }
        let sized = (subtype << 11) | (3 << 7);
        words.extend([
            0xc801_2002, // lqv v1, $20(zero), the untouched-byte template
            0x3408_0000 | last_span,
            0xc901_0000 | sized, // sized load into v1[3]
            0xe801_2004,         // sqv v1, $40(zero), the observed full vector
            0x3408_0061,
            0xe901_0000 | sized, // sized store from v1[3] to odd DMEM
            0x3408_0fff,
            0xe901_0000 | sized, // sized store from v1[3] across the DMEM boundary
            0x0000_000d,
        ]);
        let offsets = [
            0x40, 0x44, 0x48, 0x4c, 0x60, 0x64, 0x68, 0xffc, 0, 4, 0x1000,
        ];
        let readback: [u32; 11] =
            std::array::from_fn(|index| 0x8de0_0000 | ((4 + index as u32) << 16) | offsets[index]);
        let mut machine = load_with_readback(&words, &readback);
        run_upload(&mut machine, words.len());
        assert_eq!(
            machine.run_rsp(words.len() as u64),
            Some(RspRunReport {
                exit: RspExit::Break,
                retired: words.len() as u64,
            })
        );
        run_cpu(&mut machine, ENTRY + 0x50 + 4 * readback.len() as u64);
        let cpu = machine.observe_cpu();
        for (index, expected) in vector_words
            .into_iter()
            .chain(odd_store)
            .chain(wrapped_store)
            .chain([0x3c01_6061]) // the independently uploaded first IMEM word
            .enumerate()
        {
            assert_eq!(
                cpu.register(4 + index as u8),
                Some(expected as i32 as i64 as u64),
                "subtype {subtype}, SP-memory offset {:#05x}",
                offsets[index],
            );
        }
    }
}

#[test]
fn vco_transfers_sign_extend_and_respect_control_register_aliases() {
    let words = [
        0x3401_80ff, // ori r1, zero, $80ff
        0x48c1_2780, // ctc2 r1, control register 4 (VCO), ignored element 15
        0x4844_e080, // cfc2 r4, control register 28 (VCO), ignored element 1
        0xac04_0000, // sw r4, 0(zero)
        0x0000_000d, // break
    ];
    let mut machine = load(&words);
    run_upload(&mut machine, words.len());
    assert_eq!(
        machine.run_rsp(words.len() as u64),
        Some(RspRunReport {
            exit: RspExit::Break,
            retired: words.len() as u64
        })
    );
    run_cpu(&mut machine, DONE);
    assert_eq!(
        machine.observe_cpu().register(4),
        Some(0xffff_ffff_ffff_80ff)
    );
}

#[test]
fn vector_absolute_saturates_destination_without_clamping_the_accumulator() {
    // SGI RSP Programmer's Guide pp. 67–68 and nemu64-test VABS
    // establish the sign-controlled lanes and the distinct minimum edge.
    let sign = [0xffff, 0x8000, 0, 0x7fff, 0, 1, 0xffff, 1];
    let operand = [0x8000, 0x7fff, 0xffff, 0x8000, 1, 0xffff, 0, 0x1234];
    for (element, destination, vector, accumulator) in [
        (
            0,
            1,
            [0x7fffu16, 0x8001, 0, 0x8000, 0, 0xffff, 0, 0x1234],
            [0x8000u16, 0x8001, 0, 0x8000, 0, 0xffff, 0, 0x1234],
        ),
        (
            8,
            2,
            [0x7fff, 0x7fff, 0, 0x8000, 0, 0x8000, 0x7fff, 0x8000],
            [0x8000, 0x8000, 0, 0x8000, 0, 0x8000, 0x8000, 0x8000],
        ),
    ] {
        let mut words = Vec::new();
        for (register, values) in [(1, sign), (2, operand)] {
            for (lane, value) in values.into_iter().enumerate() {
                words.extend([0x3401_0000 | value, mtc2(1, register, 2 * lane as u32)]);
            }
        }
        words.extend([
            0x3401_81a5,
            0x48c1_0000, // VCO
            0x3401_8103,
            0x48c1_0800, // VCC
            0x3401_00fe,
            0x48c1_1000, // VCE
            vector_op(0x13, element, destination, 1, 2),
        ]);
        let checkpoint = words.len() as u64;
        words.extend([
            vector_op(0x1d, 10, 3, 0, 0),
            0xe800_2000 | (destination << 16), // sqv vd, 0(zero)
            0xe803_2001,                       // sqv low accumulator, $10(zero)
            0x4844_0000,
            0x4845_0800,
            0x4846_1000,
            0xac04_0020,
            0xac05_0024,
            0xac06_0028,
            0x0000_000d,
        ]);
        let readback: [u32; 11] =
            std::array::from_fn(|i| 0x8de0_0000 | ((4 + i as u32) << 16) | (i as u32 * 4));
        let mut machine = load_with_readback(&words, &readback);
        run_upload(&mut machine, words.len());
        assert_eq!(
            machine.run_rsp(checkpoint),
            Some(RspRunReport {
                exit: RspExit::BudgetExhausted,
                retired: checkpoint
            }),
            "selector {element}"
        );
        let snapshot = machine.snapshot();
        for attempt in 0..2 {
            if attempt == 1 {
                machine = Machine::new(VirtualAddress(0));
                machine.restore(&snapshot);
            }
            assert_eq!(
                machine.run_rsp(10),
                Some(RspRunReport {
                    exit: RspExit::Break,
                    retired: 10
                })
            );
            run_cpu(&mut machine, ENTRY + 0x50 + 4 * readback.len() as u64);
            let cpu = machine.observe_cpu();
            for (group, lanes) in [vector, accumulator].into_iter().enumerate() {
                for (pair, [hi, lo]) in lanes.as_chunks::<2>().0.iter().enumerate() {
                    let word = (u32::from(*hi) << 16) | u32::from(*lo);
                    assert_eq!(
                        cpu.register((4 + 4 * group + pair) as u8),
                        Some(word as i32 as i64 as u64),
                        "selector {element}, group {group}, pair {pair}"
                    );
                }
            }
            assert_eq!(cpu.register(12), Some(0xffff_ffff_ffff_81a5));
            assert_eq!(cpu.register(13), Some(0xffff_ffff_ffff_8103));
            assert_eq!(cpu.register(14), Some(0xfe));
        }
    }
}

#[test]
fn vector_add_sub_preserves_carry_borrow_and_unclamped_accumulator() {
    // Pinned nemu64-test vector arithmetic expectations and the
    // paraLLEl-RSP comparator. The packed result is VCO:accumulator-low.
    for (function, element, input_flags, lane, result, packed) in [
        (0x14, 0, 0xffff, 2, 0x8000u16, 0x0011_8000u32), // VADDC carries in lanes 0, 4
        (0x15, 0, 0xffff, 1, 0xffff, 0x0f02_ffff),       // VSUBC borrows in 1, nonzero in 0–3
        (0x10, 0, 0xff05, 2, 0x7fff, 0x0000_8001),       // VADD upper saturation with carry
        (0x10, 0, 0xff05, 4, 0x8000, 0x0000_0000),       // VADD lower saturation
        (0x11, 0, 0xff09, 3, 0x8000, 0x0000_7ffe),       // VSUB lower saturation with borrow
        (0x10, 11, 0x0001, 0, 0x0001, 0x0000_0001),      // VADD using broadcast lane 3
    ] {
        let left = [
            0xffff, 0x0000, 0x7fff, 0x8000, 0x8000, 0x7fff, 0x0001, 0x1234,
        ];
        let right = [
            0x0001, 0x0001, 0x0001, 0x0001, 0x8000, 0x7fff, 0x0001, 0x1234,
        ];
        let mut words = Vec::new();
        for (register, values) in [(1, left), (2, right)] {
            for (lane, value) in values.into_iter().enumerate() {
                words.extend([0x3401_0000 | value, mtc2(1, register, 2 * lane as u32)]);
            }
        }
        words.extend([
            0x3401_0000 | input_flags,
            0x48c1_0000, // ctc2 r1, VCO
        ]);
        let before_operation = words.len() as u64;
        words.extend([
            vector_op(function, element, 2, 1, 2), // alias destination with Vt
            vector_op(0x1d, 10, 3, 0, 0),          // vsar v3, accumulator low
            mfc2(4, 2, lane * 2),
            mfc2(5, 3, lane * 2),
            0x4846_0000, // cfc2 r6, VCO
            0x30a5_ffff, // andi r5, r5, $ffff
            0x0006_3400, // sll r6, r6, 16
            0x00a6_2825, // or r5, r5, r6
            0xac04_0000, // sw r4, 0(zero)
            0xac05_0004, // sw r5, 4(zero)
            0x0000_000d, // break
        ]);
        let mut machine = load(&words);
        run_upload(&mut machine, words.len());
        assert_eq!(
            machine.run_rsp(before_operation),
            Some(RspRunReport {
                exit: RspExit::BudgetExhausted,
                retired: before_operation
            })
        );
        let snapshot = machine.snapshot();
        let digest = machine.state_digest();
        for _ in 0..2 {
            assert_eq!(
                machine.run_rsp(11),
                Some(RspRunReport {
                    exit: RspExit::Break,
                    retired: 11
                }),
                "function {function:02x}, lane {lane}"
            );
            run_cpu(&mut machine, DONE);
            assert_eq!(
                machine.observe_cpu().register(4),
                Some(result as i16 as i64 as u64),
                "result function {function:02x}, lane {lane}"
            );
            assert_eq!(
                machine.observe_cpu().register(5),
                Some(packed as i32 as i64 as u64),
                "VCO and accumulator function {function:02x}, lane {lane}"
            );
            machine = Machine::new(VirtualAddress(0));
            machine.restore(&snapshot);
            assert_eq!(machine.state_digest(), digest);
        }
    }
}

#[test]
fn vector_comparisons_use_vco_and_merge_replays_live_vcc() {
    // SGI RSP Programmer's Guide pp. 70–72 and the compare/merge
    // expectations in nemu64-test (9a8b9f7). In lanes 0–3 the
    // operands tie, with VCO respectively clear, low, high, and both.
    let left = [5, 5, 5, 5, 0x8000, 0x7fff, 0xffff, 0];
    let right = [5, 5, 5, 5, 0x7fff, 0x8000, 0, 0xffff];
    for (function, element, flags, selected) in [
        (
            0x20,
            0,
            0x0058u16,
            [5u16, 5, 5, 5, 0x8000, 0x8000, 0xffff, 0xffff],
        ),
        (0x21, 0, 0x0003, [5, 5, 5, 5, 0x7fff, 0x8000, 0, 0xffff]),
        (0x22, 0, 0x00fc, [5, 5, 5, 5, 0x8000, 0x7fff, 0xffff, 0]),
        (0x23, 0, 0x00a7, [5, 5, 5, 5, 0x7fff, 0x7fff, 0, 0]),
        (
            0x27,
            13,
            0x81a5,
            [5, 0x8000, 5, 0x8000, 0x8000, 0x7fff, 0x8000, 0],
        ),
    ] {
        let mut words = Vec::new();
        for (register, values) in [(1, left), (2, right)] {
            for (lane, value) in values.into_iter().enumerate() {
                words.extend([0x3401_0000 | value, mtc2(1, register, 2 * lane as u32)]);
            }
        }
        words.extend([
            0x3401_0c0a,
            0x48c1_0000, // ctc2 r1, VCO
            0x3401_81a5,
            0x48c1_2f80, // ctc2 r1, VCC alias 5, ignored element 15
        ]);
        let checkpoint = words.len() as u64;
        words.extend([
            vector_op(function, element, 2, 1, 2),
            vector_op(0x1d, 10, 3, 0, 0),
            0xe802_2000, // sqv v2, 0(zero)
            0xe803_2001, // sqv v3, $10(zero)
            0x4845_0000, // cfc2 r5, VCO
            0x4846_e880, // cfc2 r6, VCC alias 29, ignored element 1
            0xac05_0020,
            0xac06_0024,
            0x0000_000d,
        ]);
        let readback: [u32; 10] = std::array::from_fn(|index| {
            0x8de0_0000 | ((4 + index as u32) << 16) | (index as u32 * 4)
        });
        let mut machine = load_with_readback(&words, &readback);
        run_upload(&mut machine, words.len());
        assert_eq!(
            machine.run_rsp(checkpoint),
            Some(RspRunReport {
                exit: RspExit::BudgetExhausted,
                retired: checkpoint
            })
        );
        let snapshot = machine.snapshot();
        for attempt in 0..2 {
            if attempt == 1 {
                machine = Machine::new(VirtualAddress(0));
                machine.restore(&snapshot);
            }
            assert_eq!(
                machine.run_rsp(9),
                Some(RspRunReport {
                    exit: RspExit::Break,
                    retired: 9
                }),
                "function {function:#04x}"
            );
            run_cpu(&mut machine, ENTRY + 0x50 + 4 * readback.len() as u64);
            let cpu = machine.observe_cpu();
            for (pair, [first, second]) in selected.as_chunks::<2>().0.iter().enumerate() {
                let pair = pair as u8;
                let expected = (u32::from(*first) << 16) | u32::from(*second);
                let expected = Some(expected as i32 as i64 as u64);
                assert_eq!(
                    cpu.register(4 + pair),
                    expected,
                    "destination function {function:#04x}, pair {pair}"
                );
                assert_eq!(
                    cpu.register(8 + pair),
                    expected,
                    "accumulator function {function:#04x}, pair {pair}"
                );
            }
            assert_eq!(cpu.register(12), Some(0), "VCO after {function:#04x}");
            assert_eq!(
                cpu.register(13),
                Some(flags as i16 as i64 as u64),
                "VCC after {function:#04x}"
            );
        }
    }
}

#[test]
fn clipping_consumes_live_vcc_vco_and_vce_after_restore() {
    // SGI RSP Programmer's Guide pp. 37–38, 70–72 and the
    // nemu64-test clip cases (9a8b9f7) establish the lane rules.
    let high_left = [0, 1, 0x7fff, 0x8000, 0xffff, 0x4000, 0x8000, 0xfffe];
    let high_right = [0xffff, 0xffff, 0x8000, 0x7fff, 2, 0x7fff, 0xffff, 0xfffe];
    let low_left = [0xffff, 1, 1, 0xffff, 0, 0xffff, 0xffff, 1];
    let low_right = [1, 0xffff, 1, 2, 0, 1, 0, 0xfffd];
    for (function, selected, [vco, vcc, vce]) in [
        (
            0x25,
            [1u16, 1, 0x8000, 0x8001, 0xffff, 0x4000, 0x8000, 0xfffe],
            [0x701fu16, 0x87cf, 0x000d],
        ),
        (
            0x24,
            [0xffff, 1, 0xffff, 0xffff, 0, 0xffff, 0xffff, 1],
            [0x0000, 0x07c5, 0x0000],
        ),
        (
            0x26,
            [0, 1, 0x7fff, 0x8000, 0xffff, 0x4000, 0x8000, 0xfffe],
            [0x0000, 0x87cd, 0x0000],
        ),
    ] {
        let mut words = Vec::new();
        for (register, values) in [
            (1, high_left),
            (2, high_right),
            (4, low_left),
            (5, low_right),
        ] {
            for (lane, value) in values.into_iter().enumerate() {
                words.extend([0x3401_0000 | value, mtc2(1, register, 2 * lane as u32)]);
            }
        }
        words.extend([
            0x3401_81a5,
            0x48c1_0000, // ctc2 r1, VCO
            0x3401_12fe,
            0x48c1_fb80, // ctc2 r1, VCE alias 31, ignored element 7
            0x484b_1480, // cfc2 r11, VCE, ignored element 9
        ]);
        let (vs, vt) = if function == 0x24 {
            words.push(vector_op(0x25, 0, 7, 1, 2)); // VCH prepares the live flags for VCL
            (4, 5)
        } else {
            (1, 2)
        };
        let checkpoint = words.len() as u64;
        words.extend([
            vector_op(function, 0, vt, vs, vt),
            vector_op(0x1d, 10, 3, 0, 0),
            0xe800_2000 | (vt << 16), // sqv vd, 0(zero)
            0xe803_2001,              // sqv v3, $10(zero)
            0x4848_0000,              // cfc2 r8, VCO
            0x4849_0800,              // cfc2 r9, VCC
            0x484a_3080,              // cfc2 r10, VCE alias 6, ignored element 1
            0xac08_0020,
            0xac09_0024,
            0xac0a_0028,
            0xac0b_002c,
            0x0000_000d,
        ]);
        let registers: [u8; 12] = std::array::from_fn(|i| 4 + i as u8 + u8::from(i == 11));
        let readback: [u32; 12] =
            std::array::from_fn(|i| 0x8de0_0000 | (u32::from(registers[i]) << 16) | (i as u32 * 4));
        let mut machine = load_with_readback(&words, &readback);
        run_upload(&mut machine, words.len());
        assert_eq!(
            machine.run_rsp(checkpoint),
            Some(RspRunReport {
                exit: RspExit::BudgetExhausted,
                retired: checkpoint
            })
        );
        let snapshot = machine.snapshot();
        for attempt in 0..2 {
            if attempt == 1 {
                machine = Machine::new(VirtualAddress(0));
                machine.restore(&snapshot);
            }
            assert_eq!(
                machine.run_rsp(12),
                Some(RspRunReport {
                    exit: RspExit::Break,
                    retired: 12
                }),
                "function {function:#04x}"
            );
            run_cpu(&mut machine, ENTRY + 0x50 + 4 * readback.len() as u64);
            let cpu = machine.observe_cpu();
            for (i, [hi, lo]) in selected.as_chunks::<2>().0.iter().enumerate() {
                let word = (u32::from(*hi) << 16) | u32::from(*lo);
                let expected = Some(word as i32 as i64 as u64);
                assert_eq!(
                    cpu.register(registers[i]),
                    expected,
                    "destination {function:#04x}, pair {i}"
                );
                assert_eq!(
                    cpu.register(registers[4 + i]),
                    expected,
                    "accumulator {function:#04x}, pair {i}"
                );
            }
            for (i, flag) in [vco, vcc, vce, 0xfe].into_iter().enumerate() {
                assert_eq!(
                    cpu.register(registers[8 + i]),
                    Some(flag as i16 as i64 as u64),
                    "control {i} after function {function:#04x}"
                );
            }
        }
    }
}

#[test]
fn vector_products_restore_all_accumulator_slices() {
    // Expected values follow SGI's RSP Programmer's Guide, pp. 61–64,
    // and the fractional and partial-product cases in nemu64-test (9a8b9f7).
    let left = [0x8000, 0x8000, 1, 1, 1, 0x7fff, 0xe000, 0x4000];
    let right = [
        0x8000, 0x7fff, 0x4000, 0xc000, 0xbfff, 0x7fff, 0xffff, 0x4000,
    ];
    // 48-bit accumulator lanes, in high:middle:low order.
    let straight = [
        0x0000_8000_8000u64,
        0xffff_8001_8000,
        0x0000_0001_0000,
        0,
        0xffff_ffff_fffe,
        0x0000_7ffe_8002,
        0x0000_0000_c000,
        0x0000_2000_8000,
    ];
    let broadcast = [
        0xffff_c000_8000,
        0xffff_c000_8000,
        0x0000_0001_0000,
        0x0000_0001_0000,
        0x0000_0001_0000,
        0x0000_4000_0000,
        0xffff_f000_8000,
        0x0000_2000_8000,
    ];
    let accumulated = [
        0x0001_0000_8000,
        0xffff_0002_8000,
        0x0000_0001_8000,
        0xffff_ffff_8000,
        0xffff_ffff_7ffc,
        0x0000_fffc_8004,
        0x0000_0001_0000,
        0x0000_4000_8000,
    ];
    let accumulated_broadcast = [
        0x0000_4000_8000,
        0xffff_4001_8000,
        0x0000_0001_8000,
        0x0000_0000_8000,
        0x0000_0000_7ffe,
        0x0000_bffe_0002,
        0xffff_f000_c000,
        0x0000_4000_8000,
    ];
    for (function, element, destination, result, accumulator) in [
        (
            0,
            0,
            1,
            [0x7fff, 0x8001, 1, 0, 0xffff, 0x7ffe, 0, 0x2000],
            straight,
        ),
        (1, 0, 2, [0xffff, 0, 1, 0, 0, 0x7ffe, 0, 0x2000], straight),
        (1, 10, 2, [0, 0, 1, 1, 1, 0x4000, 0, 0x2000], broadcast),
        (
            4,
            0,
            1,
            [0x4000, 0x3fff, 0, 0, 0, 0x3fff, 0xdfff, 0x1000],
            [0x4000, 0x3fff, 0, 0, 0, 0x3fff, 0xdfff, 0x1000],
        ),
        (
            5,
            0,
            2,
            [0xc000, 0xc000, 0, 0, 0, 0x3fff, 0xe000, 0x1000],
            [
                0xffff_c000_0000,
                0xffff_c000_8000,
                0x4000,
                0xc000,
                0xbfff,
                0x0000_3fff_0001,
                0xffff_e000_2000,
                0x0000_1000_0000,
            ],
        ),
        (
            6,
            8,
            2,
            [0, 0, 0x8000, 0x8000, 0x8000, 0x8000, 0, 0],
            [
                0xffff_c000_0000,
                0xffff_c000_0000,
                0xffff_ffff_8000,
                0xffff_ffff_8000,
                0xffff_ffff_8000,
                0xffff_c000_8000,
                0xffff_9000_0000,
                0xffff_e000_0000,
            ],
        ),
        (
            7,
            0,
            1,
            [
                0x7fff, 0x8000, 0x4000, 0xc000, 0xbfff, 0x7fff, 0x2000, 0x7fff,
            ],
            [
                0x4000_0000_0000,
                0xc000_8000_0000,
                0x0000_4000_0000,
                0xffff_c000_0000,
                0xffff_bfff_0000,
                0x3fff_0001_0000,
                0x0000_2000_0000,
                0x1000_0000_0000,
            ],
        ),
        (
            8,
            0,
            1,
            [0x7fff, 0x8000, 1, 0xffff, 0xffff, 0x7fff, 1, 0x4000],
            accumulated,
        ),
        (
            9,
            10,
            2,
            [0x4000, 0, 1, 0, 0, 0xffff, 0, 0x4000],
            accumulated_broadcast,
        ),
        (
            12,
            0,
            1,
            [0xffff, 0, 0, 0, 0, 0xffff, 0xdfff, 0xffff],
            [
                0x4000_0000_4000,
                0xc000_8000_3fff,
                0x0000_4000_0000,
                0xffff_c000_0000,
                0xffff_bfff_0000,
                0x3fff_0001_3fff,
                0x0000_2000_dfff,
                0x1000_0000_1000,
            ],
        ),
        (
            13,
            0,
            2,
            [0x7fff, 0x8000, 0x4000, 0xc000, 0xbfff, 0x7fff, 0, 0x7fff],
            [
                0x3fff_c000_0000,
                0xc000_4000_8000,
                0x0000_4000_4000,
                0xffff_c000_c000,
                0xffff_bfff_bfff,
                0x3fff_4000_0001,
                0x0000_0000_2000,
                0x1000_1000_0000,
            ],
        ),
        (
            14,
            8,
            2,
            [0xffff, 0, 0x8000, 0x8000, 0x8000, 0xffff, 0, 0xffff],
            [
                0x3fff_c000_0000,
                0xc000_4000_0000,
                0x0000_3fff_8000,
                0xffff_bfff_8000,
                0xffff_bffe_8000,
                0x3ffe_c001_8000,
                0xffff_b000_0000,
                0x0fff_e000_0000,
            ],
        ),
        (
            15,
            0,
            1,
            [
                0x8000, 0x8000, 0x7fff, 0x8000, 0x8000, 0x7fff, 0x4000, 0x7fff,
            ],
            [
                0x8000_0000_0000,
                0x8001_0000_0000,
                0x0000_8000_0000,
                0xffff_8000_0000,
                0xffff_7ffe_0000,
                0x7ffe_0002_0000,
                0x0000_4000_0000,
                0x2000_0000_0000,
            ],
        ),
    ] {
        let mut words = Vec::new();
        for (register, values) in [(1, left), (2, right)] {
            for (lane, value) in values.into_iter().enumerate() {
                words.extend([0x3401_0000 | value, mtc2(1, register, 2 * lane as u32)]);
            }
        }
        words.extend([
            0x3401_81a5,
            0x48c1_0000, // ctc2 r1, VCO
        ]);
        let accumulate = matches!(function, 8 | 9 | 12..=15);
        match function {
            // VMUD overwrites this prior accumulator, whereas VMAC adds to it.
            4..=9 => words.push(vector_op(0, 0, 7, 1, 2)),
            // VMUDH seeds the high product. The VMADH case wraps lane 0 at bit 47.
            12..=15 => words.push(vector_op(7, 0, 7, 1, 2)),
            _ => {}
        }
        words.push(vector_op(function, element, destination, 1, 2));
        // Resume MAC with a nonzero accumulator in the snapshot.
        let checkpoint = words.len() as u64 - u64::from(accumulate);
        words.extend([
            vector_op(0x1d, 8, 3, 0, 0),
            vector_op(0x1d, 9, 4, 0, 0),
            vector_op(0x1d, 10, 5, 0, 0),
            0xe804_2002,                       // sqv v4, $20(zero)
            0xe805_2003,                       // sqv v5, $30(zero)
            0xe803_2001,                       // sqv v3, $10(zero)
            0xe800_2000 | (destination << 16), // sqv vd, 0(zero)
            0x4846_0000,                       // cfc2 r6, VCO
            0xac06_0040,                       // sw r6, $40(zero)
            0x0000_000d,                       // break
        ]);
        // Keep r15 intact as the register holding the DMEM base.
        let readback_registers: [u8; 17] =
            std::array::from_fn(|index| 4 + index as u8 + u8::from(index >= 11));
        let readback: [u32; 17] = std::array::from_fn(|index| {
            0x8de0_0000 | (u32::from(readback_registers[index]) << 16) | (index as u32 * 4)
        });
        let mut machine = load_with_readback(&words, &readback);
        run_upload(&mut machine, words.len());
        assert_eq!(
            machine.run_rsp(checkpoint),
            Some(RspRunReport {
                exit: RspExit::BudgetExhausted,
                retired: checkpoint
            }),
            "function {function}, element {element}"
        );
        let remaining = words.len() as u64 - checkpoint;
        let snapshot = machine.snapshot();
        let digest = machine.state_digest();
        for _ in 0..2 {
            assert_eq!(
                machine.run_rsp(remaining),
                Some(RspRunReport {
                    exit: RspExit::Break,
                    retired: remaining
                })
            );
            run_cpu(&mut machine, ENTRY + 0x50 + 4 * readback.len() as u64);
            let cpu = machine.observe_cpu();
            let expected_vectors = [
                result,
                accumulator.map(|lane| (lane >> 32) as u16),
                accumulator.map(|lane| (lane >> 16) as u16),
                accumulator.map(|lane| lane as u16),
            ];
            for (vector, lanes) in expected_vectors.into_iter().enumerate() {
                for (pair, lanes) in lanes.as_chunks::<2>().0.iter().enumerate() {
                    let word = (u32::from(lanes[0]) << 16) | u32::from(lanes[1]);
                    assert_eq!(
                        cpu.register(readback_registers[4 * vector + pair]),
                        Some(word as i32 as i64 as u64),
                        "function {function}, element {element}, vector {vector}, pair {pair}"
                    );
                }
            }
            assert_eq!(
                cpu.register(readback_registers[16]),
                Some(0xffff_ffff_ffff_81a5)
            );
            machine = Machine::new(VirtualAddress(0));
            machine.restore(&snapshot);
            assert_eq!(machine.state_digest(), digest);
        }
    }
}

#[test]
fn vector_quantization_rounds_and_preserves_live_accumulator_bits() {
    // SGI RSP Programmer's Guide p. 62 and nemu64-test VMULQ/VMACQ
    // give the quantized destination and the distinct accumulator effects.
    for (function, element, destination, left, right, selected, accumulator) in [
        (
            0x03,
            2,
            2,
            [64, 0xffc0, 0xffff, 2, 0xfffe, 0, 0x8000, 0x7fff],
            [1, 1, 3, 31, 31, 123, 0x8000, 0x7fff],
            [0x20u16, 0xffe0, 0, 0, 0xfff0, 0, 0x7ff0, 0x8000],
            [
                0x0000_0040_0000u64,
                0xffff_ffdf_0000,
                0x0000_001c_0000,
                0x0000_0006_0000,
                0xffff_ffe1_0000,
                0,
                0x4000_0000_0000,
                0xc000_801f_0000,
            ],
        ),
        (
            0x0b,
            13,
            2,
            [0x8000; 8],
            [64, 33, 32, 1, 0, 0xffe1, 0xffe0, 0xffc0],
            [0xfff0, 0xfff0, 0xfff0, 0xfff0, 0, 0, 0x10, 0x10],
            [
                0xffff_ffe0_8000,
                0xffff_ffff_8000,
                0xffff_ffe0_8000,
                0xffff_ffff_8000,
                0x0000_0000_8000,
                0x0000_001f_8000,
                0x0000_0020_8000,
                0x0000_0020_8000,
            ],
        ),
    ] {
        let mut words = Vec::new();
        for (register, values) in [(1, left), (2, right)] {
            for (lane, value) in values.into_iter().enumerate() {
                words.extend([0x3401_0000 | value, mtc2(1, register, 2 * lane as u32)]);
            }
        }
        words.extend([
            0x3401_81a5,
            0x48c1_0000,
            0x3401_8103,
            0x48c1_0800,
            0x3401_00fe,
            0x48c1_1000,
        ]);
        words.push(vector_op(0, 0, 7, 1, 2)); // seed nonzero low bits before quantizing
        let checkpoint = words.len() as u64;
        words.push(vector_op(function, element, destination, 1, 2));
        words.extend([
            vector_op(0x1d, 8, 3, 0, 0),
            vector_op(0x1d, 9, 4, 0, 0),
            vector_op(0x1d, 10, 5, 0, 0),
            0xe800_2000 | (destination << 16),
            0xe803_2001,
            0xe804_2002,
            0xe805_2003,
            0x4844_0000,
            0x4845_0800,
            0x4846_1000,
            0xac04_0040,
            0xac05_0044,
            0xac06_0048,
            0x0000_000d,
        ]);
        assert_vector_accumulator_result(&words, checkpoint, selected, accumulator);
    }
}

#[test]
fn conditional_rounding_uses_accumulator_sign_and_encoded_vs_parity() {
    // SGI guide p. 62 and the pinned nemu64-test VRNDP/VRNDN cases
    // establish the sign gate, encoded shift and wrap before saturation.
    let cases = [
        (
            0x02,
            0,
            30,
            [
                0x0000, 0xffff, 0xffff, 0x0001, 0xffff, 0x0000, 0x7fff, 0x8000,
            ],
            [
                0x0000_0000_ffffu64,
                0xffff_ffff_0000,
                0xffff_ffff_8000,
                0x0000_0001_7fff,
                0xffff_ffff_0000,
                0x0000_0000_0001,
                0x7fff_ffff_0001,
                0x8000_0000_0000,
            ],
        ),
        (
            0x0a,
            2,
            30,
            [
                0x0001, 0xfffe, 0x0000, 0x0001, 0xfffe, 0x0000, 0x7fff, 0x8000,
            ],
            [
                0x0000_0001_0000,
                0xffff_fffe_ffff,
                0x0000_0000_0000,
                0x0000_0001_0000,
                0xffff_fffe_ffff,
                0x0000_0000_0000,
                0x7fff_ffff_0000,
                0x8000_0000_0001,
            ],
        ),
        (
            0x02,
            0,
            31,
            [
                0x0000, 0xffff, 0x8000, 0x7fff, 0xffff, 0x0001, 0x8000, 0x8000,
            ],
            [
                0x0000_0000_0000,
                0xffff_ffff_0000,
                0xffff_8000_0000,
                0x0000_8000_0000,
                0xffff_ffff_0000,
                0x0000_0001_0000,
                0x8000_0000_0000,
                0x8000_0000_0000,
            ],
        ),
        (
            0x0a,
            15,
            31,
            [
                0x0001, 0xfffe, 0x0000, 0x0001, 0xfffe, 0x0000, 0x7fff, 0x7fff,
            ],
            [
                0x0000_0001_0000,
                0xffff_fffe_0000,
                0x0000_0000_0000,
                0x0000_0001_0000,
                0xffff_fffe_0000,
                0x0000_0000_0000,
                0x7fff_ffff_0000,
                0x7fff_ffff_0000,
            ],
        ),
    ];
    for (function, element, vs, destination, accumulator) in cases {
        let mut words = Vec::new();
        for (register, values) in [
            (1, [1, 0xffff, 0, 1, 0xffff, 0, 0x8000, 0x8000]),
            (2, [1, 1, 1, 1, 1, 1, 0x8000, 0x8000]),
            (3, [0xffff, 1, 0x8000, 0x7fff, 0xffff, 1, 1, 0xffff]),
        ] {
            for (lane, value) in values.into_iter().enumerate() {
                words.extend([0x3401_0000 | value, mtc2(1, register, 2 * lane as u32)]);
            }
        }
        words.extend([
            0x3401_8000,
            mtc2(1, 4, 12),
            mtc2(1, 4, 14),
            0x3401_0001,
            mtc2(1, 5, 12),
            0x3401_ffff,
            mtc2(1, 6, 12),
            vector_op(0x07, 0, 7, 1, 2),
            vector_op(0x0f, 0, 7, 4, 4), // Both last lanes are now the signed 48-bit minimum.
            vector_op(0x0f, 0, 7, 5, 6), // Lane 6 wraps to +2^47 minus 2^16.
            0x3401_81a5,
            0x48c1_0000,
            0x3401_8103,
            0x48c1_0800,
            0x3401_00fe,
            0x48c1_1000,
        ]);
        let checkpoint = words.len() as u64;
        words.extend([
            vector_op(function, element, 3, vs, 3),
            vector_op(0x1d, 8, 4, 0, 0),
            vector_op(0x1d, 9, 5, 0, 0),
            vector_op(0x1d, 10, 6, 0, 0),
            0xe803_2000,
            0xe804_2001,
            0xe805_2002,
            0xe806_2003,
            0x4844_0000,
            0x4845_0800,
            0x4846_1000,
            0xac04_0040,
            0xac05_0044,
            0xac06_0048,
            0x0000_000d,
        ]);
        assert_vector_accumulator_result(&words, checkpoint, destination, accumulator);
    }
}

fn assert_vector_accumulator_result(
    words: &[u32],
    checkpoint: u64,
    selected: [u16; 8],
    accumulator: [u64; 8],
) {
    let operation = words[checkpoint as usize];
    let registers: [u8; 19] = std::array::from_fn(|i| 4 + i as u8 + u8::from(i >= 11));
    let readback: [u32; 19] =
        std::array::from_fn(|i| 0x8de0_0000 | (u32::from(registers[i]) << 16) | (i as u32 * 4));
    let mut machine = load_with_readback(words, &readback);
    run_upload(&mut machine, words.len());
    assert_eq!(
        machine.run_rsp(checkpoint),
        Some(RspRunReport {
            exit: RspExit::BudgetExhausted,
            retired: checkpoint
        }),
        "operation {operation:#010x}"
    );
    let snapshot = machine.snapshot();
    let remaining = words.len() as u64 - checkpoint;
    for attempt in 0..2 {
        if attempt == 1 {
            machine = Machine::new(VirtualAddress(0));
            machine.restore(&snapshot);
        }
        assert_eq!(
            machine.run_rsp(remaining),
            Some(RspRunReport {
                exit: RspExit::Break,
                retired: remaining
            })
        );
        run_cpu(&mut machine, ENTRY + 0x50 + 4 * readback.len() as u64);
        let cpu = machine.observe_cpu();
        let expected = [
            selected,
            accumulator.map(|lane| (lane >> 32) as u16),
            accumulator.map(|lane| (lane >> 16) as u16),
            accumulator.map(|lane| lane as u16),
        ];
        for (group, lanes) in expected.into_iter().enumerate() {
            for (pair, [hi, lo]) in lanes.as_chunks::<2>().0.iter().enumerate() {
                let word = (u32::from(*hi) << 16) | u32::from(*lo);
                assert_eq!(
                    cpu.register(registers[4 * group + pair]),
                    Some(word as i32 as i64 as u64),
                    "operation {operation:#010x}, group {group}, pair {pair}"
                );
            }
        }
        assert_eq!(cpu.register(registers[16]), Some(0xffff_ffff_ffff_81a5));
        assert_eq!(cpu.register(registers[17]), Some(0xffff_ffff_ffff_8103));
        assert_eq!(cpu.register(registers[18]), Some(0xfe));
    }
}

#[test]
fn reciprocal_instructions_share_latches_and_restore_through_both_halves() {
    // The pinned nemu64-test reciprocal fixtures establish the lane rules,
    // bit-exact results and cross-use of the same hidden input and output.
    let mut words = Vec::new();
    for (lane, value) in [0, 1, 2, 0x8000, 0x1234, 0xffff, 0xc000, 0x0020]
        .into_iter()
        .enumerate()
    {
        words.extend([0x3401_0000 | value, mtc2(1, 1, 2 * lane as u32)]);
    }
    words.extend([
        0x3401_0101,
        mtc2(1, 7, 0),
        vector_op(0x07, 0, 7, 7, 7), // Seed both upper slices from $0101 squared.
        0x3401_81a5,
        0x48c1_0000,
        0x3401_8103,
        0x48c1_0800,
        0x3401_00fe,
        0x48c1_1000,
        vector_op(0x30, 4, 2, 0, 1), // VRCP takes raw VT[4], independent of VD lane.
    ]);
    let before_high = words.len() as u64;
    words.push(vector_op(0x36, 1, 2, 1, 1)); // VRSQH returns high VRCP result, latches 1.
    let before_low = words.len() as u64;
    words.extend([
        vector_op(0x31, 2, 2, 2, 1),  // VRCPL uses the high input from VRSQH.
        vector_op(0x31, 2, 2, 3, 1),  // VRCPL consumes the high input once.
        vector_op(0x32, 5, 2, 4, 1),  // VRCPH queues 0xffff for VRSQL.
        vector_op(0x35, 3, 2, 5, 1),  // VRSQL special case for signed -32768.
        vector_op(0x36, 6, 2, 7, 1),  // VRSQH reads that high output, queues 0xc000.
        vector_op(0x34, 6, 2, 6, 1),  // VRSQ ignores and clears the pending high input.
        vector_op(0x35, 7, 1, 31, 1), // VRSQL falls back to 16 bits and aliases VT.
        vector_op(0x1d, 8, 4, 0, 0),
        vector_op(0x1d, 9, 5, 0, 0),
        vector_op(0x1d, 10, 6, 0, 0),
        0xe802_2000,
        0xe801_2001,
        0xe804_2002,
        0xe805_2003,
        0xe806_2004,
        0x4844_0000,
        0x4845_0800,
        0x4846_1000,
        0xac04_0050,
        0xac05_0054,
        0xac06_0058,
        0x0000_000d,
    ]);
    let expected = [
        0x09ac_0007u32,
        0x7fff_e000,
        0x3fff_0000,
        0x007f_ffff,
        0x0000_0001,
        0x0002_8000,
        0x1234_ffff,
        0xc000_9000,
        0x0001_0000,
        0,
        0,
        0,
        0x0201_0000,
        0,
        0,
        0,
        0x8000_8000,
        0x8000_8000,
        0x0020_0020,
        0x0020_0020,
        0xffff_81a5,
        0xffff_8103,
        0x0000_00fe,
    ];
    let registers: [u8; 23] = std::array::from_fn(|i| 4 + i as u8 + u8::from(i >= 11));
    let readback: [u32; 23] =
        std::array::from_fn(|i| 0x8de0_0000 | (u32::from(registers[i]) << 16) | (i as u32 * 4));
    for checkpoint in [before_high, before_low] {
        let mut machine = load_with_readback(&words, &readback);
        run_upload(&mut machine, words.len());
        assert_eq!(
            machine.run_rsp(checkpoint),
            Some(RspRunReport {
                exit: RspExit::BudgetExhausted,
                retired: checkpoint
            })
        );
        let snapshot = machine.snapshot();
        let remaining = words.len() as u64 - checkpoint;
        for restored in [false, true] {
            if restored {
                machine = Machine::new(VirtualAddress(0));
                machine.restore(&snapshot);
            }
            assert_eq!(
                machine.run_rsp(remaining),
                Some(RspRunReport {
                    exit: RspExit::Break,
                    retired: remaining
                })
            );
            run_cpu(&mut machine, ENTRY + 0x50 + 4 * readback.len() as u64);
            let cpu = machine.observe_cpu();
            for (index, (word, register)) in expected.into_iter().zip(registers).enumerate() {
                assert_eq!(
                    cpu.register(register),
                    Some(word as i32 as i64 as u64),
                    "checkpoint {checkpoint}, DMEM word {index}"
                );
            }
        }
    }
}

#[test]
fn qualified_reserved_vector_functions_wrap_low_sum_or_preserve_state() {
    // The pinned nemu64-test probes and PureMetal hardware checksums
    // distinguish VNULL from the zeroing encodings. The latter include a
    // variant that issues the tested instruction just after VMADN.
    for function in [
        0x12, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x1b, 0x1c, 0x1e, 0x1f, 0x2e, 0x2f, 0x38, 0x39, 0x3a,
        0x3b, 0x3c, 0x3d, 0x3e, 0x3f,
    ] {
        let source = [0xffff, 0x7fff, 0x8000, 1, 0x8000, 0, 0x1234, 0xff00];
        let mut words = Vec::new();
        for (register, lanes) in [
            (1, source),
            (
                2,
                [2, 0x2345, 0x8000, 0x3456, 0x8000, 0x4567, 0xffff, 0x5678],
            ),
        ] {
            for (lane, value) in lanes.into_iter().enumerate() {
                words.extend([
                    0x3401_0000 | u32::from(value),
                    mtc2(1, register, 2 * lane as u32),
                ]);
            }
        }
        words.extend([
            0x3401_0101,
            mtc2(1, 7, 0),
            0x3401_0003,
            mtc2(1, 8, 0),
            0x3401_81a5,
            0x48c1_0000,
            0x3401_8103,
            0x48c1_0800,
            0x3401_00fe,
            0x48c1_1000,
            vector_op(0x07, 0, 7, 7, 7), // Seed the upper slices in lane 0.
            vector_op(0x0e, 0, 7, 8, 8), // VMADN adds 9 to the low slice.
        ]);
        let checkpoint = words.len() as u64;
        words.extend([
            vector_op(function, 2, 1, 1, 2),
            vector_op(0x1d, 8, 3, 0, 0),
            vector_op(0x1d, 9, 4, 0, 0),
            vector_op(0x1d, 10, 5, 0, 0),
            0xe801_2000,
            0xe803_2001,
            0xe804_2002,
            0xe805_2003,
            0x4844_0000,
            0x4845_0800,
            0x4846_1000,
            0xac04_0040,
            0xac05_0044,
            0xac06_0048,
            0x0000_000d,
        ]);
        let (selected, accumulator) = if function == 0x3f {
            (source, [0x0001_0201_0009, 0, 0, 0, 0, 0, 0, 0])
        } else {
            (
                [0; 8],
                [
                    0x0001_0201_0001,
                    0x8001,
                    0,
                    0x8001,
                    0,
                    0x8000,
                    0x1233,
                    0xfeff,
                ],
            )
        };
        assert_vector_accumulator_result(&words, checkpoint, selected, accumulator);
    }
}

#[test]
fn fractional_accumulate_wraps_at_48_bits_before_saturating() {
    for (function, saturated) in [(8, 0xffff_ffff_ffff_8000), (9, 0)] {
        let words = [
            0x3401_8000, // ori r1, zero, $8000
            mtc2(1, 1, 0),
            vector_op(0, 0, 2, 1, 1),        // acc starts at 2^31 + $8000
            0x3403_ffff,                     // ori r3, zero, 65535
            vector_op(function, 0, 2, 1, 1), // loop: add 2^31
            0x2463_ffff,                     // addiu r3, r3, -1
            0x1460_fffd,                     // bne r3, zero, loop
            0,
            vector_op(0x1d, 8, 3, 0, 0),
            mfc2(4, 2, 0),
            mfc2(5, 3, 0),
            0xac04_0000,
            0xac05_0004,
            0x0000_000d,
        ];
        let mut machine = load(&words);
        run_upload(&mut machine, words.len());
        let retired = 4 + 4 * 65_535 + 6;
        assert_eq!(
            machine.run_rsp(retired),
            Some(RspRunReport {
                exit: RspExit::Break,
                retired
            })
        );
        run_cpu(&mut machine, DONE);
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(4), Some(saturated));
        assert_eq!(cpu.register(5), Some(0xffff_ffff_ffff_8000));
    }
}
