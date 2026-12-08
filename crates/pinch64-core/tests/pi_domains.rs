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
fn unsupported_pi_source_and_cpu_narrow_access_preserve_state() {
    for (word, offset, access) in [
        (0xad00_000c, 0x0c, Access::Store), // sw zero, PI_WR_LEN, no cartridge source programmed
        (0x9102_0014, 0x14, Access::Load),  // lbu v0, PI_BSD_DOM1_LAT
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
