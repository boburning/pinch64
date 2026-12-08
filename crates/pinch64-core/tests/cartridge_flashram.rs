// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    Access, CartridgeImage, ExecutionExit, Machine, PhysicalAddress, RunReport, RunRequest,
    VirtualAddress,
};

const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_b000_1000);
const SAVE_BYTES: usize = 128 * 1024;
const FLASH: u32 = 0x0800_0000;
const PI_WRITE_LENGTH: u32 = 0x0c; // cartridge to RDRAM
const PI_READ_LENGTH: u32 = 0x08; // RDRAM to cartridge

fn image(words: &[u32]) -> CartridgeImage {
    let mut bytes = vec![0; 0x1000 + words.len() * 4];
    bytes[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    for (chunk, word) in bytes[0x1000..].as_chunks_mut::<4>().0.iter_mut().zip(words) {
        *chunk = word.to_be_bytes();
    }
    CartridgeImage::from_bytes(bytes).unwrap()
}

fn load(program: &[u32], contents: Box<[u8; SAVE_BYTES]>) -> Machine {
    Machine::load_cartridge_test_program_with_flashram(image(program), ENTRY, contents).unwrap()
}

fn run(machine: &mut Machine, retired: u64) {
    assert_eq!(
        machine.run(RunRequest {
            stop_at: None,
            instruction_budget: retired,
            event_at: None,
        }),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired,
        }
    );
}

fn load_t3(program: &mut Vec<u32>, value: u32) {
    program.extend([
        0x3c0b_0000 | (value >> 16),    // lui t3, upper
        0x356b_0000 | (value & 0xffff), // ori t3, t3, lower
    ]);
}

fn setup() -> Vec<u32> {
    // N64brew Flash rev 5773, PI Domain 2 timing for the save device.
    let mut program = vec![
        0x3c08_a800, // lui t0, $a800 (FlashRAM)
        0x3c09_a801, // lui t1, $a801 (command register)
        0x3c0a_a460, // lui t2, $a460 (PI)
    ];
    for (offset, value) in [(0x24, 5), (0x28, 12), (0x2c, 15), (0x30, 2)] {
        program.extend([
            0x340b_0000 | value,  // ori t3, zero, domain value
            0xad4b_0000 | offset, // sw t3, domain register
        ]);
    }
    program
}

fn command(program: &mut Vec<u32>, value: u32) {
    load_t3(program, value);
    program.push(0xad2b_0000); // sw t3, CIR(t1)
}

fn start_dma(program: &mut Vec<u32>, dram: u32, cart: u32, length: u32, port: u32) {
    load_t3(program, dram);
    program.push(0xad4b_0000); // sw t3, PI_DRAM_ADDR(t2)
    load_t3(program, cart);
    program.push(0xad4b_0004); // sw t3, PI_CART_ADDR(t2)
    load_t3(program, length - 1);
    program.push(0xad4b_0000 | port);
}

#[test]
fn flash_identification_and_byte_addressed_array_are_visible_through_pi() {
    let mut program = setup();
    command(&mut program, 0xe100_0000); // Silicon ID mode
    program.push(0x8d02_0000); // lw v0, FlashRAM
    start_dma(&mut program, 0x200, FLASH, 8, PI_WRITE_LENGTH);
    // One 20-clock address phase and four 16-clock halfwords, then the
    // CPU/RCP ratio of 3:2 gives a deadline 126 retirements from issue.
    program.resize(program.len() + 125, 0);
    program.push(0x8d43_0010); // lw v1, PI_STATUS
    command(&mut program, 0xf000_0000); // Read Array mode
    program.extend([
        0x3c04_a802, // lui a0, $a802 (upper adjusted for signed displacement)
        0x8c85_8000, // lw a1, $a8018000
    ]);
    start_dma(&mut program, 0x208, FLASH + 0x18000, 8, PI_WRITE_LENGTH);
    program.resize(program.len() + 125, 0);

    let mut contents = Box::new([0xff; SAVE_BYTES]);
    let data = [0x91, 0xa2, 0xb3, 0xc4, 0xd5, 0xe6, 0xf7, 0x08];
    contents[0x18000..0x18008].copy_from_slice(&data);
    let mut machine = load(&program, contents);
    run(&mut machine, program.len() as u64);
    assert_eq!(machine.observe_cpu().register(2), Some(0x1111_8001));
    assert_eq!(machine.observe_cpu().register(3), Some(8));
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(0x200), 8),
        Some(&[0x11, 0x11, 0x80, 1, 0, 0x32, 0, 0xf1][..])
    );
    assert_eq!(
        machine.observe_cpu().register(5),
        Some(0xffff_ffff_91a2_b3c4)
    );
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(0x208), 8),
        Some(data.as_slice())
    );
}

#[test]
fn flash_programmed_io_supplies_the_next_pi_dma_source() {
    let mut program = setup();
    command(&mut program, 0xf000_0000); // Read Array mode
    program.extend([
        0x8d50_0004, // lw s0, PI_CART_ADDR after a write to CIR
        0x9d02_0000, // lwu v0, first FlashRAM array word
        0x8d51_0004, // lw s1, PI_CART_ADDR after the array word
    ]);
    let after_pio = program.len() as u64;

    load_t3(&mut program, 0x200);
    program.push(0xad4b_0000); // PI_DRAM_ADDR
    load_t3(&mut program, 3);
    program.push(0xad4b_000c); // PI_WR_LEN, without rewriting PI_CART_ADDR
    // One address phase and two halfwords complete after 78 retirements.
    program.resize(program.len() + 77, 0);
    program.push(0x8d52_0004); // lw s2, PI_CART_ADDR after DMA
    let before_rejected_write = program.len() as u64;
    program.push(0xad00_0000); // array writes are unsupported outside the command port

    let mut contents = Box::new([0xff; SAVE_BYTES]);
    contents[..8].copy_from_slice(&[0x12, 0x34, 0x56, 0x78, 0x90, 0xab, 0xcd, 0xef]);
    let mut machine = load(&program, contents);
    run(&mut machine, after_pio);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(16), Some(0x0801_0004));
    assert_eq!(cpu.register(2), Some(0x1234_5678));
    assert_eq!(cpu.register(17), Some(0x0800_0004));
    let snapshot = machine.snapshot();
    let mut digest = None;
    for _ in 0..2 {
        machine.restore(&snapshot);
        run(&mut machine, before_rejected_write - after_pio);
        assert_eq!(machine.observe_cpu().register(18), Some(0x0800_0008));
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(0x200), 4),
            Some(&[0x90, 0xab, 0xcd, 0xef][..])
        );
        let end = machine.state_digest();
        assert_eq!(
            machine.run(RunRequest {
                stop_at: None,
                instruction_budget: 1,
                event_at: None,
            }),
            RunReport {
                exit: ExecutionExit::UnsupportedAddress {
                    address: VirtualAddress(0xffff_ffff_a800_0000),
                    access: Access::Store,
                },
                retired: 0,
            }
        );
        assert_eq!(machine.state_digest(), end);
        assert_eq!(*digest.get_or_insert(end), end);
    }
}

#[test]
fn flash_page_dma_precedes_programming_and_status_survives_restore() {
    let mut program = setup();
    command(&mut program, 0xb400_0000); // Load Byte Page mode
    start_dma(&mut program, 0x300, FLASH, 128, PI_READ_LENGTH);
    // One address and 64 halfwords at the programmed timing gives 1,566 CPU ticks.
    program.resize(program.len() + 1565, 0);
    command(&mut program, 0xa500_0123); // Program page $123
    let started = program.len() as u64;
    program.push(0x8d02_0000); // lw v0, busy status after issuing Program
    // Nominal upper bound of 300 µs at 93.75 MHz is 28,125 CPU ticks.
    program.resize(started as usize + 28_124, 0);
    program.push(0x8d03_0000); // lw v1, completed status
    program.push(0xad00_0000); // sw zero, clear success flags
    program.push(0x8d04_0000); // lw a0, ready status
    command(&mut program, 0xf000_0000);
    start_dma(&mut program, 0x200, FLASH + 0x9180, 8, PI_WRITE_LENGTH);
    program.resize(program.len() + 125, 0);

    let mut machine = load(&program, Box::new([0xff; SAVE_BYTES]));
    let pattern = [0x81, 0x43, 0x25, 0x67, 0x89, 0xab, 0xcd, 0xef];
    for (index, byte) in pattern.into_iter().enumerate() {
        machine
            .record_test_write(PhysicalAddress(0x300 + index as u32), byte)
            .unwrap();
    }
    run(&mut machine, started);
    let pending = machine.snapshot();
    let mut digest = None;
    let mut saved = None;
    for _ in 0..2 {
        let before_completion = started + 28_123;
        run(&mut machine, before_completion - started);
        assert_eq!(
            machine.cartridge_flashram().unwrap()[0x9180..0x9188],
            [0xff; 8]
        );
        run(&mut machine, 1);
        assert_eq!(
            machine.cartridge_flashram().unwrap()[0x9180..0x9188],
            pattern
        );
        run(&mut machine, program.len() as u64 - before_completion - 1);
        assert_eq!(machine.observe_cpu().register(2), Some(0x0001_0001));
        assert_eq!(machine.observe_cpu().register(3), Some(0x0084_0084));
        assert_eq!(machine.observe_cpu().register(4), Some(0x0080_0080));
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(0x200), 8),
            Some(pattern.as_slice())
        );
        let after = machine.state_digest();
        if let Some(previous) = digest.replace(after) {
            assert_eq!(previous, after);
        }
        saved = Some(Box::new(*machine.cartridge_flashram().unwrap()));
        machine.restore(&pending);
    }
    let mut restart = setup();
    start_dma(&mut restart, 0x200, FLASH + 0x9180, 8, PI_WRITE_LENGTH);
    restart.resize(restart.len() + 125, 0);
    let mut restarted = load(&restart, saved.unwrap());
    run(&mut restarted, restart.len() as u64);
    assert_eq!(
        restarted.observe_bytes(PhysicalAddress(0x200), 8),
        Some(pattern.as_slice())
    );
}

#[test]
fn flash_array_dma_with_a_wrapping_burst_stops_before_start() {
    // 128 KiB PI pages do not split this transfer at the flash's 32 KiB
    // boundary. Wrapped hardware bursts are outside this selected mode.
    let mut program = setup();
    start_dma(&mut program, 0x200, FLASH + 0x7ffc, 8, PI_WRITE_LENGTH);
    let mut machine = load(&program, Box::new([0x36; SAVE_BYTES]));
    run(&mut machine, program.len() as u64 - 1);
    let before = machine.state_digest();
    assert_eq!(
        machine.run(RunRequest {
            stop_at: None,
            instruction_budget: 1,
            event_at: None
        }),
        RunReport {
            exit: ExecutionExit::UnsupportedAddress {
                address: VirtualAddress(0xffff_ffff_a460_000c),
                access: Access::Store,
            },
            retired: 0,
        }
    );
    assert_eq!(machine.state_digest(), before);
}

fn with_save_header(bytes: &[u8], marker: [u8; 2], version: u8, unit: usize) -> CartridgeImage {
    let mut bytes = bytes.to_vec();
    bytes[0x3c..0x3e].copy_from_slice(&marker);
    bytes[0x3f] = version;
    for chunk in bytes.chunks_exact_mut(unit) {
        chunk.reverse();
    }
    CartridgeImage::from_bytes(bytes).unwrap()
}

#[test]
fn normalized_homebrew_header_selects_byte_addressed_flashram() {
    // libdragon ed64romconfig uses save nibble 5 for 1-Mibit FlashRAM.
    let mut program = setup();
    command(&mut program, 0xe100_0000);
    start_dma(&mut program, 0x200, FLASH, 8, PI_WRITE_LENGTH);
    program.resize(program.len() + 125, 0);
    let original = image(&program);
    for unit in [1, 2, 4] {
        let dump = with_save_header(original.bytes(), *b"ED", 0x52, unit);
        let mut machine = Machine::load_cartridge_test_program(dump, ENTRY).unwrap();
        assert!(
            machine
                .cartridge_flashram()
                .unwrap()
                .iter()
                .all(|&byte| byte == 0xff)
        );
        assert!(machine.cartridge_sram().is_none());
        assert!(machine.cartridge_eeprom_bytes().is_none());
        run(&mut machine, program.len() as u64);
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(0x200), 8),
            Some(&[0x11, 0x11, 0x80, 1, 0, 0x32, 0, 0xf1][..])
        );
    }
    // The high nibble only declares flash when the normalized ED marker
    // is present. Other known and unknown save codes have their own paths.
    for (marker, code) in [
        (*b"SM", 0x50),
        (*b"ED", 0x10),
        (*b"ED", 0x30),
        (*b"ED", 0x60),
    ] {
        let dump = with_save_header(original.bytes(), marker, code, 1);
        let machine = Machine::load_cartridge_test_program(dump, ENTRY).unwrap();
        assert!(machine.cartridge_flashram().is_none());
    }

    let eeprom = Machine::load_cartridge_test_program_with_eeprom(
        with_save_header(original.bytes(), *b"ED", 0x50, 2),
        ENTRY,
        [0x93; 512],
    )
    .unwrap();
    assert!(eeprom.cartridge_flashram().is_none());
    assert_eq!(eeprom.cartridge_eeprom(), Some(&[0x93; 512]));
    let sram = Machine::load_cartridge_test_program_with_sram(
        with_save_header(original.bytes(), *b"ED", 0x50, 4),
        ENTRY,
        Box::new([0x7c; 32 * 1024]),
    )
    .unwrap();
    assert!(sram.cartridge_flashram().is_none());
    assert_eq!(sram.cartridge_sram().unwrap()[0], 0x7c);
}

#[test]
fn authenticated_cold_ipl3_selects_declared_flashram_in_either_region() {
    let fixture = include_bytes!("fixtures/libdragon-ipl3-compat.z64");
    for (destination, television) in [(b'E', 1), (b'P', 0)] {
        let mut dump = *fixture;
        dump[0x3e] = destination;
        let cartridge = with_save_header(&dump, *b"ED", 0x50, 4);
        let machine = Machine::start_cartridge_ipl3(cartridge).unwrap();
        assert_eq!(
            machine.observe_cpu().pc,
            VirtualAddress(0xffff_ffff_a400_0040)
        );
        assert_eq!(machine.observe_cpu().register(20), Some(television));
        assert!(
            machine
                .cartridge_flashram()
                .unwrap()
                .iter()
                .all(|&byte| byte == 0xff)
        );
        assert!(machine.cartridge_sram().is_none());
        assert!(machine.cartridge_eeprom_bytes().is_none());
    }
}
