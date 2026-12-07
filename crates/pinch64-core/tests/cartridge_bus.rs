// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    Access, CartridgeImage, ExecutionExit, Machine, RunReport, RunRequest, TestLoadError,
    VirtualAddress,
};

const ENTRY: u64 = 0xffff_ffff_b000_1000;

fn image(last_instruction: u32, data: [u8; 8]) -> CartridgeImage {
    // N64brew memory map revision 5763 puts the cartridge at physical
    // 0x10000000. Test code begins after the complete header and IPL3.
    let words: [u32; 9] = [
        0x3c08_b000,      // lui t0, $b000
        0x3508_1030,      // ori t0, t0, $1030
        0x8d02_0000,      // lw v0, 0(t0)
        0x8d04_0004,      // lw a0, 4(t0)
        0x3c09_9000,      // lui t1, $9000 (uncached KSEG0 alias)
        0x9d26_1034,      // lwu a2, $1034(t1)
        0,                // nop
        0,                // nop
        last_instruction, // deliberate unsupported ROM access
    ];
    let mut bytes = vec![0; 0x103a];
    bytes[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    for (index, word) in words.into_iter().enumerate() {
        let at = 0x1000 + index * 4;
        bytes[at..at + 4].copy_from_slice(&word.to_be_bytes());
    }
    bytes[0x1030..0x1038].copy_from_slice(&data);
    CartridgeImage::from_bytes(bytes).unwrap()
}

fn run(machine: &mut Machine, budget: u64) -> RunReport {
    machine.run(RunRequest {
        instruction_budget: budget,
        stop_at: None,
        event_at: None,
    })
}

#[test]
fn uncached_rom_fetch_and_load_use_the_same_normalized_bytes_after_restore() {
    let data = [0xab, 0xcd, 0x80, 1, 0xfe, 0xdc, 0xba, 0x98];
    let mut machine = Machine::load_cartridge_test_program(
        image(0xad06_0000, data), // sw a2, 0(t0)
        VirtualAddress(ENTRY),
    )
    .unwrap();
    let original_digest = machine.state_digest();
    let snapshot = machine.snapshot();

    let mut other_data = data;
    other_data[0] = 0xaa;
    let other =
        Machine::load_cartridge_test_program(image(0xad06_0000, other_data), VirtualAddress(ENTRY))
            .unwrap();
    assert_ne!(other.state_digest(), original_digest);

    for _ in 0..2 {
        assert_eq!(
            run(&mut machine, 8),
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: 8
            }
        );
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(2), Some(0xffff_ffff_abcd_8001));
        assert_eq!(cpu.register(4), Some(0xffff_ffff_fedc_ba98));
        assert_eq!(cpu.register(6), Some(0x0000_0000_fedc_ba98));
        let before = machine.state_digest();
        assert_eq!(
            run(&mut machine, 1),
            RunReport {
                exit: ExecutionExit::UnsupportedAddress {
                    address: VirtualAddress(ENTRY + 0x30),
                    access: Access::Store
                },
                retired: 0
            }
        );
        assert_eq!(machine.state_digest(), before);
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&snapshot);
        assert_eq!(machine.state_digest(), original_digest);
    }
}

#[test]
fn rom_reads_require_the_complete_range_and_entry_must_point_into_rom() {
    let mut machine = Machine::load_cartridge_test_program(
        image(0x8d05_0008, [0; 8]), // lw a1, 8(t0), straddles the image end
        VirtualAddress(0xffff_ffff_9000_1000),
    )
    .unwrap();
    assert_eq!(run(&mut machine, 8).retired, 8);
    let cpu = machine.observe_cpu();
    assert_eq!(
        run(&mut machine, 1),
        RunReport {
            exit: ExecutionExit::UnsupportedAddress {
                address: VirtualAddress(ENTRY + 0x38),
                access: Access::Load
            },
            retired: 0
        }
    );
    assert_eq!(machine.observe_cpu(), cpu);
    for address in [ENTRY + 1, ENTRY + 0x38, 0xb000_1000, 0xffff_ffff_a000_1000] {
        assert!(matches!(
            Machine::load_cartridge_test_program(image(0, [0; 8]), VirtualAddress(address)),
            Err(TestLoadError::InvalidEntry)
        ));
    }
}

#[test]
fn unsupported_rom_load_widths_exit_without_reading_raw_lanes() {
    let data = [0xab, 0xcd, 0x80, 1, 0xfe, 0xdc, 0xba, 0x98];
    for (word, fault_address) in [
        (0x9102_0000, ENTRY + 0x30), // lbu v0, 0(t0)
        (0x8503_0002, ENTRY + 0x32), // lh v1, 2(t0), external PI lane quirk
        (0xdd05_0000, ENTRY + 0x30), // ld a1, 0(t0)
    ] {
        let mut machine =
            Machine::load_cartridge_test_program(image(word, data), VirtualAddress(ENTRY)).unwrap();
        assert_eq!(run(&mut machine, 8).retired, 8);
        let before = machine.state_digest();
        assert_eq!(
            run(&mut machine, 1),
            RunReport {
                exit: ExecutionExit::UnsupportedAddress {
                    address: VirtualAddress(fault_address),
                    access: Access::Load,
                },
                retired: 0,
            }
        );
        assert_eq!(machine.state_digest(), before);
    }
}
