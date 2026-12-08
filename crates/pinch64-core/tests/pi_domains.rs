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

fn run(machine: &mut Machine, stop_offset: Option<u64>, budget: u64) -> RunReport {
    machine.run(RunRequest {
        stop_at: stop_offset.map(|offset| VirtualAddress(ENTRY + offset)),
        instruction_budget: budget,
        event_at: None,
    })
}

#[test]
fn programs_both_pi_domains_and_restores_mirrored_registers() {
    // N64brew Parallel Interface rev. 5761 and Memory Map rev. 5763.
    // The standard header supplies Domain 1 LAT=40h, PWD=12h, PGS=7, RLS=3.
    let mut machine = load(&[
        0x3c08_b000, // lui t0, $b000
        0x8d09_0000, // lw t1, 0(t0), the canonical PI header word
        0x3c0a_a460, // lui t2, $a460, PI register block
        0xad49_0014, // sw t1, $14(t2) (DOM1_LAT)
        0x0009_5a02, // srl t3, t1, 8
        0xad4b_0018, // sw t3, $18(t2) (DOM1_PWD)
        0x0009_5c02, // srl t3, t1, 16
        0xad4b_001c, // sw t3, $1c(t2) (DOM1_PGS)
        0x0009_5d02, // srl t3, t1, 20
        0xad4b_0020, // sw t3, $20(t2) (DOM1_RLS)
        0x240d_00a5, // addiu t5, zero, $a5
        0xad4d_0024, // sw t5, $24(t2) (DOM2_LAT)
        0x240d_015a, // addiu t5, zero, $15a
        0xad4d_0028, // sw t5, $28(t2) (DOM2_PWD)
        0xad4d_002c, // sw t5, $2c(t2) (DOM2_PGS)
        0xad4d_0030, // sw t5, $30(t2) (DOM2_RLS)
        0x3c0c_a46f, // lui t4, $a46f
        0x358c_ffc0, // ori t4, t4, $ffc0, final PI mirror
        0x8d82_0014, // lw v0, $14(t4)
        0x8d83_0018, // lw v1, $18(t4)
        0x8d84_001c, // lw a0, $1c(t4)
        0x8d85_0020, // lw a1, $20(t4)
        0x8d86_0024, // lw a2, $24(t4)
        0x8d87_0028, // lw a3, $28(t4)
        0x8d88_002c, // lw t0, $2c(t4)
        0x8d89_0030, // lw t1, $30(t4)
        0,
    ]);

    assert_eq!(
        run(&mut machine, Some(72), 18),
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: 18
        }
    );
    let digest = machine.state_digest();
    let snapshot = machine.snapshot();
    for _ in 0..2 {
        assert_eq!(
            run(&mut machine, Some(104), 8),
            RunReport {
                exit: ExecutionExit::ReachedPc,
                retired: 8
            }
        );
        let cpu = machine.observe_cpu();
        for (register, mask, expected) in [
            (2, 0xff, 0x40),
            (3, 0xff, 0x12),
            (4, 0xf, 7),
            (5, 3, 3),
            (6, 0xff, 0xa5),
            (7, 0xff, 0x5a),
            (8, 0xf, 0xa),
            (9, 3, 2),
        ] {
            assert_eq!(cpu.register(register).unwrap() & mask, expected);
        }
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&snapshot);
        assert_eq!(machine.state_digest(), digest);
    }
}

#[test]
fn narrow_rcp_register_access_uses_aligned_words_and_full_shifted_stores() {
    // N64brew Memory Map rev. 5763. RCP reads an aligned word and
    // accepts the entire shifted low GPR word when storing a narrow value.
    let program = [
        0x3c08_a460, // lui t0, $a460 (PI)
        0x3c09_1234, // lui t1, $1234
        0x3529_5678, // ori t1, t1, $5678
        0xa109_0003, // sb t1, 3(t0), PI_DRAM_ADDR receives $12345678
        0x8d04_0000, // lw a0, PI_DRAM_ADDR (24-bit/even field)
        0xa109_0001, // sb t1, 1(t0), PI_DRAM_ADDR receives $56780000
        0x9105_0001, // lbu a1, lane 1 of PI_DRAM_ADDR
        0xa509_0002, // sh t1, 2(t0), PI_DRAM_ADDR receives $12345678
        0x8506_0002, // lh a2, low halfword of PI_DRAM_ADDR
        0x3409_00e9, // ori t1, zero, $e9
        0xa109_0017, // sb t1, $17(t0), PI_BSD_DOM1_LAT
        0x8107_0017, // lb a3, latency as a signed byte
        0x9510_0016, // lhu s0, latency as an unsigned halfword
        0x3c0c_a430, // lui t4, $a430 (MI)
        0x9591_0004, // lhu s1, high halfword of MI_VERSION
        0x9192_0007, // lbu s2, low byte of MI_VERSION
        0x3409_0200, // ori t1, zero, $200 (set PI interrupt mask)
        0xa589_000e, // sh t1, low halfword of MI_INTR_MASK
        0x9193_000f, // lbu s3, MI_INTR_MASK low byte
        0x3c0c_a470, // lui t4, $a470 (RI)
        0x3409_00aa, // ori t1, zero, $aa
        0xa189_000f, // sb t1, RI_SELECT low byte
        0x8194_000f, // lb s4, RI_SELECT as a signed byte
        0x3c0c_a450, // lui t4, $a450 (AI)
        0x3409_0001, // ori t1, zero, 1
        0xa189_000b, // sb t1, AI_CONTROL low byte (enable)
        0x9195_000c, // lbu s5, AI_STATUS high byte
    ];
    let mut machine = load(&program);
    assert_eq!(
        run(
            &mut machine,
            Some(4 * program.len() as u64),
            program.len() as u64
        ),
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: program.len() as u64,
        }
    );
    let cpu = machine.observe_cpu();
    for (register, expected) in [
        (4, 0x345678),
        (5, 0x78),
        (6, 0x5678),
        (7, 0xffff_ffff_ffff_ffe9),
        (16, 0xe9),
        (17, 0x0202),
        (18, 0x02),
        (19, 0x10),
        (20, 0xffff_ffff_ffff_ffaa),
        (21, 0x03), // AI enable and fixed status bit 24
    ] {
        assert_eq!(cpu.register(register), Some(expected), "r{register}");
    }
}

#[test]
fn narrow_register_writes_start_and_acknowledge_guest_pi_and_si_dma() {
    let program = [
        0x3c08_a460, // lui t0, $a460 (PI)
        0x3409_0200, // ori t1, zero, $200
        0xad09_0000, // sw t1, PI_DRAM_ADDR
        0x3c09_1000, // lui t1, $1000
        0x3529_1000, // ori t1, t1, $1000, source is this program
        0xad09_0004, // sw t1, PI_CART_ADDR
        0x3409_0007, // ori t1, zero, 7
        0xa509_000e, // sh t1, PI_WR_LEN low halfword
        0x9102_0013, // poll: lbu v0, PI_STATUS low byte
        0x3049_0008, // andi t1, v0, 8
        0x1120_fffd, // beq t1, zero, poll
        0,
        0x3c0a_a430, // lui t2, $a430 (MI)
        0x9150_000b, // lbu s0, MI_INTR low byte
        0x3409_0002, // ori t1, zero, 2
        0xa109_0013, // sb t1, PI_STATUS low byte (acknowledge)
        0x9151_000b, // lbu s1, MI_INTR
        0x3c08_a480, // lui t0, $a480 (SI)
        0x3409_0300, // ori t1, zero, $300
        0xad09_0000, // sw t1, SI_DRAM_ADDR
        0x3c09_1fc0, // lui t1, $1fc0
        0x3529_07c0, // ori t1, t1, $07c0
        0xad09_0010, // sw t1, SI_PIF_ADDR_WR64B (raw zero frame)
        0x9112_001b, // lbu s2, SI_STATUS low byte while pending
        0x9513_001a, // lhu s3, SI_STATUS low halfword after completion
        0x9154_000b, // lbu s4, MI_INTR
        0xa500_001a, // sh zero, SI_STATUS low halfword (acknowledge)
        0x9155_000b, // lbu s5, MI_INTR
    ];
    let mut machine = load(&program);
    assert_eq!(
        run(&mut machine, Some(4 * program.len() as u64), 600).exit,
        ExecutionExit::ReachedPc
    );
    let cpu = machine.observe_cpu();
    for (register, expected) in [
        (2, 8),
        (16, 0x10),
        (17, 0),
        (18, 1),
        (19, 0x1000),
        (20, 2),
        (21, 0),
    ] {
        assert_eq!(cpu.register(register), Some(expected), "r{register}");
    }
}

#[test]
fn unsupported_pi_source_and_cpu_narrow_access_preserve_state() {
    for (word, offset, access) in [
        (0xad00_000c, 0x0c, Access::Store), // sw zero, PI_WR_LEN, no cartridge source programmed
        (0x9102_0037, 0x37, Access::Load),  // lbu v0, uncovered PI register lane
    ] {
        let mut machine = load(&[0x3c08_a460, word]);
        assert_eq!(run(&mut machine, None, 1).retired, 1);
        let before = machine.state_digest();
        assert_eq!(
            run(&mut machine, None, 1),
            RunReport {
                exit: ExecutionExit::UnsupportedAddress {
                    address: VirtualAddress(0xffff_ffff_a460_0000 + offset),
                    access,
                },
                retired: 0,
            }
        );
        assert_eq!(machine.state_digest(), before);
    }
}
