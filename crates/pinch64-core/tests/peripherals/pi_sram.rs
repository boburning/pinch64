// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    Access, CartridgeImage, ExecutionExit, Machine, PhysicalAddress, RunReport, RunRequest,
    VirtualAddress,
};

const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_b000_1000);
const INPUT: u32 = 0x500;
const OUTPUT: u32 = 0x700;
const SRAM_OFFSET: usize = 0x100;
const LENGTH: usize = 136;
const REQUEST: u64 = 16;
const FIRST_VISIBLE: u64 = 525;
const COMPLETE: u64 = 585;
const SRAM_BYTES: usize = 32 * 1024;
const BANKED_SRAM_BYTES: usize = 3 * SRAM_BYTES;

// Domain 2 uses LAT=5, PWD=2, PGS=5 (128-byte pages), RLS=1. The
// first 128 bytes cost (20 + 64*5) RCP clocks and the last eight cost
// (20 + 4*5). The nominal CPU deadline is 3/2 of each accumulated cost.
const WRITE: [u32; 16] = [
    0x3c10_a460, // lui s0, $a460
    0x3c11_0800, // lui s1, $0800
    0x3631_0100, // ori s1, s1, $100
    0x3408_0005, // ori t0, zero, 5
    0xae08_0024, // sw t0, PI_BSD_DOM2_LAT
    0x3408_0002, // ori t0, zero, 2
    0xae08_0028, // sw t0, PI_BSD_DOM2_PWD
    0x3408_0005, // ori t0, zero, 5
    0xae08_002c, // sw t0, PI_BSD_DOM2_PGS
    0x3408_0001, // ori t0, zero, 1
    0xae08_0030, // sw t0, PI_BSD_DOM2_RLS
    0x3408_0500, // ori t0, zero, $500
    0xae08_0000, // sw t0, PI_DRAM_ADDR
    0xae11_0004, // sw s1, PI_CART_ADDR
    0x3408_0087, // ori t0, zero, 135
    0xae08_0008, // sw t0, PI_RD_LEN (RDRAM to cartridge)
];

fn image(words: &[u32]) -> CartridgeImage {
    let mut bytes = vec![0; 0x1000 + words.len() * 4];
    bytes[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    for (target, word) in bytes[0x1000..].as_chunks_mut::<4>().0.iter_mut().zip(words) {
        *target = word.to_be_bytes();
    }
    CartridgeImage::from_bytes(bytes).unwrap()
}

fn request(machine: &mut Machine, instruction_budget: u64) -> RunReport {
    machine.run(RunRequest {
        instruction_budget,
        stop_at: None,
        event_at: None,
    })
}

fn run(machine: &mut Machine, instruction_budget: u64) {
    assert_eq!(
        request(machine, instruction_budget),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: instruction_budget,
        }
    );
}

fn fill_input(machine: &mut Machine, bytes: &[u8]) {
    for (i, value) in bytes.iter().copied().enumerate() {
        machine
            .record_test_write(PhysicalAddress(INPUT + i as u32), value)
            .unwrap();
    }
}

fn load_sram(words: &[u32], initial: u8) -> Machine {
    Machine::load_cartridge_test_program_with_sram(
        image(words),
        ENTRY,
        Box::new([initial; SRAM_BYTES]),
    )
    .unwrap()
}

fn declared_sram_rom(words: &[u32], configuration: u8) -> Vec<u8> {
    let mut bytes = image(words).bytes().to_vec();
    bytes[0x3c..0x40].copy_from_slice(&[b'E', b'D', b'E', configuration]);
    bytes
}

#[test]
fn programmed_sram_reads_follow_pi_halfword_lanes_in_each_board() {
    let pattern = [0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc, 0xde, 0xf0];
    for (configuration, address) in [
        (0x30, 0x0800_7ff8u32), // last eight bytes of the single bank
        (0x40, 0x0808_7ff8),    // last eight bytes of the third bank
        (0x60, 0x0801_fff8),    // last eight bytes of linear SRAM
    ] {
        let mut program = WRITE.to_vec();
        program[1] = 0x3c11_0000 | (address >> 16);
        program[2] = 0x3631_0000 | (address & 0xffff);
        program[14] = 0x3408_0007;
        program.resize(75, 0); // one address phase plus four Domain 2 halfwords
        let pio_start = program.len() as u64;
        program.extend([
            0x3c09_0000 | ((address | 0xa000_0000) >> 16),
            0x3529_0000 | (address & 0xffff),
            0x3c0a_a460, // t2 = PI registers
            0x8d30_0000, // lw s0, first four bytes
            0x8d51_0004, // s1 = cursor after the word
            0x9532_0002, // lhu s2, the CPU extracts lanes 2 and 3 of the PI word
            0x8d53_0004, // s3 = cursor after the halfword
            0x9134_0003, // lbu s4, same bus halfwords with the last lane selected
            0x8d55_0004, // s5 = cursor after the byte
        ]);
        let end = program.len() as u64;
        program.push(0x9520_0006); // its second bus halfword would leave the SRAM window
        let cartridge =
            CartridgeImage::from_bytes(declared_sram_rom(&program, configuration)).unwrap();
        let mut machine = Machine::load_cartridge_test_program(cartridge, ENTRY).unwrap();
        fill_input(&mut machine, &pattern);
        run(&mut machine, pio_start);
        let boundary = machine.snapshot();
        let mut digest = None;
        for _ in 0..2 {
            machine.restore(&boundary);
            run(&mut machine, end - pio_start);
            let cpu = machine.observe_cpu();
            for (register, expected) in [
                (16, 0x1234_5678),
                (17, u64::from(address + 4)),
                (18, 0x9abc),
                (19, u64::from(address + 6)),
                (20, 0xbc),
                (21, u64::from(address + 6)),
            ] {
                assert_eq!(cpu.register(register), Some(expected), "r{register}");
            }
            let current = machine.state_digest();
            assert_eq!(
                request(&mut machine, 1),
                RunReport {
                    exit: ExecutionExit::UnsupportedAddress {
                        address: VirtualAddress(((address + 6) | 0xa000_0000) as i32 as i64 as u64),
                        access: Access::Load,
                    },
                    retired: 0,
                }
            );
            assert_eq!(machine.state_digest(), current);
            assert_eq!(*digest.get_or_insert(current), current);
        }
    }
}

// Fetch from uncached RDRAM while the PI external bus owns a write.
const JUMP_TO_RDRAM: [u32; 3] = [0x3c1a_a000, 0x0340_0008, 0];

fn start_rdram_program(machine: &mut Machine, program: &[u32]) {
    for (offset, byte) in program
        .iter()
        .copied()
        .flat_map(u32::to_be_bytes)
        .enumerate()
    {
        machine
            .record_test_write(PhysicalAddress(offset as u32), byte)
            .unwrap();
    }
    run(machine, JUMP_TO_RDRAM.len() as u64);
    assert_eq!(
        machine.observe_cpu().pc,
        VirtualAddress(0xffff_ffff_a000_0000)
    );
}

#[test]
fn programmed_sram_store_publishes_at_the_domain_deadline_on_each_board() {
    for (configuration, address, offset) in [
        (0x30, 0x0800_7ff8u32, 0x7ff8),
        (0x40, 0x0808_7ff8, 0x17ff8),
        (0x60, 0x0801_fff8, 0x1fff8),
    ] {
        let mut program = vec![
            0x3c08_a460, // t0 = PI registers
            0x340b_0005,
            0xad0b_0024, // Domain 2 LAT
            0x340b_0002,
            0xad0b_0028, // Domain 2 PWD
            0x340b_0001,
            0xad0b_0030, // Domain 2 RLS
            0x3c09_0000 | ((address | 0xa000_0000) >> 16),
            0x3529_0000 | (address & 0xffff),
            0x3c0a_1234,
            0x354a_5678,
            0xad2a_0000, // sw t2, first programmed word
        ];
        let issued = program.len() as u64;
        // One 20-clock address phase and two 5-clock halfwords cost 45 CPU ticks.
        let deadline = issued - 1 + 45;
        program.extend([
            0x8d10_0004, // s0 = PI_CART_ADDR
            0x8d11_0010, // s1 = PI_STATUS
            0xad20_0004, // a second valid store while busy is ignored
        ]);
        program.resize(deadline as usize - 1, 0);
        program.extend([
            0x8d12_0010, // s2 = PI_STATUS just before the deadline
            0x8d13_0010, // s3 = PI_STATUS after publication
            0x9d34_0000, // s4 = committed word
            0xa52a_0006, // sh t2, crosses the end of the selected decode
        ]);
        let cartridge =
            CartridgeImage::from_bytes(declared_sram_rom(&JUMP_TO_RDRAM, configuration)).unwrap();
        let mut machine = Machine::load_cartridge_test_program(cartridge, ENTRY).unwrap();
        start_rdram_program(&mut machine, &program);
        run(&mut machine, issued);
        let boundary = machine.snapshot();
        let mut digest = None;
        for _ in 0..2 {
            machine.restore(&boundary);
            run(&mut machine, deadline - 1 - issued);
            assert!(machine.cartridge_sram_write_pending());
            assert!(!machine.cartridge_save_busy());
            assert_eq!(
                machine.cartridge_sram_bytes().unwrap()[offset..offset + 8],
                [0xff; 8]
            );
            run(&mut machine, 1);
            assert!(!machine.cartridge_sram_write_pending());
            assert_eq!(
                machine.cartridge_sram_bytes().unwrap()[offset..offset + 8],
                [0x12, 0x34, 0x56, 0x78, 0xff, 0xff, 0xff, 0xff]
            );
            run(&mut machine, 2);
            let cpu = machine.observe_cpu();
            for (register, expected) in [
                (16, u64::from(address + 4)),
                (17, 2),
                (18, 2),
                (19, 0),
                (20, 0x1234_5678),
            ] {
                assert_eq!(cpu.register(register), Some(expected), "r{register}");
            }
            let current = machine.state_digest();
            assert_eq!(
                request(&mut machine, 1),
                RunReport {
                    exit: ExecutionExit::UnsupportedAddress {
                        address: VirtualAddress(((address + 6) | 0xa000_0000) as i32 as i64 as u64),
                        access: Access::Store,
                    },
                    retired: 0,
                }
            );
            assert_eq!(machine.state_digest(), current);
            assert_eq!(*digest.get_or_insert(current), current);
        }
    }
}

#[test]
fn programmed_cartridge_load_returns_the_pending_sram_store_word() {
    for read in [0x9d02_0110, 0x9d62_0000] {
        let program = [
            0x3c08_a800, // t0 = SRAM
            0x3c09_a460, // t1 = PI registers
            0x3c0b_b000, // t3 = ROM
            0x3c0a_89ab,
            0x354a_cdef,
            0xa50a_0102, // sh t2, starts at $102 and drives the full unshifted word
            read,        // lwu v0 from another SRAM address or from ROM
            0x8d23_0004, // v1 = PI_CART_ADDR, still at the store's next halfword
            0x8d24_0010, // a0 = PI_STATUS after the read completes the pending store
            0x9505_0102, // lhu a1, now reads the committed bus word at $102
        ];
        let mut machine = load_sram(&JUMP_TO_RDRAM, 0x7e);
        start_rdram_program(&mut machine, &program);
        run(&mut machine, 6);
        let pending = machine.snapshot();
        let mut digest = None;
        for _ in 0..2 {
            machine.restore(&pending);
            let bytes = &machine.cartridge_sram().unwrap()[0x100..0x108];
            assert_eq!(bytes, &[0x7e; 8]);
            assert!(machine.cartridge_sram_write_pending());
            run(&mut machine, 1); // the read consumes the store early
            assert!(!machine.cartridge_sram_write_pending());
            run(&mut machine, 3);
            let cpu = machine.observe_cpu();
            assert_eq!(cpu.register(2), Some(0x89ab_cdef));
            assert_eq!(cpu.register(3), Some(0x0800_0106));
            assert_eq!(cpu.register(4), Some(0));
            assert_eq!(cpu.register(5), Some(0xcdef));
            assert_eq!(
                machine.cartridge_sram().unwrap()[0x100..0x108],
                [0x7e, 0x7e, 0x89, 0xab, 0xcd, 0xef, 0x7e, 0x7e]
            );
            let current = machine.state_digest();
            assert_eq!(*digest.get_or_insert(current), current);
        }
    }
}

#[test]
fn programmed_sram_access_during_dma_preserves_the_pending_transfer() {
    for (instruction, access) in [(0x8d22_0100, Access::Load), (0xad22_0100, Access::Store)] {
        let program = [
            WRITE.as_slice(),
            &[
                0x3c09_a800, // t1 = configured SRAM
                instruction, // access during the pending SRAM DMA
            ],
        ]
        .concat();
        let mut machine = load_sram(&program, 0x76);
        fill_input(&mut machine, &[0x34; LENGTH]);
        run(&mut machine, REQUEST + 1);
        let state = machine.state_digest();
        assert_eq!(
            request(&mut machine, 1),
            RunReport {
                exit: ExecutionExit::UnsupportedAddress {
                    address: VirtualAddress(0xffff_ffff_a800_0100),
                    access,
                },
                retired: 0,
            }
        );
        assert_eq!(machine.state_digest(), state);
    }
}

#[test]
fn linear_sram_transfers_cross_internal_boundaries_and_resume_the_pending_tail() {
    // The SummerCart64 unbanked decode uses a contiguous 128 KiB aperture.
    // A transfer at $7ff8 crosses both a PI timing page and the 32 KiB
    // boundary inside the first 128-byte buffer.
    const START: usize = 0x7ff8;
    const FIRST_VISIBLE: u64 = REQUEST - 1 + (2 * 20 + 64 * 5) * 3 / 2;
    let mut program = WRITE.to_vec();
    program[2] = 0x3631_7ff8; // ori s1, s1, $7ff8
    program.resize(COMPLETE as usize, 0);
    program.extend([
        0x3408_0002, // ori t0, zero, 2
        0xae08_0010, // sw t0, PI_STATUS, acknowledge
        0x3408_0700, // ori t0, zero, $700
        0xae08_0000, // sw t0, PI_DRAM_ADDR
        0xae11_0004, // sw s1, PI_CART_ADDR
        0x3408_0087, // ori t0, zero, 135
        0xae08_000c, // sw t0, PI_WR_LEN (cartridge to RDRAM)
    ]);
    let end_of_read = program.len() as u64 - REQUEST + COMPLETE;
    program.resize(end_of_read as usize, 0);
    // 1 Mibit, plus independent low configuration flags.
    let mut rom = declared_sram_rom(&program, 0x62);
    for chunk in rom.as_chunks_mut::<4>().0 {
        chunk.reverse();
    }
    let mut machine =
        Machine::load_cartridge_test_program(CartridgeImage::from_bytes(rom).unwrap(), ENTRY)
            .unwrap();
    assert!(machine.cartridge_sram().is_none());
    assert_eq!(
        machine.cartridge_sram_bytes(),
        Some(&[0xff; 128 * 1024][..])
    );
    let payload: [u8; LENGTH] = std::array::from_fn(|i| (0x40 + i) as u8);
    fill_input(&mut machine, &payload);

    run(&mut machine, FIRST_VISIBLE - 1);
    assert_eq!(
        &machine.cartridge_sram_bytes().unwrap()[START..START + LENGTH],
        &[0xff; LENGTH]
    );
    run(&mut machine, 1);
    let partial = machine.cartridge_sram_bytes().unwrap();
    assert_eq!(&partial[START..START + 128], &payload[..128]);
    assert_eq!(&partial[START + 128..START + LENGTH], &[0xff; 8]);
    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&machine.snapshot());
    for candidate in [&mut machine, &mut replay] {
        run(candidate, end_of_read - FIRST_VISIBLE);
        assert_eq!(
            candidate.observe_bytes(PhysicalAddress(OUTPUT), LENGTH),
            Some(payload.as_slice())
        );
        let committed = candidate.cartridge_sram_bytes().unwrap();
        assert_eq!(&committed[START..START + LENGTH], &payload);
        assert_eq!(committed[START - 1], 0xff);
        assert_eq!(committed[START + LENGTH], 0xff);
    }
    assert_eq!(machine.state_digest(), replay.state_digest());
}

#[test]
fn linear_sram_rejects_overruns_and_banked_aliases_before_arming_dma() {
    for (upper, lower, length) in [(0x0801, 0xfffe, 4), (0x0802, 0, 2), (0x0804, 0, 2)] {
        for length_store_offset in [8, 12] {
            let mut program = WRITE;
            program[1] = 0x3c11_0000 | upper;
            program[2] = 0x3631_0000 | lower;
            program[14] = 0x3408_0000 | (length - 1);
            program[15] = 0xae08_0000 | length_store_offset;
            let rom = declared_sram_rom(&program, 0x60);
            let mut machine = Machine::load_cartridge_test_program(
                CartridgeImage::from_bytes(rom).unwrap(),
                ENTRY,
            )
            .unwrap();
            run(&mut machine, REQUEST - 1);
            let before = machine.state_digest();
            assert_eq!(
                request(&mut machine, 1),
                RunReport {
                    exit: ExecutionExit::UnsupportedAddress {
                        address: VirtualAddress(
                            0xffff_ffff_a460_0000 + u64::from(length_store_offset)
                        ),
                        access: Access::Store,
                    },
                    retired: 0,
                }
            );
            assert_eq!(machine.state_digest(), before);
        }
    }
}

#[test]
fn banked_sram_dma_keeps_independent_windows_and_replays_a_pending_write() {
    // Pinned ares and SummerCart64 select banks at physical 08000000,
    // 08040000 and 08080000. Each bank has the established 32 KiB aperture.
    let mut program = Vec::new();
    let mut pending_at = 0;
    for bank in 0..3 {
        let mut write = WRITE;
        write[1] = 0x3c11_0800 | ((bank as u32) << 2); // lui s1, selected PI bank
        write[11] = 0x3408_0000 | (0x500 + ((bank as u32) << 9)); // ori t0, source $500/$700/$900
        let start = program.len();
        program.extend(write);
        if bank == 1 {
            pending_at = program.len() as u64;
        }
        program.resize(start + COMPLETE as usize, 0);
        program.extend([
            0x3408_0002,                        // ori t0, zero, 2
            0xae08_0010,                        // sw t0, PI_STATUS, acknowledge
            0x3408_1000 | ((bank as u32) << 9), // ori t0, destination at $1000 + bank*$200
            0xae08_0000,                        // sw t0, PI_DRAM_ADDR
            0xae11_0004,                        // sw s1, PI_CART_ADDR
            0x3408_0087,                        // ori t0, zero, 135
            0xae08_000c,                        // sw t0, PI_WR_LEN (cartridge to RDRAM)
        ]);
        let deadline = program.len() as u64 - REQUEST + COMPLETE;
        program.resize(deadline as usize, 0);
    }
    let finish = program.len() as u64;
    let mut image_bytes = declared_sram_rom(&program, 0x40);
    for chunk in image_bytes.as_chunks_mut::<4>().0 {
        chunk.reverse();
    }
    let image = CartridgeImage::from_bytes(image_bytes).unwrap();
    let mut machine = Machine::load_cartridge_test_program(image, ENTRY).unwrap();
    assert!(machine.cartridge_sram().is_none());
    let initial = machine.cartridge_sram_bytes().unwrap();
    assert_eq!(initial.len(), BANKED_SRAM_BYTES);
    assert!(initial.iter().all(|&byte| byte == 0xff));
    for (bank, address) in [0x500, 0x700, 0x900].into_iter().enumerate() {
        for offset in 0..LENGTH {
            machine
                .record_test_write(PhysicalAddress(address + offset as u32), 0xa1 + bank as u8)
                .unwrap();
        }
    }
    run(&mut machine, pending_at);
    let mid = machine.cartridge_sram_bytes().unwrap();
    assert_eq!(&mid[SRAM_OFFSET..SRAM_OFFSET + LENGTH], &[0xa1; LENGTH]);
    assert!(mid[SRAM_BYTES..].iter().all(|&value| value == 0xff));
    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&machine.snapshot());
    for candidate in [&mut machine, &mut replay] {
        run(candidate, finish - pending_at);
        for bank in 0..3 {
            assert_eq!(
                candidate.observe_bytes(PhysicalAddress(0x1000 + bank * 0x200), LENGTH),
                Some(&[0xa1 + bank as u8; LENGTH][..]),
            );
        }
        let committed = candidate.cartridge_sram_bytes().unwrap();
        for (bank, bytes) in committed.as_chunks::<SRAM_BYTES>().0.iter().enumerate() {
            assert_eq!(
                &bytes[SRAM_OFFSET..SRAM_OFFSET + LENGTH],
                &[0xa1 + bank as u8; LENGTH]
            );
            assert_eq!(bytes[SRAM_OFFSET - 1], 0xff);
            assert_eq!(bytes[SRAM_OFFSET + LENGTH], 0xff);
        }
    }
    assert_eq!(machine.state_digest(), replay.state_digest());

    let mut cold_rom = include_bytes!("../fixtures/libdragon-ipl3-compat.z64").to_vec();
    cold_rom[0x3c..0x40].copy_from_slice(&[b'E', b'D', b'P', 0x40]);
    let commit = machine.cartridge_sram_bytes().unwrap();
    let restarted = Machine::start_cartridge_ipl3_with_save(
        CartridgeImage::from_bytes(cold_rom).unwrap(),
        commit.into(),
    )
    .unwrap();
    assert_eq!(restarted.cartridge_sram_bytes(), Some(commit));
    assert_eq!(restarted.observe_cpu().register(20), Some(0)); // PAL handoff
}

#[test]
fn banked_sram_rejects_holes_a_fourth_bank_and_cross_bank_programming() {
    for (upper, lower) in [(0x0800, 0x8000), (0x080c, 0), (0x0808, 0x7f80)] {
        for length_store_offset in [8, 12] {
            let mut program = WRITE;
            program[1] = 0x3c11_0000 | upper;
            program[2] = 0x3631_0000 | lower;
            program[15] = 0xae08_0000 | length_store_offset;
            let image = CartridgeImage::from_bytes(declared_sram_rom(&program, 0x40)).unwrap();
            let mut machine = Machine::load_cartridge_test_program(image, ENTRY).unwrap();
            run(&mut machine, REQUEST - 1);
            let before = machine.state_digest();
            assert_eq!(
                request(&mut machine, 1),
                RunReport {
                    exit: ExecutionExit::UnsupportedAddress {
                        address: VirtualAddress(
                            0xffff_ffff_a460_0000 + u64::from(length_store_offset)
                        ),
                        access: Access::Store,
                    },
                    retired: 0,
                },
            );
            assert_eq!(machine.state_digest(), before);
        }
    }
}

#[test]
fn homebrew_sram_declaration_enables_the_pi_device_in_each_image_byte_order() {
    let mut program = WRITE.to_vec();
    program.resize(COMPLETE as usize, 0);
    let base = image(&program);
    for unit in [1, 2, 4] {
        let mut bytes = base.bytes().to_vec();
        // The ED marker and save nibble 3 come from libdragon's SRAM256K
        // header format. Low configuration flags do not select capacity.
        bytes[0x3c..0x40].copy_from_slice(&[b'E', b'D', 0, 0x32]);
        for chunk in bytes.chunks_exact_mut(unit) {
            chunk.reverse();
        }
        let cartridge = CartridgeImage::from_bytes(bytes.clone()).unwrap();
        let mut machine = Machine::load_cartridge_test_program(cartridge, ENTRY).unwrap();
        assert!(
            machine.cartridge_sram().is_some(),
            "declared SRAM should be active"
        );
        assert!(
            machine
                .cartridge_sram()
                .unwrap()
                .iter()
                .all(|&byte| byte == 0xff)
        );
        assert_eq!(machine.cartridge_eeprom_bytes(), None);
        fill_input(&mut machine, &[0xa6; LENGTH]);
        run(&mut machine, COMPLETE);
        let sram = machine.cartridge_sram().unwrap();
        assert_eq!(sram[SRAM_OFFSET..SRAM_OFFSET + LENGTH], [0xa6; LENGTH]);
        assert_eq!(sram[SRAM_OFFSET + LENGTH], 0xff);

        let cartridge = CartridgeImage::from_bytes(bytes).unwrap();
        let explicit =
            Machine::load_cartridge_test_program_with_eeprom(cartridge, ENTRY, [0x53; 512])
                .unwrap();
        assert!(explicit.cartridge_sram().is_none());
        assert_eq!(explicit.cartridge_eeprom(), Some(&[0x53; 512]));
    }

    let mut bytes = base.bytes().to_vec();
    for (id, code) in [
        (*b"SM", 0x30),
        (*b"SM", 0x60),
        (*b"ED", 0x50),
        (*b"ED", 0x70),
    ] {
        bytes[0x3c..0x3e].copy_from_slice(&id);
        bytes[0x3f] = code;
        let cartridge = CartridgeImage::from_bytes(bytes.clone()).unwrap();
        let machine = Machine::load_cartridge_test_program(cartridge, ENTRY).unwrap();
        assert!(machine.cartridge_sram_bytes().is_none());
        assert_eq!(machine.cartridge_eeprom_bytes(), None);
    }
}

#[test]
fn explicit_sram_board_takes_precedence_over_rom_header_configuration() {
    let mut bytes = image(&[0]).bytes().to_vec();
    for eeprom in [0x10, 0x20] {
        bytes[0x3c..0x40].copy_from_slice(&[b'E', b'D', 0, eeprom]);
        let cartridge = CartridgeImage::from_bytes(bytes.clone()).unwrap();
        let machine = Machine::load_cartridge_test_program_with_sram(
            cartridge,
            ENTRY,
            Box::new([0x42; SRAM_BYTES]),
        )
        .unwrap();
        assert_eq!(machine.cartridge_eeprom_bytes(), None);
        assert_eq!(machine.cartridge_sram(), Some(&[0x42; SRAM_BYTES]));
    }

    bytes[0x3f] = 0x30;
    let cartridge = CartridgeImage::from_bytes(bytes).unwrap();
    let eeprom =
        Machine::load_cartridge_test_program_with_eeprom_16k(cartridge, ENTRY, [0x83; 2048])
            .unwrap();
    assert!(eeprom.cartridge_sram().is_none());
    assert_eq!(eeprom.cartridge_eeprom_bytes(), Some(&[0x83; 2048][..]));
}

#[test]
fn pi_round_trip_exposes_sram_on_each_deadline_and_replays_across_restart() {
    let mut program = WRITE.to_vec();
    program.push(0x8e02_0010); // lw v0, PI_STATUS, observes busy early
    program.resize(COMPLETE as usize, 0);
    program.extend([
        0x8e03_0010, // lw v1, PI_STATUS, completion
        0x3c12_a430, // lui s2, $a430
        0x8e4a_0008, // lw t2, MI_INTR, PI asserted
        0x8e04_0000, // lw a0, PI_DRAM_ADDR
        0x8e05_0004, // lw a1, PI_CART_ADDR
        0x8e06_0008, // lw a2, PI_RD_LEN
        0x3408_0002, // ori t0, zero, 2
        0xae08_0010, // sw t0, PI_STATUS, acknowledge
        0x8e07_0010, // lw a3, PI_STATUS, interrupt cleared
        0x8e4b_0008, // lw t3, MI_INTR, PI acknowledged
        0x3408_0700, // ori t0, zero, $700
        0xae08_0000, // sw t0, PI_DRAM_ADDR
        0xae11_0004, // sw s1, PI_CART_ADDR
        0x3408_0087, // ori t0, zero, 135
        0xae08_000c, // sw t0, PI_WR_LEN (cartridge to RDRAM)
    ]);
    const READ_REQUEST: u64 = COMPLETE + 15;
    const READ_COMPLETE: u64 = READ_REQUEST - 1 + 570;
    program.resize(READ_COMPLETE as usize, 0);
    program.push(0x8e09_0010); // lw t1, PI_STATUS
    let initial = [0xc5; LENGTH];
    let payload: [u8; LENGTH] = std::array::from_fn(|i| (i as u8).wrapping_mul(73) ^ 0x4a);
    let mut machine = load_sram(&program, 0xc5);
    fill_input(&mut machine, &payload);
    run(&mut machine, REQUEST + 1);
    assert_eq!(machine.observe_cpu().register(2), Some(1));
    assert!(machine.cartridge_sram_write_pending());
    assert!(!machine.cartridge_save_busy());
    let window = SRAM_OFFSET..SRAM_OFFSET + LENGTH;
    run(&mut machine, FIRST_VISIBLE - (REQUEST + 1) - 1);
    assert_eq!(machine.cartridge_sram().unwrap()[window.clone()], initial);
    run(&mut machine, 1);
    let sram = machine.cartridge_sram().unwrap();
    assert_eq!(sram[SRAM_OFFSET - 1], 0xc5);
    assert_eq!(sram[SRAM_OFFSET..SRAM_OFFSET + 128], payload[..128]);
    assert_eq!(
        sram[SRAM_OFFSET + 128..],
        [0xc5; SRAM_BYTES - SRAM_OFFSET - 128]
    );
    let pending = machine.snapshot();
    let before = machine.state_digest();
    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&pending);
    assert_eq!(replay.state_digest(), before);
    for candidate in [&mut machine, &mut replay] {
        // A resumed request must never fetch or publish the first buffer again.
        candidate
            .record_test_write(PhysicalAddress(INPUT), payload[0] ^ 0xff)
            .unwrap();
        run(candidate, COMPLETE - FIRST_VISIBLE - 1);
        assert_eq!(candidate.cartridge_sram().unwrap()[SRAM_OFFSET + 128], 0xc5);
        assert!(candidate.cartridge_sram_write_pending());
        run(candidate, 1);
        assert!(!candidate.cartridge_sram_write_pending());
        run(candidate, READ_REQUEST - COMPLETE);
        // Now busy with a transfer in the opposite direction.
        assert!(!candidate.cartridge_sram_write_pending());
        let cpu = candidate.observe_cpu();
        assert_eq!(cpu.register(3), Some(8)); // PI completion
        assert_eq!(cpu.register(4), Some(u64::from(INPUT + LENGTH as u32)));
        assert_eq!(cpu.register(5), Some(0x0800_0188));
        assert_eq!(cpu.register(6), Some(0x7f));
        assert_eq!(cpu.register(7), Some(0)); // acknowledged
        assert_eq!(cpu.register(10), Some(0x10)); // MI PI source
        assert_eq!(cpu.register(11), Some(0));
        assert_eq!(candidate.cartridge_sram().unwrap()[window.clone()], payload);

        run(candidate, READ_COMPLETE - READ_REQUEST - 1);
        let before_last = candidate
            .observe_bytes(PhysicalAddress(OUTPUT), LENGTH)
            .unwrap();
        assert_eq!(before_last[..128], payload[..128]);
        assert_eq!(before_last[128..], [0; 8]);
        run(candidate, 2);
        assert_eq!(
            candidate.observe_bytes(PhysicalAddress(OUTPUT), LENGTH),
            Some(&payload[..])
        );
        assert_eq!(candidate.observe_cpu().register(9), Some(8));
    }
    assert_eq!(machine.state_digest(), replay.state_digest());

    let saved = Box::new(*machine.cartridge_sram().unwrap());
    let mut reader = WRITE.to_vec();
    reader[11] = 0x3408_0700; // use OUTPUT as PI_DRAM_ADDR
    reader[15] = 0xae08_000c; // PI_WR_LEN reads cartridge data into RDRAM
    reader.resize(COMPLETE as usize, 0);
    let mut restarted =
        Machine::load_cartridge_test_program_with_sram(image(&reader), ENTRY, saved).unwrap();
    run(&mut restarted, COMPLETE);
    assert_eq!(
        restarted.observe_bytes(PhysicalAddress(OUTPUT), LENGTH),
        Some(&payload[..])
    );
}

#[test]
fn pi_cancel_keeps_visible_sram_and_discarded_cache_data_stays_private() {
    let cache_store = [
        0x3c0c_7006, // lui t4, $7006
        0x358c_e463, // ori t4, t4, $e463
        0x408c_8000, // mtc0 t4, Config (cached KSEG0)
        0x3c0d_8000, // lui t5, $8000
        0x340e_1234, // ori t6, zero, $1234
        0xadae_0500, // sw t6, $500(t5) remains dirty in cache
    ];
    let prefix = cache_store.len() as u64;
    let mut program = cache_store.to_vec();
    program.extend(WRITE);
    program.resize((prefix + FIRST_VISIBLE) as usize, 0);
    program.extend([
        0x3408_0001, // ori t0, zero, 1
        0xae08_0010, // sw t0, PI_STATUS, cancel
    ]);
    program.resize((prefix + COMPLETE) as usize, 0);
    program.push(0x8e02_0010); // lw v0, PI_STATUS
    let mut machine = load_sram(&program, 0x55);
    fill_input(&mut machine, &[0xa1; LENGTH]);
    run(&mut machine, prefix + FIRST_VISIBLE);
    assert!(machine.cartridge_sram_write_pending());
    run(&mut machine, 2); // PI reset cancels the tail
    assert!(!machine.cartridge_sram_write_pending());
    run(&mut machine, COMPLETE - FIRST_VISIBLE - 1);
    assert_eq!(machine.observe_cpu().register(2), Some(0));
    assert_eq!(
        machine.observe_word(PhysicalAddress(INPUT)),
        Some(0xa1a1_a1a1)
    );
    let sram = machine.cartridge_sram().unwrap();
    assert_eq!(sram[SRAM_OFFSET..SRAM_OFFSET + 128], [0xa1; 128]);
    assert_eq!(sram[SRAM_OFFSET + 128..SRAM_OFFSET + LENGTH], [0x55; 8]);
}

#[test]
fn pi_sram_rejects_unqualified_requests_without_starting_dma() {
    for (dram, cart, count, pgs) in [
        (0x500, 0x100, 134, 5),
        // 64 KiB pages: no address strobe where the request crosses the end
        // of the chip, so the bus there is unmodeled.
        (0x500, 0x7f80, 135, 0xe),
    ] {
        let mut words = WRITE;
        words[7] = 0x3408_0000 | pgs;
        words[2] = 0x3631_0000 | cart;
        words[11] = 0x3408_0000 | dram;
        words[14] = 0x3408_0000 | count;
        let mut machine = load_sram(&words, 0xe7);
        run(&mut machine, REQUEST - 1);
        let before = machine.state_digest();
        assert_eq!(
            request(&mut machine, 1),
            RunReport {
                exit: ExecutionExit::UnsupportedAddress {
                    address: VirtualAddress(0xffff_ffff_a460_0008),
                    access: Access::Store,
                },
                retired: 0,
            }
        );
        assert_eq!(machine.state_digest(), before);
    }
}

/// One 32 KiB SRAM whose byte `i` is the low byte of `i * 7 + i / 256`, so
/// no two nearby 32-byte runs repeat.
fn patterned_sram() -> Box<[u8; SRAM_BYTES]> {
    Box::new(std::array::from_fn(|i| (i * 7 + i / 256) as u8))
}

/// Set Domain 2 to LAT 0, PWD 0, PGS `pgs`, RLS 0, then start a
/// cartridge-to-RDRAM transfer of `length` bytes from `cart` to `dram`, and
/// idle.
fn sram_to_rdram(pgs: u32, cart: u32, dram: u32, length: u32) -> Vec<u32> {
    vec![
        0x3c10_a460,                // lui s0, $a460
        0xae00_0024,                // sw zero, PI_BSD_DOM2_LAT
        0xae00_0028,                // sw zero, PI_BSD_DOM2_PWD
        0x3408_0000 | pgs,          // ori t0, zero, pgs
        0xae08_002c,                // sw t0, PI_BSD_DOM2_PGS
        0xae00_0030,                // sw zero, PI_BSD_DOM2_RLS
        0x3c08_0000 | (dram >> 16), // lui t0, dram
        0x3508_0000 | (dram & 0xffff),
        0xae08_0000,                // sw t0, PI_DRAM_ADDR
        0x3c11_0000 | (cart >> 16), // lui s1, cart
        0x3631_0000 | (cart & 0xffff),
        0xae11_0004, // sw s1, PI_CART_ADDR
        0x3c08_0000 | ((length - 1) >> 16),
        0x3508_0000 | ((length - 1) & 0xffff),
        0xae08_000c, // sw t0, PI_WR_LEN (cartridge to RDRAM)
        0x1000_ffff, // idle: beq zero, zero, idle
        0,
    ]
}

#[test]
fn single_sram_continues_at_its_start_where_a_page_strobe_crosses_its_end() {
    // The shape a retail game issues after loading its save: all 32 KiB from
    // 32 bytes into the chip, with libultra's SRAM page size (PGS 13, 32 KiB
    // pages), so the PI strobes 08008000 for the last 32 bytes. Following the
    // pinned ares RAM device (offset & mask at each page strobe), that alias
    // answers with the chip's first bytes; hardware is unprobed.
    const DRAM: u32 = 0x0010_0000;
    let sram = patterned_sram();
    let mut expected = sram[0x20..].to_vec();
    expected.extend_from_slice(&sram[..0x20]);
    for pgs in [13, 5] {
        let program = sram_to_rdram(pgs, 0x0800_0020, DRAM, 0x8000);
        let mut machine =
            Machine::load_cartridge_test_program_with_sram(image(&program), ENTRY, sram.clone())
                .unwrap();
        run(&mut machine, 400_000);
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(DRAM), 0x8000),
            Some(expected.as_slice()),
            "PGS {pgs}"
        );
        assert_eq!(machine.cartridge_sram(), Some(&*sram));
    }
}

#[test]
fn single_sram_answers_at_its_aliases_in_the_save_window() {
    // An access beyond the 32 KiB chip selects the aliased byte, for DMA and
    // for a CPU word read through the idle PI.
    const DRAM: u32 = 0x0010_0000;
    let sram = patterned_sram();
    let alias = 0x0f00_0000 + 0x18_8000 + 0x40; // offset 0x40 in the chip
    let mut program = sram_to_rdram(13, alias, DRAM, 64);
    program.truncate(program.len() - 2);
    program.extend([
        0x3c08_a460, // lui t0, PI
        0x8d09_0010, // poll PI_STATUS.DMA_BUSY
        0x3129_0001,
        0x1520_fffd,
        0,
        0x3c09_0000 | ((alias | 0xa000_0000) >> 16),
        0x3529_0000 | ((alias & 0xffff) + 8),
        0x8d32_0000, // lw s2, the alias of offset 0x48
        0x1000_ffff, // idle
        0,
    ]);
    let mut machine =
        Machine::load_cartridge_test_program_with_sram(image(&program), ENTRY, sram.clone())
            .unwrap();
    run(&mut machine, 20_000);
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(DRAM), 64),
        Some(&sram[0x40..0x80])
    );
    let word = u32::from_be_bytes(sram[0x48..0x4c].try_into().unwrap());
    assert_eq!(
        machine.observe_cpu().register(18),
        Some(i64::from(word as i32) as u64)
    );
}

#[test]
fn single_sram_writes_continue_at_its_start_where_a_page_strobe_crosses_its_end() {
    // RDRAM to SRAM, 136 bytes from the last 64 of the chip, with 128-byte
    // pages: the first 128-byte buffer itself wraps, and the last 72 bytes
    // reach the chip's first 72.
    let mut program = WRITE.to_vec();
    program[2] = 0x3631_7fc0; // ori s1, s1, $7fc0
    program.extend([0x1000_ffff, 0]); // idle
    let mut machine = load_sram(&program, 0xe7);
    let payload: [u8; LENGTH] = std::array::from_fn(|i| (0x40 + i) as u8);
    fill_input(&mut machine, &payload);
    run(&mut machine, 2_000);
    let sram = machine.cartridge_sram().unwrap();
    assert_eq!(&sram[0x7fc0..], &payload[..64]);
    assert_eq!(&sram[..72], &payload[64..]);
    assert!(sram[72..0x7fc0].iter().all(|&byte| byte == 0xe7));
}

#[test]
fn single_sram_requests_past_the_save_window_are_refused() {
    // An alias near the top of Domain 2 Address 2 whose request would leave
    // the window, and a PIO word that would cross the end of the chip.
    let dma = sram_to_rdram(13, 0x0fff_ffe0, 0x0010_0000, 0x40);
    let mut machine = load_sram(&dma, 0xe7);
    run(&mut machine, 14);
    let before = machine.state_digest();
    assert_eq!(
        request(&mut machine, 1),
        RunReport {
            exit: ExecutionExit::UnsupportedAddress {
                address: VirtualAddress(0xffff_ffff_a460_000c),
                access: Access::Store,
            },
            retired: 0,
        }
    );
    assert_eq!(machine.state_digest(), before);

    let pio = [
        0x3c09_a800, // lui t1, $a800 (uncached 08000000)
        0x3529_fffe, // ori t1, t1, $fffe: an alias of the chip's last halfword
        0x9532_0000, // lhu s2, 0(t1): its PI word's second halfword passes the end
    ];
    let mut machine = load_sram(&pio, 0xe7);
    run(&mut machine, 2);
    let before = machine.state_digest();
    let report = request(&mut machine, 1);
    assert_eq!(report.retired, 0);
    assert!(
        matches!(
            report.exit,
            ExecutionExit::UnsupportedAddress {
                access: Access::Load,
                ..
            }
        ),
        "{report:?}"
    );
    assert_eq!(machine.state_digest(), before);
}

#[test]
fn sram_reads_to_unaligned_rdram_mask_bytes_like_rom_reads() {
    // The PI's RDRAM buffer handling does not depend on the domain (pinned
    // ares `PI::dmaWrite`), and the rasky n64_pi_dma_test captures qualify
    // it for ROM reads. Spans below are worked from that loop by hand: a
    // first buffer shorter than 123 - misalignment bytes publishes
    // `length - misalignment` bytes, a longer one drops its last
    // `misalignment` bytes, and each next buffer starts at the next
    // eight-byte RDRAM address and the next unread SRAM byte. Each span is
    // (RDRAM offset, SRAM offset, bytes); other bytes keep their 0xaa.
    const WINDOW: usize = 0x110;
    let sram = patterned_sram();
    for (cart, dram, length, next_dram, next_cart, readback, spans) in [
        // The retail shape from #453: 16 bytes to RDRAM low bits 0b100.
        (
            0x0800_05f0,
            0x0010_0004,
            16,
            0x0010_0010u32,
            0x0800_0600u32,
            0x7f,
            &[(0, 0x5f0, 12)][..],
        ),
        // A buffer of 8 bytes or less reads back 0x7f - misalignment.
        (
            0x0800_05f0,
            0x0010_0004,
            8,
            0x0010_0008,
            0x0800_05f8,
            0x7b,
            &[(0, 0x5f0, 4)][..],
        ),
        // Three buffers: 124 bytes fetched with 4 dropped, then 128 and 4.
        (
            0x0800_0100,
            0x0010_0004,
            0x100,
            0x0010_0108,
            0x0800_0200,
            0x7f,
            &[(0, 0x100, 120), (0x7c, 0x17c, 132)][..],
        ),
        // Across the chip's end (PGS 13): 12 of the 16 bytes from 0x7ff8
        // land, continuing at the chip's start.
        (
            0x0800_7ff8,
            0x0010_0004,
            16,
            0x0010_0010,
            0x0800_8008,
            0x7f,
            &[(0, 0x7ff8, 8), (8, 0, 4)][..],
        ),
    ] {
        let mut program = sram_to_rdram(13, cart, dram, length);
        program.truncate(program.len() - 2);
        program.extend([
            0x8e09_0010, // poll PI_STATUS.DMA_BUSY
            0x3129_0001,
            0x1520_fffd,
            0,
            0x8e12_0000, // lw s2, PI_DRAM_ADDR
            0x8e13_0004, // lw s3, PI_CART_ADDR
            0x8e14_000c, // lw s4, PI_WR_LEN
            0x1000_ffff, // idle
            0,
        ]);
        let mut machine =
            Machine::load_cartridge_test_program_with_sram(image(&program), ENTRY, sram.clone())
                .unwrap();
        for offset in 0..WINDOW as u32 {
            machine
                .record_test_write(PhysicalAddress(dram + offset), 0xaa)
                .unwrap();
        }
        run(&mut machine, 20_000);
        let mut expected = [0xaa; WINDOW];
        for &(offset, source, bytes) in spans {
            expected[offset..offset + bytes].copy_from_slice(&sram[source..source + bytes]);
        }
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(dram), WINDOW),
            Some(expected.as_slice()),
            "{length} bytes from {cart:#x}"
        );
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(18), Some(u64::from(next_dram)));
        assert_eq!(cpu.register(19), Some(u64::from(next_cart)));
        assert_eq!(cpu.register(20), Some(readback));
        assert_eq!(machine.cartridge_sram(), Some(&*sram));
    }
}

#[test]
fn sram_writes_read_unaligned_rdram_linearly() {
    // Following the pinned ares `PI::dmaRead`, each halfword comes from the
    // next RDRAM address, as for the FlashRAM page a retail game sends from
    // RDRAM low bits 0b100. No hardware capture covers this direction. The
    // 0x7fc start splits the first buffer at an RDRAM row boundary.
    for dram in [0x0010_0004, 0x0010_07fc, 0x0010_0002] {
        let mut program = sram_to_rdram(13, 0x0800_0100, dram, 136);
        program[14] = 0xae08_0008; // sw t0, PI_RD_LEN (RDRAM to cartridge)
        let mut machine = Machine::load_cartridge_test_program_with_sram(
            image(&program),
            ENTRY,
            Box::new([0xe7; SRAM_BYTES]),
        )
        .unwrap();
        let payload: [u8; 136] = std::array::from_fn(|i| (0x40 + i) as u8);
        for (index, byte) in payload.into_iter().enumerate() {
            machine
                .record_test_write(PhysicalAddress(dram + index as u32), byte)
                .unwrap();
        }
        run(&mut machine, 2_000);
        let sram = machine.cartridge_sram().unwrap();
        assert_eq!(&sram[0x100..0x188], &payload, "from {dram:#x}");
        assert!(sram[..0x100].iter().all(|&byte| byte == 0xe7));
        assert!(sram[0x188..].iter().all(|&byte| byte == 0xe7));
    }
}

#[test]
fn odd_sram_transfers_stay_refused() {
    // Save transfers keep even lengths in both directions.
    for (dram, length, register) in [(0x0010_0004, 15, 0x08), (0x0010_0004, 15, 0x0c)] {
        let mut program = sram_to_rdram(13, 0x0800_0000, dram, length);
        program[14] = 0xae08_0000 | register;
        let mut machine = Machine::load_cartridge_test_program_with_sram(
            image(&program),
            ENTRY,
            patterned_sram(),
        )
        .unwrap();
        let report = request(&mut machine, 14);
        assert_eq!(report.retired, 14);
        let before = machine.state_digest();
        assert_eq!(
            request(&mut machine, 1),
            RunReport {
                exit: ExecutionExit::UnsupportedAddress {
                    address: VirtualAddress(0xffff_ffff_a460_0000 | u64::from(register)),
                    access: Access::Store,
                },
                retired: 0,
            }
        );
        assert_eq!(machine.state_digest(), before);
    }
}

#[test]
fn linear_sram_probe_outside_the_chip_uses_the_pi_latch_without_aliasing() {
    // SummerCart64's linear decoder selects neither port for high word
    // 0804. Compare the same low offset in the selected 0800 window.
    let cartridge = CartridgeImage::from_bytes(declared_sram_rom(&JUMP_TO_RDRAM, 0x60)).unwrap();
    let mut machine = Machine::load_cartridge_test_program(cartridge, ENTRY).unwrap();
    let program = [
        0x3c08_a800, // t0 = SRAM
        0x3c09_a460, // t1 = PI
        0x3c0a_a804, // t2 = unselected
        0x340b_1234,
        0xad4b_0020, // key
        0xad00_0020, // cannot reach the chip while busy
        0x9d02_0020, // lwu v0, early read consumes the key
        0x9d03_0020, // lwu v1, erased SRAM
        0x9d44_002c, // lwu a0, idle version read
        0x8d25_0004, // PI_CART_ADDR
        0xad0b_0020, // write to actual SRAM
        0x9d46_002c, // reading the hole consumes that store
        0x9d07_0020, // key committed at original address
    ];
    start_rdram_program(&mut machine, &program);
    run(&mut machine, 5);
    assert!(!machine.cartridge_sram_write_pending()); // unselected word
    run(&mut machine, program.len() as u64 - 5);
    let cpu = machine.observe_cpu();
    for (reg, expected) in [
        (2, 0x1234),
        (3, 0xffff_ffff),
        (4, 0x002c_002c),
        (5, 0x0804_0030),
        (6, 0x1234),
        (7, 0x1234),
    ] {
        assert_eq!(cpu.register(reg), Some(expected), "r{reg}");
    }
    let mut expected = vec![0xff; 128 * 1024];
    expected[32..36].copy_from_slice(&[0, 0, 0x12, 0x34]);
    assert_eq!(machine.cartridge_sram_bytes().unwrap(), expected);
}

#[test]
fn a_pending_unselected_write_cannot_cover_a_partial_linear_sram_word() {
    let cartridge = CartridgeImage::from_bytes(declared_sram_rom(&JUMP_TO_RDRAM, 0x60)).unwrap();
    let mut machine = Machine::load_cartridge_test_program(cartridge, ENTRY).unwrap();
    start_rdram_program(
        &mut machine,
        &[
            0x3c08_a802,
            0xad00_0020, // PI owns a store past the chip
            0x9502_fffe, // lhu, second bus halfword outside SRAM
        ],
    );
    run(&mut machine, 2);
    let before = machine.state_digest();
    assert_eq!(
        request(&mut machine, 1),
        RunReport {
            exit: ExecutionExit::UnsupportedAddress {
                address: VirtualAddress(0xffff_ffff_a801_fffe),
                access: Access::Load,
            },
            retired: 0,
        }
    );
    assert_eq!(machine.state_digest(), before);
}
