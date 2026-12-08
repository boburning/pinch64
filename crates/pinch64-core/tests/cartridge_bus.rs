// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    Access, CartridgeImage, ExecutionExit, Machine, PhysicalAddress, RunReport, RunRequest,
    TestLoadError, VirtualAddress,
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

fn save_bus_program(program: &[u32]) -> CartridgeImage {
    let mut bytes = vec![0; 0x1000];
    bytes[..4].copy_from_slice(&0x8037_1240u32.to_be_bytes());
    bytes.extend(program.iter().copied().flat_map(u32::to_be_bytes));
    CartridgeImage::from_bytes(bytes).unwrap()
}

#[test]
fn absent_disk_drive_probe_reads_open_bus_even_with_a_parallel_save() {
    // Without a DD attached, the register probe and IPL aperture both
    // repeat the physical halfword address. The CPU selects narrow lanes.
    let program = [
        0x3c08_a500, // lui t0, $a500 (64DD register aperture)
        0x8d02_0508, // lw v0, $508(t0)
        0x8503_050a, // lh v1, $50a(t0)
        0x3c09_a5ff, // lui t1, $a5ff (last register page)
        0x3529_fffc, // ori t1, t1, $fffc
        0x8d24_0000, // lw a0, 0(t1)
        0x9125_0003, // lbu a1, 3(t1)
        0x8526_0002, // lh a2, 2(t1)
        0x3c0a_a600, // lui t2, $a600 (64DD IPL aperture)
        0x8d47_1234, // lw a3, $1234(t2)
        0x3c0b_a7ff, // lui t3, $a7ff (last IPL word)
        0x356b_fffc, // ori t3, t3, $fffc
        0x9d70_0000, // lwu s0, 0(t3)
    ];
    let mut machine = Machine::load_cartridge_test_program_with_sram(
        save_bus_program(&program),
        VirtualAddress(ENTRY),
        Box::new([0x6a; 32 * 1024]),
    )
    .unwrap();
    assert_eq!(
        run(&mut machine, program.len() as u64),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: program.len() as u64
        }
    );
    let cpu = machine.observe_cpu();
    for (register, expected) in [
        (2, 0x0508_0508),
        (3, 0x050a),
        (4, 0xffff_ffff_fffc_fffc),
        (5, 0xfe),
        (6, 0xffff_ffff_ffff_fffe),
        (7, 0x1234_1234),
        (16, 0x0000_0000_fffc_fffc),
    ] {
        assert_eq!(cpu.register(register), Some(expected), "r{register}");
    }
    assert!(
        machine
            .cartridge_sram()
            .unwrap()
            .iter()
            .all(|&byte| byte == 0x6a)
    );
}

#[test]
fn idle_unpopulated_pi_save_reads_repeat_the_latched_halfword_address() {
    // N64brew PI rev. 5761 and Memory Map rev. 5763. An unpopulated
    // PI read uses the aligned starting halfword address twice, while
    // the VR4300 extracts narrow lanes using the original address.
    let program = [
        0x3c08_a800, // lui t0, $a800
        0x3508_dab8, // ori t0, t0, $dab8
        0x8d02_0000, // lw v0, 0(t0), sign-extend $dab8dab8
        0x9d03_0000, // lwu v1, 0(t0)
        0x8104_0001, // lb a0, 1(t0)
        0x9105_0000, // lbu a1, 0(t0)
        0x8506_0002, // lh a2, 2(t0), bus starts at $daba
        0x9507_0002, // lhu a3, 2(t0)
        0x3c09_afff, // lui t1, $afff
        0x3529_fffc, // ori t1, t1, $fffc, last aligned aperture word
        0x9d30_0000, // lwu s0, 0(t1)
        0x3c0a_a460, // lui t2, $a460 (PI)
        0x8d51_0010, // lw s1, PI_STATUS
    ];
    for eeprom in [false, true] {
        let image = save_bus_program(&program);
        let mut machine = if eeprom {
            Machine::load_cartridge_test_program_with_eeprom(image, VirtualAddress(ENTRY), [0; 512])
        } else {
            Machine::load_cartridge_test_program(image, VirtualAddress(ENTRY))
        }
        .unwrap();
        assert_eq!(run(&mut machine, 2).retired, 2);
        let mut replay = Machine::new(VirtualAddress(0));
        replay.restore(&machine.snapshot());
        let remaining = program.len() as u64 - 2;
        for candidate in [&mut machine, &mut replay] {
            assert_eq!(
                run(candidate, remaining),
                RunReport {
                    exit: ExecutionExit::BudgetExhausted,
                    retired: remaining
                },
            );
            for (register, expected) in [
                (2, 0xffff_ffff_dab8_dab8),
                (3, 0xdab8_dab8),
                (4, 0xffff_ffff_ffff_ffb8),
                (5, 0xda),
                (6, 0xffff_ffff_ffff_daba),
                (7, 0xdaba),
                (16, 0xfffc_fffc),
                (17, 0),
            ] {
                assert_eq!(candidate.observe_cpu().register(register), Some(expected));
            }
        }
        assert_eq!(machine.state_digest(), replay.state_digest());
    }
}

#[test]
fn a_populated_sram_window_never_uses_the_unpopulated_read_fallback() {
    let program = [0x3c08_a800, 0x8d02_0124]; // lui t0, $a800; lw v0, $124(t0)
    let mut machine = Machine::load_cartridge_test_program_with_sram(
        save_bus_program(&program),
        VirtualAddress(ENTRY),
        Box::new([0x61; 32 * 1024]),
    )
    .unwrap();
    assert_eq!(
        run(&mut machine, 2),
        RunReport {
            exit: ExecutionExit::UnsupportedAddress {
                address: VirtualAddress(0xffff_ffff_a800_0124),
                access: Access::Load,
            },
            retired: 1,
        },
    );
    assert_eq!(machine.observe_cpu().register(2), Some(0));
}

#[test]
fn unpopulated_save_reads_leave_a_pending_rom_dma_undisturbed() {
    let program = [
        0x3c08_a460, // lui t0, $a460 (PI)
        0x3c09_1000, // lui t1, $1000 (cartridge ROM)
        0xad09_0004, // sw t1, PI_CART_ADDR
        0x340a_0200, // ori t2, zero, $200
        0xad0a_0000, // sw t2, PI_DRAM_ADDR
        0x340b_003f, // ori t3, zero, 63
        0xad0b_000c, // sw t3, PI_WR_LEN, 64 bytes
        0x3c0c_a800, // lui t4, $a800 (unpopulated save aperture)
        0x8d10_0010, // lw s0, PI_STATUS
        0x9182_1235, // lbu v0, $1235(t4), while ROM DMA is active
    ];
    let mut machine =
        Machine::load_cartridge_test_program(save_bus_program(&program), VirtualAddress(ENTRY))
            .unwrap();
    assert_eq!(run(&mut machine, 9).retired, 9);
    assert_eq!(machine.observe_cpu().register(16), Some(1));
    let before = machine.state_digest();
    assert_eq!(
        run(&mut machine, 1),
        RunReport {
            exit: ExecutionExit::UnsupportedAddress {
                address: VirtualAddress(0xffff_ffff_a800_1235),
                access: Access::Load,
            },
            retired: 0,
        },
    );
    assert_eq!(machine.state_digest(), before);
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
fn incomplete_pi_word_and_unsupported_rom_width_exit_before_effects() {
    let data = [0xab, 0xcd, 0x80, 1, 0xfe, 0xdc, 0xba, 0x98];
    for (word, fault_address) in [
        (0x9102_0008, ENTRY + 0x38), // lbu v0, 8(t0), incomplete PI word
        (0x8503_0008, ENTRY + 0x38), // lh v1, 8(t0), incomplete PI word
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

#[test]
fn cartridge_guest_uses_base_rdram_through_the_last_word_and_restores_it() {
    // N64brew RDRAM revision 5944: the base motherboard has 4 MiB of RDRAM.
    let words: [u32; 11] = [
        0x3c08_a03f, // lui t0, $a03f
        0x3508_fffc, // ori t0, t0, $fffc (last installed word)
        0x3c09_803f, // lui t1, $803f (uncached KSEG0 test alias)
        0x3529_fffc, // ori t1, t1, $fffc
        0x3c0a_dead, // lui t2, $dead
        0x354a_beef, // ori t2, t2, $beef
        0xad0a_0000, // sw t2, 0(t0)
        0x8d22_0000, // lw v0, 0(t1)
        0x3c0b_a040, // lui t3, $a040 (first byte above the installed RAM)
        0x8d63_0000, // lw v1, 0(t3)
        0,
    ];
    let mut bytes = vec![0; 0x1000];
    bytes[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    bytes.extend(words.into_iter().flat_map(u32::to_be_bytes));
    let mut machine = Machine::load_cartridge_test_program(
        CartridgeImage::from_bytes(bytes).unwrap(),
        VirtualAddress(ENTRY),
    )
    .unwrap();

    assert!(machine.m1_snapshot_capacity().is_none());
    assert!(machine.run_to_field(7).is_none());
    assert_eq!(
        run(&mut machine, 7),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: 7
        }
    );
    assert_eq!(machine.observe_word(PhysicalAddress(0)), Some(0));
    assert_eq!(
        machine.observe_word(PhysicalAddress(0x003f_fffc)),
        Some(0xdead_beef)
    );
    let snapshot = machine.snapshot();
    let digest = machine.state_digest();
    machine = Machine::new(VirtualAddress(0));
    machine.restore(&snapshot);
    assert_eq!(machine.state_digest(), digest);
    assert_eq!(
        run(&mut machine, 2),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: 2
        }
    );
    assert_eq!(
        machine.observe_cpu().register(2),
        Some(0xffff_ffff_dead_beef)
    );
    let before = machine.state_digest();
    assert_eq!(
        run(&mut machine, 1),
        RunReport {
            exit: ExecutionExit::UnsupportedAddress {
                address: VirtualAddress(0xffff_ffff_a040_0000),
                access: Access::Load,
            },
            retired: 0,
        }
    );
    assert_eq!(machine.state_digest(), before);
}

#[test]
fn uncached_narrow_rom_reads_observe_the_two_parallel_bus_halfwords() {
    // N64brew Memory Map rev. 5763: PI sends the halfword at address & !1
    // first and the next halfword second. CPU lane extraction uses the
    // original address. Thus offsets 2 and 3 use the bytes at 4 and 5.
    let data = [0xab, 0xcd, 0x80, 1, 0xfe, 0xdc, 0xba, 0x98];
    for (opcode, offset, expected) in [
        (0x20, 0, 0xffff_ffff_ffff_ffab), // LB
        (0x20, 1, 0xffff_ffff_ffff_ffcd),
        (0x20, 2, 0xffff_ffff_ffff_fffe),
        (0x20, 3, 0xffff_ffff_ffff_ffdc),
        (0x24, 0, 0xab), // LBU
        (0x24, 1, 0xcd),
        (0x24, 2, 0xfe),
        (0x24, 3, 0xdc),
        (0x21, 0, 0xffff_ffff_ffff_abcd), // LH
        (0x21, 2, 0xffff_ffff_ffff_fedc),
        (0x25, 0, 0xabcd), // LHU
        (0x25, 2, 0xfedc),
    ] {
        for (base, immediate) in [(8, offset), (9, 0x1030 + offset)] {
            let instruction = (opcode << 26) | (base << 21) | (3 << 16) | immediate;
            let mut machine = Machine::load_cartridge_test_program(
                image(instruction, data),
                VirtualAddress(ENTRY),
            )
            .unwrap();
            assert_eq!(
                run(&mut machine, 9),
                RunReport {
                    exit: ExecutionExit::BudgetExhausted,
                    retired: 9,
                }
            );
            assert_eq!(machine.observe_cpu().register(3), Some(expected));
        }
    }
}

#[test]
fn misaligned_rom_halfword_delivers_an_address_error_before_pi_access() {
    let mut machine = Machine::load_cartridge_test_program(
        image(0x8503_0001, [0; 8]), // lh v1, 1(t0)
        VirtualAddress(ENTRY),
    )
    .unwrap();
    assert_eq!(
        run(&mut machine, 9),
        RunReport {
            exit: ExecutionExit::AddressErrorDelivered {
                address: VirtualAddress(ENTRY + 0x31),
                access: Access::Load,
            },
            retired: 8,
        }
    );
    assert_eq!(machine.observe_cpu().register(3), Some(0));
    assert_eq!(
        machine.observe_cpu().pc,
        VirtualAddress(0xffff_ffff_8000_0180)
    );
}
