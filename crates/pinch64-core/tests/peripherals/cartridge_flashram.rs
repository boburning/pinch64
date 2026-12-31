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
    setup_with_pi_page_size(15)
}

fn setup_with_pi_page_size(pgs: u32) -> Vec<u32> {
    // N64brew Flash rev 5773, PI Domain 2 timing for the save device.
    let mut program = vec![
        0x3c08_a800, // lui t0, $a800 (FlashRAM)
        0x3c09_a801, // lui t1, $a801 (command register)
        0x3c0a_a460, // lui t2, $a460 (PI)
    ];
    for (offset, value) in [(0x24, 5), (0x28, 12), (0x2c, pgs), (0x30, 2)] {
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
fn narrow_flash_array_reads_use_pi_halfword_lanes_and_wrap_the_word() {
    for offset in [0x7ffcu32, 0x1_fffc] {
        let address = 0xa800_0000 | offset;
        let mut program = setup();
        program.extend([
            0x3c0c_0000 | (address >> 16),
            0x358c_0000 | (address & 0xffff),
        ]);
        let before_read = program.len() as u64;
        program.extend([
            0x9d90_0000, // lwu s0, aligned word at the end of the device's burst region
            0x9591_0000, // lhu s1, first lanes of that same word
            0x8d52_0004, // s2 = PI_CART_ADDR after the aligned load
            0x9593_0002, // lhu s3, second halfword comes from the start of the region
            0x8d54_0004, // s4 = next unwrapped PI address
            0x9195_0003, // lbu s5, low byte of the second bus halfword
            0x9196_0001, // lbu s6, low byte of the first bus halfword at the aligned word
        ]);
        let mut contents = Box::new([0x81; SAVE_BYTES]);
        let offset = offset as usize;
        contents[offset..offset + 4].copy_from_slice(&[0xa1, 0xb2, 0xc3, 0xd4]);
        let region = offset & !0x7fff;
        contents[region..region + 2].copy_from_slice(&[0x54, 0x76]);
        let mut machine = load(&program, contents);
        run(&mut machine, before_read);
        let snapshot = machine.snapshot();
        let mut digest = None;
        for _ in 0..2 {
            machine.restore(&snapshot);
            run(&mut machine, program.len() as u64 - before_read);
            let cpu = machine.observe_cpu();
            for (register, expected) in [
                (16, 0xa1b2_c3d4),
                (17, 0xa1b2),
                (18, u64::from(FLASH) + offset as u64 + 4),
                (19, 0x5476),
                (20, u64::from(FLASH) + offset as u64 + 6),
                (21, 0x76),
                (22, 0xb2),
            ] {
                assert_eq!(cpu.register(register), Some(expected), "r{register}");
            }
            let current = machine.state_digest();
            assert_eq!(*digest.get_or_insert(current), current);
        }
    }
}

#[test]
fn narrow_flash_reads_keep_the_id_and_status_words_inside_the_covered_region() {
    let mut program = setup();
    command(&mut program, 0xe100_0000); // Silicon ID
    program.extend([
        0x9510_0002, // lhu s0, low halfword of the Silicon ID prefix
        0x9111_0003, // lbu s1, low byte of the same halfword
    ]);
    command(&mut program, 0xd200_0000); // Status mode
    program.extend([
        0x9512_0002, // lhu s2, status on the low lane
        0x9113_0003, // lbu s3, READY
        0x8d54_0004, // s4 = PI_CART_ADDR
        0x350c_fffe, // the second bus halfword would leave the covered Status range
        0x9580_0000, // lhu zero, $a800fffe
    ]);
    let mut machine = load(&program, Box::new([0xff; SAVE_BYTES]));
    run(&mut machine, (program.len() - 1) as u64);
    let cpu = machine.observe_cpu();
    for (register, expected) in [
        (16, 0x8001),
        (17, 1),
        (18, 0x80),
        (19, 0x80),
        (20, 0x0800_0006),
    ] {
        assert_eq!(cpu.register(register), Some(expected), "r{register}");
    }
    let before = machine.state_digest();
    assert_eq!(
        machine.run(RunRequest {
            stop_at: None,
            instruction_budget: 1,
            event_at: None
        }),
        RunReport {
            exit: ExecutionExit::UnsupportedAddress {
                address: VirtualAddress(0xffff_ffff_a800_fffe),
                access: Access::Load,
            },
            retired: 0,
        }
    );
    assert_eq!(machine.state_digest(), before);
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
    program.push(0xad20_0004); // stores past the command register are unsupported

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
                    address: VirtualAddress(0xffff_ffff_a801_0004),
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
    let dma_started = program.len() as u64;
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
    run(&mut machine, dma_started);
    assert!(!machine.cartridge_save_busy());
    run(&mut machine, started - dma_started - 1);
    assert!(!machine.cartridge_save_busy());
    run(&mut machine, 1);
    let pending = machine.snapshot();
    let mut digest = None;
    let mut saved = None;
    for _ in 0..2 {
        assert!(machine.cartridge_save_busy());
        let before_completion = started + 28_123;
        run(&mut machine, before_completion - started);
        assert!(machine.cartridge_save_busy());
        assert_eq!(
            machine.cartridge_flashram().unwrap()[0x9180..0x9188],
            [0xff; 8]
        );
        run(&mut machine, 1);
        assert!(!machine.cartridge_save_busy());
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
fn flash_page_dma_reads_unaligned_rdram_linearly() {
    // A retail game sends its 128-byte page from RDRAM low bits 0b100.
    // Following the pinned ares `PI::dmaRead`, each halfword comes from the
    // next RDRAM address; no hardware capture covers this direction. The
    // second start leaves four bytes before an RDRAM row boundary.
    for dram in [0x7f6c, 0x7ffc, 0x7f62] {
        let mut program = setup();
        command(&mut program, 0xb400_0000); // Load Byte Page mode
        start_dma(&mut program, dram, FLASH, 128, PI_READ_LENGTH);
        program.resize(program.len() + 2_000, 0);
        program.extend([
            0x8d52_0000, // lw s2, PI_DRAM_ADDR(t2)
            0x8d53_0004, // lw s3, PI_CART_ADDR(t2)
            0x8d54_0010, // lw s4, PI_STATUS(t2)
        ]);
        command(&mut program, 0xa500_0005); // Program page 5
        program.resize(program.len() + 30_000, 0);
        let mut machine = load(&program, Box::new([0xff; SAVE_BYTES]));
        let page: [u8; 128] = std::array::from_fn(|i| (i as u8).wrapping_mul(7) ^ 0x5a);
        for (index, byte) in page.into_iter().enumerate() {
            machine
                .record_test_write(PhysicalAddress(dram + index as u32), byte)
                .unwrap();
        }
        run(&mut machine, program.len() as u64);
        assert!(!machine.cartridge_save_busy());
        let flash = machine.cartridge_flashram().unwrap();
        assert_eq!(flash[5 * 128..6 * 128], page, "from {dram:#x}");
        assert!(flash[..5 * 128].iter().all(|&byte| byte == 0xff));
        assert!(flash[6 * 128..].iter().all(|&byte| byte == 0xff));
        // Address cursors as in the pinned Mupen64Plus `dma_pi_read`:
        // RDRAM rounds up to eight bytes, and the interrupt is raised.
        let cpu = machine.observe_cpu();
        assert_eq!(
            cpu.register(18),
            Some(u64::from((dram + 128).next_multiple_of(8)))
        );
        assert_eq!(cpu.register(19), Some(u64::from(FLASH + 128)));
        assert_eq!(cpu.register(20), Some(8), "PI_STATUS interrupt only");
    }
}

#[test]
fn flash_reads_to_unaligned_rdram_mask_bytes_like_rom_reads() {
    // The PI's RDRAM buffer handling does not depend on the domain (pinned
    // ares `PI::dmaWrite`), and the rasky n64_pi_dma_test captures qualify
    // it for ROM reads. Spans are worked from that loop by hand, as (RDRAM
    // offset, source offset, bytes); other bytes keep their 0xaa. The bus
    // latch keeps the last halfword fetched, even one RDRAM never receives.
    const WINDOW: usize = 0x90;
    const ARRAY: u32 = 0xf000_0000;
    const SILICON_ID: u32 = 0xe100_0000;
    let contents: [u8; SAVE_BYTES] =
        std::array::from_fn(|i| ((i ^ (i >> 7) ^ (i >> 15)) as u8).wrapping_mul(7));
    let id = [0x11, 0x11, 0x80, 1, 0, 0x32, 0, 0xf1];
    for (mode, start, dram, length, next_dram, readback, last, spans) in [
        // The retail shape: a 128-byte page to RDRAM low bits 0b100. The
        // first buffer fetches 124 bytes and drops 4.
        (
            ARRAY,
            0x9180,
            0x0010_0004,
            128,
            0x0010_0088,
            0x7f,
            0x91fe,
            &[(0, 0x9180, 120), (0x7c, 0x91fc, 4)][..],
        ),
        // A buffer of 8 bytes or less reads back 0x7f - misalignment.
        (
            ARRAY,
            0x9180,
            0x0010_0004,
            8,
            0x0010_0008,
            0x7b,
            0x9186,
            &[(0, 0x9180, 4)][..],
        ),
        // Every fetched byte is dropped.
        (
            ARRAY,
            0x9180,
            0x0010_0004,
            2,
            0x0010_0008,
            0x7b,
            0x9180,
            &[][..],
        ),
        // An RDRAM row boundary empties the first buffer only.
        (
            ARRAY,
            0x9180,
            0x0010_07fc,
            16,
            0x0010_0810,
            0x7f,
            0x918e,
            &[(4, 0x9184, 12)][..],
        ),
        // The burst wraps to the start of its 32 KiB region (PGS 15).
        (
            ARRAY,
            0x7ff8,
            0x0010_0004,
            16,
            0x0010_0010,
            0x7f,
            6,
            &[(0, 0x7ff8, 8), (8, 0, 4)][..],
        ),
        (
            SILICON_ID,
            0,
            0x0010_0004,
            8,
            0x0010_0008,
            0x7b,
            6,
            &[(0, 0, 4)][..],
        ),
        (
            SILICON_ID,
            0,
            0x0010_07fc,
            8,
            0x0010_0808,
            0x7f,
            6,
            &[(4, 4, 4)][..],
        ),
    ] {
        let mut program = setup();
        command(&mut program, mode);
        start_dma(&mut program, dram, FLASH + start, length, PI_WRITE_LENGTH);
        program.resize(program.len() + 2_000, 0);
        program.extend([
            0x8d52_0000, // lw s2, PI_DRAM_ADDR(t2)
            0x8d53_0004, // lw s3, PI_CART_ADDR(t2)
            0x8d54_000c, // lw s4, PI_WR_LEN(t2)
            0x8d55_0010, // lw s5, PI_STATUS(t2)
            0x9d56_0034, // lwu s6, PI bus latch
        ]);
        let mut machine = load(&program, Box::new(contents));
        for offset in 0..WINDOW as u32 {
            machine
                .record_test_write(PhysicalAddress(dram + offset), 0xaa)
                .unwrap();
        }
        run(&mut machine, program.len() as u64);
        let source: &[u8] = if mode == ARRAY { &contents } else { &id };
        let mut expected = [0xaa; WINDOW];
        for &(offset, from, bytes) in spans {
            expected[offset..offset + bytes].copy_from_slice(&source[from..from + bytes]);
        }
        let shape = format!("{length} bytes from {start:#x} to {dram:#x}, mode {mode:#x}");
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(dram), WINDOW),
            Some(expected.as_slice()),
            "{shape}"
        );
        let half = u32::from(u16::from_be_bytes([source[last], source[last + 1]]));
        let cpu = machine.observe_cpu();
        for (register, value) in [
            (18, next_dram),
            (19, FLASH + start + length),
            (20, readback),
            (21, 8), // interrupt only
            (22, half << 16 | half),
        ] {
            assert_eq!(
                cpu.register(register),
                Some(u64::from(value)),
                "{shape}, r{register}"
            );
        }
        assert_eq!(machine.cartridge_flashram(), Some(&contents));
    }
}

#[test]
fn flash_erase_is_busy_from_confirmation_until_commit() {
    let mut program = setup();
    command(&mut program, 0x3c00_0000); // Chip erase setup
    let erase_setup = program.len() as u64;
    command(&mut program, 0x7800_0000); // Confirm erase
    let erase_started = program.len() as u64;
    program.extend([
        0x400c_8000, // mfc0 t4, Config
        0x398c_0001, // xori t4, t4, 1 (K0=2 to K0=3)
        0x408c_8000, // mtc0 t4, Config
        0x3c0c_8000, // lui t4, $8000
        0x0180_0008, // jr t4, enter an idle loop in cached RDRAM
        0,
    ]);

    let mut machine = load(&program, Box::new([0x36; SAVE_BYTES]));
    let idle = [0x1000_ffff_u32.to_be_bytes(), 0_u32.to_be_bytes()]; // b .; nop
    for (offset, byte) in idle.into_iter().flatten().enumerate() {
        machine
            .record_test_write(PhysicalAddress(offset as u32), byte)
            .unwrap();
    }
    run(&mut machine, erase_setup);
    assert!(!machine.cartridge_save_busy());
    run(&mut machine, erase_started - erase_setup);
    assert!(machine.cartridge_save_busy());

    // Nominal upper bound of 300 ms at 93.75 MHz from the confirm store.
    run(&mut machine, 28_125_000 - 2);
    assert!(machine.cartridge_save_busy());
    assert_eq!(machine.cartridge_flashram().unwrap()[0], 0x36);
    run(&mut machine, 1);
    assert!(!machine.cartridge_save_busy());
    assert!(
        machine
            .cartridge_flashram()
            .unwrap()
            .iter()
            .all(|&b| b == 0xff)
    );
}

#[test]
fn flash_array_dma_wrap_survives_rdram_buffer_commit_and_restore() {
    // N64brew Flash rev 5773, Read Array Mode and PI Configuration. With
    // 64 or 128 KiB PI pages, this burst wraps to the start of the first
    // 32 KiB flash region and continues through two RDRAM buffers.
    let prefix = [0x12, 0x34, 0x56, 0x78];
    let tail = [0x81, 0x92, 0xa3, 0xb4, 0xc5, 0xd6, 0xe7, 0xf8];
    let mut expected = [0x5a; 136];
    expected[..4].copy_from_slice(&prefix);
    expected[128..].copy_from_slice(&tail);
    for pgs in [14, 15] {
        let mut program = setup_with_pi_page_size(pgs);
        start_dma(&mut program, 0x200, FLASH + 0x7ffc, 136, PI_WRITE_LENGTH);
        let started = program.len() as u64;
        // One 20-clock address strobe and 64 or 68 16-clock halfwords,
        // respectively, give deadlines of 1,566 and 1,662 CPU ticks.
        let before_first = started + 1564;
        let before_completion = started + 1660;
        program.resize(before_first as usize + 1, 0);
        program.push(0x8d50_0010); // lw s0, PI_STATUS after first commit
        program.resize(before_completion as usize + 1, 0);
        program.extend([
            0x8d51_0010, // lw s1, PI_STATUS after completion
            0x8d52_0004, // lw s2, PI_CART_ADDR
            0x8d53_0000, // lw s3, PI_DRAM_ADDR
            0x3c0c_a430, // lui t4, $a430 (MI)
            0x8d94_0008, // lw s4, MI_INTR(t4)
        ]);

        let mut contents = Box::new([0xff; SAVE_BYTES]);
        contents[0x7ffc..0x8000].copy_from_slice(&prefix);
        contents[..124].fill(0x5a);
        contents[124..132].copy_from_slice(&tail);
        let mut machine = load(&program, contents);
        let destination = PhysicalAddress(0x200);
        run(&mut machine, before_first);
        assert_eq!(machine.observe_bytes(destination, 136), Some(&[0; 136][..]));
        run(&mut machine, 1);
        let mut partial = [0; 136];
        partial[..128].copy_from_slice(&expected[..128]);
        assert_eq!(machine.observe_bytes(destination, 136), Some(&partial[..]));
        run(&mut machine, 1);
        assert_eq!(machine.observe_cpu().register(16), Some(1));

        let mut restored = Machine::new(VirtualAddress(0));
        restored.restore(&machine.snapshot());
        for candidate in [&mut machine, &mut restored] {
            run(candidate, before_completion - before_first - 2);
            assert_eq!(
                candidate.observe_bytes(destination, 136),
                Some(&partial[..])
            );
            run(candidate, 1);
            assert_eq!(
                candidate.observe_bytes(destination, 136),
                Some(&expected[..])
            );
            run(candidate, program.len() as u64 - before_completion - 1);
            let cpu = candidate.observe_cpu();
            for (register, value) in [(17, 8), (18, 0x0800_8084), (19, 0x288), (20, 0x10)] {
                assert_eq!(
                    cpu.register(register),
                    Some(value),
                    "PGS {pgs}, r{register}"
                );
            }
        }
        assert_eq!(machine.state_digest(), restored.state_digest());
    }
}

#[test]
fn flash_array_dma_relatches_at_the_configured_pi_page_boundary() {
    let prefix = [0x12, 0x34, 0x56, 0x78];
    let second_region = [0x21, 0x43, 0x65, 0x87];
    let third_region = [0x98, 0xba, 0xdc, 0xfe];
    // PGS 13 strobes a new address at 32 KiB and PGS 14 at 64 KiB.
    // PGS 15 keeps the burst open at 64 KiB, wrapping into the second region.
    for (pgs, start, suffix, ticks) in [
        (13, 0x7ffc, second_region, 156),
        (14, 0xfffc, third_region, 156),
        (15, 0xfffc, second_region, 126),
    ] {
        let mut program = setup_with_pi_page_size(pgs);
        start_dma(&mut program, 0x200, FLASH + start, 8, PI_WRITE_LENGTH);
        program.resize(program.len() + ticks - 1, 0);
        program.extend([
            0x8d50_0010, // lw s0, PI_STATUS
            0x8d51_0004, // lw s1, PI_CART_ADDR
        ]);

        let mut contents = Box::new([0xff; SAVE_BYTES]);
        contents[0x7ffc..0x8000].copy_from_slice(&prefix);
        contents[0x8000..0x8004].copy_from_slice(&second_region);
        contents[0xfffc..0x1_0000].copy_from_slice(&prefix);
        contents[0x1_0000..0x1_0004].copy_from_slice(&third_region);
        let mut machine = load(&program, contents);
        // The final two instructions read status and the PI cursor.
        run(&mut machine, program.len() as u64 - 3);
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(0x200), 8),
            Some(&[0; 8][..])
        );
        run(&mut machine, 1);
        let expected = [prefix, suffix].concat();
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(0x200), 8),
            Some(expected.as_slice()),
            "PGS {pgs}"
        );
        run(&mut machine, 2);
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(16), Some(8), "PGS {pgs}");
        assert_eq!(cpu.register(17), Some(u64::from(FLASH + start + 8)));
    }
}

#[test]
fn flash_array_dma_cannot_leave_the_flash_aperture() {
    let mut program = setup();
    start_dma(&mut program, 0x200, FLASH + 0x1_fffc, 8, PI_WRITE_LENGTH);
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
    let fixture = include_bytes!("../fixtures/libdragon-ipl3-compat.z64");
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

#[test]
fn flash_array_probe_beyond_the_chip_drives_zero_after_the_pi_write() {
    // Pinned ares flash.cpp:54-59,104-115,117-157. Distinguish zero
    // from a mirrored array, an undriven bus, and the pending write.
    let mut program = setup();
    program.extend([
        0x3c0c_a804, // t4 = libdragon ed_init register bank
        0x340d_1234,
        0x3c0e_e100, // silicon ID command
        0xad8d_0020, // key
    ]);
    let issued = program.len();
    program.extend([
        0xad2e_0000, // busy PI ignores the command
        0x8d42_0010, // PI_STATUS
        0x8d43_0004, // PI_CART_ADDR
        0x9d84_002c, // early version read consumes key
        0x9d85_002c, // version after release
        0x9d06_002c, // array still selected
        0xad8d_0020, // repeat the probe, this time wait for completion
    ]);
    program.resize(program.len() + 78, 0);
    program.extend([
        0x8d47_0010,
        0x9d90_002c,
        0x8d51_0004,
        0x3c0f_b000, // ROM
        0xaded_0000, // ROM write owns PI
        0x9d93_002c, // tail read must consume the ROM latch
        0x8d54_0010, // PI_STATUS
        0x8d55_0004, // PI_CART_ADDR
        0xad2e_0000, // now accepted
        0x9d12_0000, // ID
        0x9d93_002c, // unmodeled ID alias must still stop
    ]);
    // Fetch from RDRAM so instruction fetch never competes for the PI.
    let mut machine = load(&[0x3c08_a000, 0x0100_0008, 0], Box::new([0x5a; SAVE_BYTES]));
    for (i, byte) in program
        .iter()
        .copied()
        .flat_map(u32::to_be_bytes)
        .enumerate()
    {
        machine
            .record_test_write(PhysicalAddress(i as u32), byte)
            .unwrap();
    }
    run(&mut machine, 3 + issued as u64);
    let snapshot = machine.snapshot();
    for _ in 0..2 {
        run(&mut machine, (program.len() - issued - 1) as u64);
        let cpu = machine.observe_cpu();
        for (register, value) in [
            (2, 2),
            (3, 0x0804_0024),
            (4, 0x1234),
            (5, 0),
            (6, 0x5a5a_5a5a),
            (7, 0),
            (16, 0),
            (17, 0x0804_0030),
            (18, 0x1111_8001),
            (19, 0x1234),
            (20, 0),
            (21, 0x1000_0004),
        ] {
            assert_eq!(cpu.register(register), Some(value), "register {register}");
        }
        assert!(
            machine
                .cartridge_flashram()
                .unwrap()
                .iter()
                .all(|&b| b == 0x5a)
        );
        let before = machine.state_digest();
        assert_eq!(
            machine.run(RunRequest {
                stop_at: None,
                instruction_budget: 1,
                event_at: None,
            }),
            RunReport {
                exit: ExecutionExit::UnsupportedAddress {
                    address: VirtualAddress(0xffff_ffff_a804_002c),
                    access: Access::Load,
                },
                retired: 0,
            }
        );
        assert_eq!(machine.state_digest(), before);
        machine.restore(&snapshot);
    }
}

#[test]
fn flash_array_and_id_modes_ignore_stores_below_the_command_register() {
    // Pinned ares flash.cpp piWriteHalf: outside Status and page modes a
    // half below the command register has no effect. libdragon's SRAM probe
    // relies on that: it stores a pattern, waits, and expects old data.
    let mut program = setup();
    load_t3(&mut program, 0x1234_5678);
    program.extend([
        0xad0b_0000, // sw t3, FlashRAM
        0x8d42_0010, // PI_STATUS while the store owns the bus
        0x8d10_0000, // an early read consumes the PI latch
        0xad0b_0000, // the same store, this time wait for completion
    ]);
    program.resize(program.len() + 78, 0);
    program.extend([
        0x8d43_0010, // PI_STATUS
        0x8d11_0000, // array data
    ]);
    command(&mut program, 0xe100_0000); // Silicon ID mode
    load_t3(&mut program, 0x1234_5678);
    program.push(0xa50b_0002); // sh t3, FlashRAM + 2
    program.resize(program.len() + 78, 0);
    program.extend([
        0x8d12_0000, // still the ID
        0x350c_fffe, // the second bus halfword would reach the command register
        0xa58b_0000, // sh t3, $a800fffe
    ]);
    // Fetch from RDRAM so instruction fetch never competes for the PI.
    let mut machine = load(&[0x3c08_a000, 0x0100_0008, 0], Box::new([0x5a; SAVE_BYTES]));
    for (i, byte) in program
        .iter()
        .copied()
        .flat_map(u32::to_be_bytes)
        .enumerate()
    {
        machine
            .record_test_write(PhysicalAddress(i as u32), byte)
            .unwrap();
    }
    run(&mut machine, 3 + program.len() as u64 - 1);
    let cpu = machine.observe_cpu();
    for (register, value) in [
        (2, 2),
        (16, 0x1234_5678),
        (3, 0),
        (17, 0x5a5a_5a5a),
        (18, 0x1111_8001),
    ] {
        assert_eq!(cpu.register(register), Some(value), "register {register}");
    }
    assert!(
        machine
            .cartridge_flashram()
            .unwrap()
            .iter()
            .all(|&byte| byte == 0x5a)
    );
    assert_eq!(
        machine.run(RunRequest {
            stop_at: None,
            instruction_budget: 1,
            event_at: None,
        }),
        RunReport {
            exit: ExecutionExit::UnsupportedAddress {
                address: VirtualAddress(0xffff_ffff_a800_fffe),
                access: Access::Store,
            },
            retired: 0,
        }
    );
}
