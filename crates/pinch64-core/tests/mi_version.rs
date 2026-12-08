// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    Access, CartridgeImage, ExecutionExit, Machine, PhysicalAddress, RunReport, RunRequest,
    VirtualAddress,
};

const ROM_ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_b000_1000);
const MI_BASE: u64 = 0xffff_ffff_a430_0000;

fn load(words: &[u32]) -> Machine {
    let mut bytes = vec![0; 0x1000];
    bytes[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    for word in words {
        bytes.extend_from_slice(&word.to_be_bytes());
    }
    Machine::load_cartridge_test_program(CartridgeImage::from_bytes(bytes).unwrap(), ROM_ENTRY)
        .unwrap()
}

fn run(machine: &mut Machine, instruction_budget: u64) -> RunReport {
    machine.run(RunRequest {
        instruction_budget,
        stop_at: None,
        event_at: None,
    })
}

#[test]
fn reads_retail_mi_version_across_mirrors_and_restore() {
    // N64brew MIPS Interface rev. 5753 and Memory Map rev. 5763.
    let mut machine = load(&[
        0x3c08_a430, // lui t0, $a430
        0x8d02_0004, // lw v0, 4(t0)
        0x3c09_843f, // lui t1, $843f (KSEG0 alias)
        0x3529_fff0, // ori t1, t1, $fff0 (last MI mirror)
        0x9d23_0004, // lwu v1, 4(t1)
    ]);
    let initial = machine.state_digest();
    let snapshot = machine.snapshot();
    for _ in 0..2 {
        assert_eq!(
            run(&mut machine, 5),
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: 5,
            }
        );
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(2), Some(0x0202_0102));
        assert_eq!(cpu.register(3), Some(0x0202_0102));
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&snapshot);
        assert_eq!(machine.state_digest(), initial);
    }
}

#[test]
fn other_mi_accesses_stop_before_effects() {
    for (word, offset, access) in [
        (0xad00_0004, 4, Access::Store),  // sw zero, 4(t0)
        (0xa500_0006, 6, Access::Store),  // sh zero, 6(t0), low halfword of MI_VERSION
        (0xdd02_0000, 0, Access::Load),   // ld v0, 0(t0), unqualified width
        (0xad00_0008, 8, Access::Store),  // sw zero, 8(t0), read-only MI_INTERRUPT
        (0xa100_000b, 11, Access::Store), // sb zero, 11(t0), low byte of MI_INTERRUPT
    ] {
        let mut machine = load(&[0x3c08_a430, word]);
        assert_eq!(run(&mut machine, 1).retired, 1);
        let before = machine.state_digest();
        assert_eq!(
            run(&mut machine, 1),
            RunReport {
                exit: ExecutionExit::UnsupportedAddress {
                    address: VirtualAddress(MI_BASE + offset),
                    access,
                },
                retired: 0,
            }
        );
        assert_eq!(machine.state_digest(), before);
    }
    let mut machine = load(&[
        0x3c08_a430, // lui t0, $a430
        0x3508_0004, // ori t0, t0, 4
        0x0100_0008, // jr t0
        0,           // nop
    ]);
    assert_eq!(run(&mut machine, 4).retired, 4);
    let before = machine.state_digest();
    assert_eq!(
        run(&mut machine, 1),
        RunReport {
            exit: ExecutionExit::UnsupportedAddress {
                address: VirtualAddress(MI_BASE + 4),
                access: Access::Fetch,
            },
            retired: 0,
        }
    );
    assert_eq!(machine.state_digest(), before);
}

#[test]
fn direct_ram_kernel_keeps_mi_version_unmapped() {
    let bytes = [0x3c08_a430u32, 0x8d02_0004]
        .into_iter()
        .flat_map(u32::to_be_bytes)
        .collect::<Vec<_>>();
    let mut machine = Machine::load_kernel_test_program(
        PhysicalAddress(0),
        VirtualAddress(0xffff_ffff_a000_0000),
        &bytes,
    )
    .unwrap();
    assert_eq!(run(&mut machine, 1).retired, 1);
    let before = machine.state_digest();
    assert_eq!(
        run(&mut machine, 1),
        RunReport {
            exit: ExecutionExit::UnsupportedAddress {
                address: VirtualAddress(MI_BASE + 4),
                access: Access::Load,
            },
            retired: 0,
        }
    );
    assert_eq!(machine.state_digest(), before);
}
