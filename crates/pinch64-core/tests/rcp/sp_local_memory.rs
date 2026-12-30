// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    Access, CartridgeImage, ExecutionExit, Machine, RunReport, RunRequest, VirtualAddress,
};

const ENTRY: u64 = 0xffff_ffff_b000_1000;

fn load(words: &[u32]) -> Machine {
    let mut image = vec![0; 0x1000 + 4 * words.len()];
    image[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    for (dst, word) in image[0x1000..].as_chunks_mut::<4>().0.iter_mut().zip(words) {
        *dst = word.to_be_bytes();
    }
    Machine::load_cartridge_test_program(
        CartridgeImage::from_bytes(image).unwrap(),
        VirtualAddress(ENTRY),
    )
    .unwrap()
}

fn run(machine: &mut Machine, stop: Option<u64>, budget: u64) -> RunReport {
    machine.run(RunRequest {
        stop_at: stop.map(VirtualAddress),
        instruction_budget: budget,
        event_at: None,
    })
}

#[test]
fn cpu_installs_and_fetches_dmem_code_without_aliasing_imem() {
    // N64brew RSP Interface rev. 5376 and Memory Map rev. 5763.
    // The last 8 KiB mirror selects the same two separate banks.
    let program = [
        0x3c08_a400, // lui t0, $a400, DMEM base
        0x3c09_a403, // lui t1, $a403
        0x3529_e000, // ori t1, t1, $e000, last DMEM mirror
        0x3c0a_2402, // lui t2, $2402
        0x354a_002a, // ori t2, t2, $002a (addiu v0, zero, 42)
        0xad2a_0040, // sw t2, $40(t1), install via mirror
        0x3c0a_03e0, // lui t2, $03e0
        0x354a_0008, // ori t2, t2, $0008 (jr ra)
        0xad0a_0044, // sw t2, $44(t0)
        0xad00_0048, // sw zero, $48(t0) (nop)
        0x240b_00aa, // addiu t3, zero, $aa
        0xad0b_1040, // sw t3, $1040(t0), IMEM at corresponding offset
        0x8d0c_0040, // lw t4, $40(t0), observe DMEM change
        0x8d2d_1040, // lw t5, $1040(t1), observe IMEM through mirror
        0x350e_0040, // ori t6, t0, $40, DMEM entry
        0x01c0_f809, // jalr ra, t6
        0,           // nop (live JALR slot at snapshot)
        0x2403_0055, // addiu v1, zero, $55 (return)
        0,
    ];
    let mut machine = load(&program);
    assert_eq!(
        run(&mut machine, Some(ENTRY + 0x40), 16),
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: 16
        }
    );
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(12), Some(0x2402_002a));
    assert_eq!(cpu.register(13), Some(0xaa));
    assert_eq!(
        cpu.delay_slot.unwrap().resume_pc,
        VirtualAddress(0xffff_ffff_a400_0040)
    );
    let snapshot = machine.snapshot();
    let digest = machine.state_digest();

    for _ in 0..2 {
        assert_eq!(
            run(&mut machine, Some(ENTRY + 0x48), 5),
            RunReport {
                exit: ExecutionExit::ReachedPc,
                retired: 5
            }
        );
        assert_eq!(machine.observe_cpu().register(2), Some(42));
        assert_eq!(machine.observe_cpu().register(3), Some(0x55));
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&snapshot);
        assert_eq!(machine.state_digest(), digest);
    }
}

#[test]
fn halted_sp_banks_share_cpu_word_lanes_and_store_only_the_high_doubleword() {
    // Pinned Nemu SP memory probes use these four SB lanes, both SH lanes
    // and a full 64-bit store while the two 32-bit words are observable.
    let program = [
        0x3c08_a400, // t0 = both local banks
        0x3c09_a403,
        0x3529_e000, // t1 = final mirror of both banks
        0x3c0a_1234,
        0x354a_5678, // t2 = full source word, not pre-masked to access width
        0x3c0b_7123,
        0x356b_beef, // t3 = memory sentinel
        0xad0b_0000,
        0xad0b_0004,
        0xad0b_0008,
        0xad0b_000c,
        0xad0b_1010,
        0xad0b_1014,
        0xad0b_1018,
        0xad0b_101c,
        0xa12a_0000, // sb source through mirror into DMEM lanes 0–3
        0xa12a_0005,
        0xa12a_000a,
        0xa12a_000f,
        0xa52a_1010, // sh source through mirror into IMEM lanes 0 and 2
        0xa52a_1016,
        0x3c0c_89ab,
        0x358c_cdef,
        0x000c_603c, // dsll32 t4, t4, 0
        0x3c0d_7654,
        0x35ad_3210,
        0x018d_6025, // merge the 64-bit source 0x89abcdef76543210
        0xfd2c_1018, // sd into IMEM, only the high word changes
        0x8d0e_0000,
        0x8d0f_0004,
        0x8d10_0008,
        0x8d11_000c,
        0x8d12_1010,
        0x8d13_1014,
        0x8d14_1018,
        0x8d15_101c,
        0x8136_101b, // lb from IMEM mirror
        0x9137_101b, // lbu from same byte
        0x8538_1018, // lh from high halfword
        0x9539_1018, // lhu from same halfword
    ];
    let mut machine = load(&program);
    const MIDPOINT: u64 = 17;
    assert_eq!(
        run(&mut machine, None, MIDPOINT),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: MIDPOINT
        }
    );
    let snapshot = machine.snapshot();
    let mut terminal = None;
    for _ in 0..2 {
        let budget = program.len() as u64 - MIDPOINT;
        assert_eq!(
            run(&mut machine, None, budget),
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: budget
            }
        );
        let cpu = machine.observe_cpu();
        for (reg, word) in [
            (14, 0x7800_0000),
            (15, 0x5678_0000),
            (16, 0x3456_7800),
            (17, 0x1234_5678),
            (18, 0x5678_0000),
            (19, 0x1234_5678),
            (20, 0xffff_ffff_89ab_cdef),
            (21, 0x7123_beef),
            (22, 0xffff_ffff_ffff_ffef),
            (23, 0xef),
            (24, 0xffff_ffff_ffff_89ab),
            (25, 0x89ab),
        ] {
            assert_eq!(cpu.register(reg), Some(word), "r{reg}");
        }
        let end = machine.state_digest();
        assert_eq!(*terminal.get_or_insert(end), end);
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&snapshot);
    }
}

#[test]
fn word_merges_use_the_word_lanes_of_sp_memory_and_registers() {
    let program = [
        0x3c08_a400, // t0 = DMEM
        0x3c09_a460, // t1 = PI registers
        0x3c0a_1234,
        0x354a_5678,
        0x000a_5438, // dsll t2, t2, 16
        0x354a_9abc, // t2 = 0x123456789abc
        0x3c0b_7abb,
        0x356b_ccdd, // t3 = prior register contents
        0x3c0c_7abb,
        0x358c_ccdd, // t4 = the same
        0xad0b_0008,
        0xad0b_000c,
        0xa90a_0000, // swl t2, 0(t0), a complete word
        0xb90a_0007, // swr t2, 7(t0), a complete word
        0xa90a_0009, // swl t2, 9(t0) stores its whole SysAD word
        0xb90a_000d, // swr t2, 13(t0) likewise
        0xa92a_0000, // swl t2, PI_DRAM_ADDR(t1)
        0x8d0e_0000,
        0x8d0f_0004,
        0x8d10_0008,
        0x8d11_000c,
        0x8d32_0000,
        0x890b_0001, // lwl t3, 1(t0)
        0x990c_0006, // lwr t4, 6(t0)
        0x8913_0000, // lwl s3, 0(t0)
        0x9914_0007, // lwr s4, 7(t0)
    ];
    let mut machine = load(&program);
    let report = run(&mut machine, None, program.len() as u64);
    assert_eq!(report.exit, ExecutionExit::BudgetExhausted);
    let cpu = machine.observe_cpu();
    for (register, expected) in [
        (14, 0x5678_9abc),
        (15, 0x5678_9abc),
        (16, 0x3456_789a),
        (17, 0xffff_ffff_9abc_0000),
        (18, 0x0078_9abc),
        (11, 0x789a_bcdd),
        (12, 0x7a56_789a),
        (19, 0x5678_9abc),
        (20, 0x5678_9abc),
    ] {
        assert_eq!(cpu.register(register), Some(expected), "r{register}");
    }
}

#[test]
fn cpu_sp_accesses_complete_while_the_rsp_runs() {
    // The X105 IPL3 keeps its stack at the top of IMEM and stores to it
    // while its RSP stage runs. CPU word accesses and their narrow lanes
    // do not wait for HALT. This test driver clocks the RSP manually, so
    // it stays released without issuing; tick ordering is covered by the
    // CPU-clocked probe in boot.rs.
    let program = [
        0x3c08_a400, // lui t0, $a400
        0x3c09_1122, // lui t1, $1122
        0x3529_3344, // ori t1, t1, $3344
        0xad09_0ff0, // sw t1, $ff0(t0), DMEM while halted
        0x3c0a_a404, // lui t2, $a404
        0x240b_0001, // addiu t3, zero, 1
        0xad4b_0010, // sw t3, SP_STATUS(t2), clear HALT
        0x9102_0ff1, // lbu v0, $ff1(t0)
        0xad09_1fec, // sw t1, $1fec(t0), IMEM stack word
        0x8d03_1fec, // lw v1, $1fec(t0)
        0x8d44_0010, // lw a0, SP_STATUS(t2)
    ];
    let mut machine = load(&program);
    assert_eq!(
        run(&mut machine, None, program.len() as u64),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: program.len() as u64,
        }
    );
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(2), Some(0x22));
    assert_eq!(cpu.register(3), Some(0x1122_3344));
    assert_eq!(cpu.register(4), Some(0), "HALT stays clear");
}

#[test]
fn cpu_sp_lanes_reuse_original_address_checks() {
    let mut machine = load(&[0x3c08_a400, 0x9502_0001]); // unaligned LHU
    assert_eq!(run(&mut machine, None, 1).retired, 1);
    assert_eq!(
        run(&mut machine, None, 1),
        RunReport {
            exit: ExecutionExit::AddressErrorDelivered {
                address: VirtualAddress(0xffff_ffff_a400_0001),
                access: Access::Load
            },
            retired: 0
        }
    );
}

#[test]
fn unsupported_sp_local_accesses_stop_before_effects() {
    for (setup, word, address) in [
        (0x3c08_a400, 0xdd02_0000, 0xffff_ffff_a400_0000), // ld v0, 0(t0)
        (0x3c08_a400, 0x6902_0000, 0xffff_ffff_a400_0000), // ldl v0, 0(t0)
        (0x3c08_a40c, 0x8d02_0000, 0xffff_ffff_a40c_0000), // lw beyond SP registers
    ] {
        let mut machine = load(&[setup, word]);
        assert_eq!(run(&mut machine, None, 1).retired, 1);
        let before = machine.state_digest();
        assert_eq!(
            run(&mut machine, None, 1),
            RunReport {
                exit: ExecutionExit::UnsupportedAddress {
                    access: Access::Load,
                    address: VirtualAddress(address),
                },
                retired: 0,
            }
        );
        assert_eq!(machine.state_digest(), before);
    }
}
