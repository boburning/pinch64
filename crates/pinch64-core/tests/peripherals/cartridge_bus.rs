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
        last_instruction, // final ROM bus probe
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

fn pio_program(program: &[u32]) -> Machine {
    let jump_to_rdram = [0x3c08_a000, 0x0100_0008, 0]; // lui t0, $a000; jr t0; nop
    let cart = save_bus_program(&jump_to_rdram);
    let mut machine = Machine::load_cartridge_test_program(cart, VirtualAddress(ENTRY)).unwrap();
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
    for (i, byte) in 0x91ab_d225_8765_4321u64
        .to_be_bytes()
        .into_iter()
        .enumerate()
    {
        machine
            .record_test_write(PhysicalAddress(0x200 + i as u32), byte)
            .unwrap();
    }
    assert_eq!(run(&mut machine, 3).retired, 3);
    assert_eq!(
        machine.observe_cpu().pc,
        VirtualAddress(0xffff_ffff_a000_0000)
    );
    machine
}

#[test]
fn word_stores_in_the_pif_rom_window_leave_the_cartridge_latch_independent() {
    // Pinned Nemu WriteAndReadback5 stores to PIF ROM before writing the
    // cartridge latch. Also probe the last ROM word in the highest SI mirror.
    let mut reference = pio_program(&[
        0x3c08_bfc0, // lui t0, PIF ROM
        0x3c09_b000, // lui t1, cartridge ROM
        0x3c0a_badc, // lui t2, $badc
        0x354a_0ffe, // ori t2, t2, $0ffe
        0x3c0b_000d, // lui t3, $000d
        0x356b_ecaf, // ori t3, t3, $ecaf
        0x3c0c_a480, // lui t4, SI
        0x3c0d_bfcf, // lui t5, highest PIF mirror
        0x35ad_f800, // ori t5, t5, $f800
        0xad0a_0000, // sw t2, PIF ROM base
        0x8d90_0018, // lw s0, SI_STATUS while the ROM write is pending
        0xad80_0018, // sw zero, SI_STATUS, acknowledge completion
        0xad2b_0000, // sw t3, cartridge ROM
        0xadaa_07bc, // sw t2, final ROM word in the mirror
        0x8d91_0018, // lw s1, SI_STATUS while the second write is pending
        0x9d24_0000, // lwu a0, cartridge PI latch
        0x9d25_0000, // lwu a1, cartridge header after consuming the latch
        0x8d92_0018, // lw s2, SI_STATUS after completion
    ]);
    assert_eq!(run(&mut reference, 10).retired, 10);
    let mut mixed = Machine::new(VirtualAddress(0));
    mixed.restore(&reference.snapshot());
    let expected = RunReport {
        exit: ExecutionExit::BudgetExhausted,
        retired: 8,
    };
    assert_eq!(run(&mut reference, 8), expected);
    let report = mixed.run_integer_ir(RunRequest {
        instruction_budget: 8,
        stop_at: None,
        event_at: None,
    });
    assert_eq!(report.run, expected);
    assert_eq!(report.ir_retired, 8);
    assert_eq!(mixed.observe_cpu().register(4), Some(0x000d_ecaf));
    assert_eq!(mixed.observe_cpu().register(5), Some(0x8037_1240));
    assert_eq!(mixed.observe_cpu().register(16), Some(3));
    assert_eq!(mixed.observe_cpu().register(17), Some(3));
    assert_eq!(mixed.observe_cpu().register(18), Some(0x1000));
    assert_eq!(mixed.state_digest(), reference.state_digest());
}

#[test]
fn rom_pio_write_latches_the_first_bus_word_until_the_next_rom_read() {
    // Pinned Nemu ROM write probes. The ROM-side read completes the write
    // and returns the latched word even if the addresses differ.
    for (store, read, expected) in [
        (0xadab_0000, 0x9d11_0000, 0x1234_56ba), // sw at last ROM aperture word; lwu first
        (0xa10b_0001, 0x9d11_0000, 0x56ba_0000), // sb shifts the low source word
        (0xa50b_0000, 0x9d11_0000, 0x56ba_0000), // sh
        (0xfd0a_0000, 0x9d11_0000, 0x91ab_d225), // sd sends the high word
        (0xadab_0000, 0x9111_0000, 0x12),        // lbu
        (0xadab_0000, 0x9511_0000, 0x1234),      // lhu
    ] {
        let program = [
            0x3c08_b000, // lui t0, $b000, start of ROM
            0x3c09_a46f, // lui t1, $a46f
            0x3529_ffc0, // ori t1, t1, $ffc0, last PI register mirror
            0x3c0b_1234, // lui t3, $1234
            0x356b_56ba, // ori t3, t3, $56ba
            0x3c0d_bfbf, // lui t5, $bfbf
            0x35ad_fffc, // ori t5, t5, $fffc, end of ROM aperture
            0x3c0e_a000, // lui t6, $a000
            0xddca_0200, // ld t2, $200(t6), distinct high and low halves
            store,
            0x8d30_0010, // lw s0, PI_STATUS
            0xad00_0000, // sw zero at the ROM base, cannot replace pending data
            read,
            0x8d32_0010, // lw s2, PI_STATUS after the read
            0x9d13_0000, // lwu s3, real immutable header word
        ];
        let mut machine = pio_program(&program);
        let mut mixed = Machine::new(VirtualAddress(0));
        mixed.restore(&machine.snapshot());
        assert_eq!(
            run(&mut machine, 11),
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: 11,
            }
        );
        let report = mixed.run_integer_ir(RunRequest {
            instruction_budget: 11,
            stop_at: None,
            event_at: None,
        });
        assert_eq!(
            report.run,
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: 11
            }
        );
        assert_eq!(mixed.state_digest(), machine.state_digest());
        assert_eq!(report.ir_retired, 11);
        assert_eq!(machine.observe_cpu().register(16), Some(2)); // IO_BUSY
        let snapshot = machine.snapshot();
        let mut digest = None;
        for _ in 0..2 {
            assert_eq!(run(&mut machine, 4).exit, ExecutionExit::BudgetExhausted);
            let continuation = mixed.run_integer_ir(RunRequest {
                instruction_budget: 4,
                stop_at: None,
                event_at: None,
            });
            assert_eq!(
                continuation.run,
                RunReport {
                    exit: ExecutionExit::BudgetExhausted,
                    retired: 4
                }
            );
            assert_eq!(continuation.ir_retired, 4);
            assert_eq!(mixed.state_digest(), machine.state_digest());
            let cpu = machine.observe_cpu();
            assert_eq!(cpu.register(17), Some(expected));
            assert_eq!(cpu.register(18), Some(4)); // PBA1 ERROR, no interrupt
            assert_eq!(cpu.register(19), Some(0x8037_1240));
            let end = machine.state_digest();
            assert_eq!(*digest.get_or_insert(end), end);
            machine.restore(&snapshot);
            mixed.restore(&snapshot);
        }
    }
}

#[test]
fn integer_ir_narrow_load_to_zero_still_completes_the_rom_pio_write() {
    // As in the reference probe above, a ROM read consumes the pending
    // first bus word. Discarding the register result cannot discard the read.
    for read in [0x9100_0001, 0x9500_0000] {
        // lbu or lhu zero from the ROM
        let before = [
            0x3c08_b000, // lui t0, $b000, start of ROM
            0x3c09_a460, // lui t1, $a460, PI registers
            0x3c0a_1234, // lui t2, $1234
            0x354a_5678, // ori t2, t2, $5678
            0xad0a_0000, // sw t2, 0(t0), starts IO_BUSY
            0x8d22_0010, // lw v0, PI_STATUS before the read
        ];
        let after = [
            read,
            0x8d23_0010, // lw v1, PI_STATUS after the read
            0x9d04_0000, // lwu a0, immutable ROM header
        ];
        let mut reference = pio_program(&[before.as_slice(), after.as_slice()].concat());
        assert_eq!(
            run(&mut reference, before.len() as u64).retired,
            before.len() as u64
        );
        assert_eq!(reference.observe_cpu().register(2), Some(2));

        let mut ir = Machine::new(VirtualAddress(0));
        ir.restore(&reference.snapshot());
        let bounds = RunRequest {
            instruction_budget: after.len() as u64,
            stop_at: None,
            event_at: None,
        };
        let report = ir.run_integer_ir(bounds);
        assert_eq!(report.run, reference.run(bounds));
        assert_eq!(report.run.exit, ExecutionExit::BudgetExhausted);
        assert_eq!(ir.observe_cpu().register(0), Some(0));
        assert_eq!(ir.observe_cpu().register(3), Some(4)); // same PI word request
        assert_eq!(ir.observe_cpu().register(4), Some(0x8037_1240));
        assert_eq!(ir.state_digest(), reference.state_digest());
        assert_eq!(report.ir_retired, after.len() as u64);
    }
}

#[test]
fn rom_pio_cursor_counts_bus_words_and_keeps_the_first_pending_write() {
    // N64brew PI rev. 5761 defines the next-address rule. The two
    // halfwords for an odd byte load start at the preceding even address.
    let program = [
        0x3c08_b000, // t0 = ROM
        0x3c09_a46f, // t1 = final PI register mirror
        0x3529_ffc0,
        0x9d10_0000, // lwu s0, header word
        0x8d31_0004, // lw s1, word read leaves cursor $10000004
        0x9112_0003, // lbu s2, two halfwords start at $10000002
        0x8d33_0004, // lw s3, byte read leaves cursor $10000006
        0x240a_5577,
        0xad0a_1000, // first ROM write leaves cursor $10001004
        0x8d34_0004,
        0xad00_1010, // ignored write cannot replace the cursor or data
        0x8d35_0004,
        0x9d16_0000, // returns latched $5577 without advancing the cursor
        0x8d37_0004,
        0x9d03_1004, // now reads the ROM and leaves cursor $10001008
        0x8d24_0004,
    ];
    let mut machine = pio_program(&program);
    let first = run(&mut machine, 10);
    assert_eq!(first.exit, ExecutionExit::BudgetExhausted);
    assert_eq!(first.retired, 10);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(16), Some(0x8037_1240));
    assert_eq!(cpu.register(17), Some(0x1000_0004));
    assert_eq!(cpu.register(18), Some(0));
    assert_eq!(cpu.register(19), Some(0x1000_0006));
    assert_eq!(cpu.register(20), Some(0x1000_1004));
    let snapshot = machine.snapshot();
    let mut digest = None;
    for _ in 0..2 {
        let rest = run(&mut machine, 6);
        assert_eq!(rest.exit, ExecutionExit::BudgetExhausted);
        assert_eq!(rest.retired, 6);
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(21), Some(0x1000_1004));
        assert_eq!(cpu.register(22), Some(0x5577));
        assert_eq!(cpu.register(23), Some(0x1000_1004));
        assert_eq!(cpu.register(3), Some(0x0100_0008));
        assert_eq!(cpu.register(4), Some(0x1000_1008));
        let end = machine.state_digest();
        assert_eq!(*digest.get_or_insert(end), end);
        machine.restore(&snapshot);
    }
}

#[test]
fn narrow_rom_writes_keep_bit_one_in_the_pi_bus_address() {
    for store in [
        0xa10a_0003, // sb t2, 3(t0)
        0xa50a_0002, // sh t2, 2(t0)
    ] {
        let mut machine = pio_program(&[
            0x3c08_b000, // t0 = ROM
            0x3c09_a460, // t1 = PI registers
            0x240a_5577,
            store,
            0x8d22_0004, // PI_CART_ADDR after two halfwords at $10000002 and $10000004
            0x9d03_0000, // the original low word from SysAD remains in the latch
        ]);
        let report = run(&mut machine, 6);
        assert_eq!(report.exit, ExecutionExit::BudgetExhausted);
        assert_eq!(report.retired, 6);
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(2), Some(0x1000_0006));
        assert_eq!(cpu.register(3), Some(0x5577));
    }
}

#[test]
fn rom_word_merge_stores_drive_the_shifted_register() {
    // As in nemu64-test's swl_patterns and swr_patterns, the bus carries the
    // low word of the shifted 64-bit register. LUI and ORI sign-extend it.
    for (store, cursor, latch) in [
        (0xa90a_0000, 0x1000_0004, 0x8765_4321), // swl t2, 0(t0)
        (0xb90a_0003, 0x1000_0004, 0x8765_4321), // swr t2, 3(t0)
        (0xa90a_0002, 0x1000_0006, 0xffff_8765), // swl t2, 2(t0)
        (0xb90a_0002, 0x1000_0004, 0x6543_2100), // swr t2, 2(t0)
    ] {
        let mut machine = pio_program(&[
            0x3c08_b000, // t0 = ROM
            0x3c09_a460, // t1 = PI registers
            0x3c0a_8765,
            0x354a_4321, // t2
            store,
            0x8d22_0004, // PI_CART_ADDR
            0x9d03_0000, // LWU, the word from SysAD remains in the latch
        ]);
        let report = run(&mut machine, 7);
        assert_eq!(report.exit, ExecutionExit::BudgetExhausted);
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(2), Some(cursor), "{store:#x}");
        assert_eq!(cpu.register(3), Some(latch), "{store:#x}");
    }
}

#[test]
fn rom_pio_cursor_can_supply_the_next_dma_source() {
    let program = [
        0x3c08_b000, // t0 = ROM
        0x3c09_a460, // t1 = PI registers
        0x9d02_0ffc, // data read leaves PI_CART_ADDR at $10001000
        0x240a_0400, // PI_DRAM_ADDR = $400 past the guest code
        0xad2a_0000,
        0x240a_0007, // copy 8 bytes without rewriting PI_CART_ADDR
        0xad2a_000c,
        0x9d03_0000, // the existing ROM load path during DMA leaves its source intact
        0x8d30_0010, // poll PI_STATUS.DMA_BUSY
        0x3210_0001,
        0x1600_fffd,
        0,
        0x8d24_0004, // PI_CART_ADDR after completion
    ];
    let mut machine = pio_program(&program);
    let report = machine.run(RunRequest {
        instruction_budget: 128,
        stop_at: Some(VirtualAddress(
            0xffff_ffff_a000_0000 + program.len() as u64 * 4,
        )),
        event_at: None,
    });
    assert_eq!(report.exit, ExecutionExit::ReachedPc);
    assert_eq!(machine.observe_cpu().register(3), Some(0)); // latch from $0ffc
    assert_eq!(machine.observe_cpu().register(4), Some(0x1000_1008));
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(0x400), 8),
        Some(&[0x3c, 8, 0xa0, 0, 1, 0, 0, 8][..])
    );
}

#[test]
fn rom_pio_write_expires_on_the_configured_nominal_pi_boundary() {
    for (latency, duration) in [(0, 29), (10, 44)] {
        let mut program = vec![
            0x3c08_b000,           // lui t0, $b000
            0x3c09_a460,           // lui t1, $a460
            0x240a_0000 | latency, // addiu t2, zero, LAT
            0xad2a_0014,           // sw t2, PI_BSD_DOM1_LAT
            0xad00_0000,           // sw zero at ROM
        ];
        // Fifteen address clocks plus LAT and two pairs of pulse/release
        // clocks. Two PI clocks correspond to three nominal CPU retirements.
        program.extend(std::iter::repeat_n(0, duration - 2));
        program.extend([
            0x8d22_0010, // lw v0, PI_STATUS, read just before the deadline
            0x8d23_0010, // lw v1, PI_STATUS, read after the deadline
            0x9d04_0000, // lwu a0, actual immutable ROM
        ]);
        let mut machine = pio_program(&program);
        assert_eq!(
            run(&mut machine, (program.len() - 3) as u64).exit,
            ExecutionExit::BudgetExhausted
        );
        let snapshot = machine.snapshot();
        for _ in 0..2 {
            assert_eq!(run(&mut machine, 3).exit, ExecutionExit::BudgetExhausted);
            let cpu = machine.observe_cpu();
            assert_eq!(cpu.register(2), Some(2), "LAT {latency}");
            assert_eq!(cpu.register(3), Some(0), "LAT {latency}");
            assert_eq!(cpu.register(4), Some(0x8037_1240));
            machine.restore(&snapshot);
        }
    }
}

#[test]
fn pending_rom_pio_blocks_dma_programming_and_keeps_the_latch_across_dma_reset() {
    let program = [
        0x3c08_b000, // lui t0, $b000
        0x3c09_a460, // lui t1, $a460
        0x3c0a_1000, // lui t2, $1000, physical cartridge start
        0xad2a_0004, // sw t2, PI_CART_ADDR
        0x340a_0001, // ori t2, zero, 1, PI reset command
        0xad0a_0000, // sw t2, ROM, starts IO_BUSY
        0xad20_000c, // sw zero, PI_WR_LEN, cannot start DMA
        0x8d22_0010, // lw v0, PI_STATUS
        0xad2a_0010, // sw t2, PI_STATUS, clear DMA/error
        0x8d23_0010, // lw v1, PI_STATUS, PIO remains busy
        0x9d04_0000, // lwu a0, returns and consumes ROM latch
        0x8d25_0010, // lw a1, PI_STATUS
    ];
    let mut machine = pio_program(&program);
    assert_eq!(
        run(&mut machine, program.len() as u64).retired,
        program.len() as u64
    );
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(2), Some(6)); // IO_BUSY and ERROR, DMA idle
    assert_eq!(cpu.register(3), Some(2));
    assert_eq!(cpu.register(4), Some(1));
    assert_eq!(cpu.register(5), Some(4)); // consuming the latch sets ERROR again
    assert_eq!(machine.observe_word(PhysicalAddress(0)), Some(program[0]));
}

#[test]
fn idle_open_bus_reads_leave_a_cursor_for_the_next_dma() {
    // N64brew PI rev. 5761 defines the next-address rule for direct I/O.
    let program = [
        0x3c08_a460, // t0 = PI registers
        0x3c09_a500, // t1 = unpopulated 64DD register window
        0x3529_1230,
        0x9d30_0000, // lwu s0, $1230 repeated
        0x8d11_0004, // s1 = next cursor
        0x3c09_a600, // t1 = unpopulated 64DD IPL window
        0x3529_2000,
        0x9532_0002, // lhu s2, data from two halfwords at $2002 and $2004
        0x8d13_0004,
        0x3c09_a800, // t1 = unpopulated parallel save window
        0x3529_3340,
        0x9134_0003, // lbu s4, data from two halfwords at $3342 and $3344
        0x8d15_0004,
        0x240a_0400,
        0xad0a_0000, // PI_DRAM_ADDR = $400
        0x240a_0001,
        0xad0a_000c, // transfer two bytes from the existing cursor
        0x8d16_0010, // poll PI_STATUS.DMA_BUSY
        0x32d6_0001,
        0x16c0_fffd,
        0,
        0x8d17_0004, // s7 = cursor after completion
    ];
    let mut machine = pio_program(&program);
    let prefix = run(&mut machine, 13);
    assert_eq!(prefix.exit, ExecutionExit::BudgetExhausted);
    assert_eq!(prefix.retired, 13);
    let cpu = machine.observe_cpu();
    for (register, value) in [
        (16, 0x1230_1230),
        (17, 0x0500_1234),
        (18, 0x2002),
        (19, 0x0600_2006),
        (20, 0x42),
        (21, 0x0800_3346),
    ] {
        assert_eq!(cpu.register(register), Some(value), "r{register}");
    }
    let snapshot = machine.snapshot();
    let mut digest = None;
    for _ in 0..2 {
        machine.restore(&snapshot);
        let result = machine.run(RunRequest {
            instruction_budget: 128,
            stop_at: Some(VirtualAddress(
                0xffff_ffff_a000_0000 + program.len() as u64 * 4,
            )),
            event_at: None,
        });
        assert_eq!(result.exit, ExecutionExit::ReachedPc);
        assert!(result.retired > 0);
        assert_eq!(machine.observe_cpu().register(23), Some(0x0800_3348));
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(0x400), 2),
            Some(&[0x33, 0x46][..])
        );
        let end = machine.state_digest();
        assert_eq!(*digest.get_or_insert(end), end);
    }
}

#[test]
fn unpopulated_cartridge_addresses_return_the_pi_bus_address() {
    // N64brew PI rev. 5761 defines the repeated address latch. The libdragon
    // hardware probes address the 64Drive, EverDrive and SummerCart64 boards.
    let program = [
        0x3c08_b000, // t0 = populated ROM
        0x3c09_b800, // t1 = unpopulated 64Drive register space
        0x3c0a_bf80, // t2 = unpopulated EverDrive register space
        0x3c0b_bfff, // t3 = unpopulated SummerCart64 register space
        0x3c0c_a460, // t4 = PI registers
        0x9d02_0000, // lwu v0, 0(t0), validated ROM header
        0x9d23_02ec, // lwu v1, $2ec(t1), repeated $02ec
        0x8d84_0004, // lw a0, PI_CART_ADDR
        0x9545_0016, // lhu a1, $16(t2), CPU lane from repeated $0016
        0x8d86_0004, // lw a2, PI_CART_ADDR
        0x9d67_000c, // lwu a3, $c(t3), repeated $000c
        0x8d90_0004, // lw s0, PI_CART_ADDR
    ];
    let mut reference = pio_program(&program);
    let mut mixed = Machine::new(VirtualAddress(0));
    mixed.restore(&reference.snapshot());
    let expected = RunReport {
        exit: ExecutionExit::BudgetExhausted,
        retired: program.len() as u64,
    };
    assert_eq!(run(&mut reference, program.len() as u64), expected);
    let execution = mixed.run_integer_ir(RunRequest {
        stop_at: None,
        instruction_budget: program.len() as u64,
        event_at: None,
    });
    assert_eq!(execution.run, expected);
    assert_eq!(mixed.state_digest(), reference.state_digest());
    for (register, value) in [
        (2, 0x8037_1240),
        (3, 0x02ec_02ec),
        (4, 0x1800_02f0),
        (5, 0x0016),
        (6, 0x1f80_001a),
        (7, 0x000c_000c),
        (16, 0x1fff_0010),
    ] {
        assert_eq!(reference.observe_cpu().register(register), Some(value));
    }
}

#[test]
fn xkphys_upper_pi_linked_word_uses_open_bus_and_records_the_translated_address() {
    // N64brew Memory Map rev. 5763 routes the upper physical domain to PI.
    // Pinned Nemu LimitsOf0x90 expects LLAddr = 0x07ffffff for this LL.
    let mut reference = pio_program(&[
        0x3408_9000, // ori t0, zero, XKPHYS CCA 2 prefix
        0x0008_443c, // dsll32 t0, t0, 16
        0x3c09_7fff, // lui t1, $7fff
        0x3529_fff8, // ori t1, t1, $fff8
        0x0128_4825, // or t1, t1, t0
        0x340a_0080, // ori t2, zero, Status.KX
        0x408a_6000, // mtc0 t2, Status
        0,
        0,
        0xc122_0000, // ll v0, the last aligned PI doubleword address
        0x4003_8800, // mfc0 v1, LLAddr
        0x8d24_0004, // lw a0, final PI word
        0x3c0d_a000, // lui t5, $a000 (installed uncached RDRAM)
        0x340e_4567, // ori t6, zero, $4567
        0xe1ae_0300, // sc t6, RDRAM (tests that LL set LLBit)
        0x3c0b_2000, // lui t3, $2000 (first upper PI word beyond KSEG1)
        0x0168_5825, // or t3, t3, t0
        0xc165_0000, // ll a1, upper PI start
        0x4006_8800, // mfc0 a2, LLAddr
        0xad63_0000, // sw v1, upper PI word starts a latch
        0xc16f_0000, // ll t7, consumes the PI latch
        0x9d70_0000, // lwu s0, upper PI idle again
        0xc127_0008, // ll a3, physical $80000000 has no responder
    ]);
    assert_eq!(run(&mut reference, 9).retired, 9);
    let mut mixed = Machine::new(VirtualAddress(0));
    mixed.restore(&reference.snapshot());
    let completion = RunReport {
        exit: ExecutionExit::BudgetExhausted,
        retired: 13,
    };
    assert_eq!(run(&mut reference, 13), completion);
    let after = mixed.run_integer_ir(RunRequest {
        instruction_budget: 13,
        stop_at: None,
        event_at: None,
    });
    assert_eq!(after.run, completion);
    assert_eq!(after.ir_retired, 13);
    let cpu = mixed.observe_cpu();
    assert_eq!(cpu.register(2), Some(0xffff_ffff_fff8_fff8));
    assert_eq!(cpu.register(3), Some(0x07ff_ffff));
    assert_eq!(cpu.register(4), Some(0xffff_ffff_fffc_fffc));
    assert_eq!(cpu.register(14), Some(1));
    assert_eq!(mixed.observe_word(PhysicalAddress(0x300)), Some(0x4567));
    assert_eq!(cpu.register(5), Some(0));
    assert_eq!(cpu.register(6), Some(0x0200_0000));
    assert_eq!(cpu.register(15), Some(0x07ff_ffff));
    assert_eq!(cpu.register(16), Some(0));
    let before = reference.state_digest();
    assert_eq!(mixed.state_digest(), before);
    assert_eq!(
        run(&mut reference, 1),
        RunReport {
            exit: ExecutionExit::UnsupportedAddress {
                address: VirtualAddress(0x9000_0000_8000_0000),
                access: Access::Load,
            },
            retired: 0,
        }
    );
    assert_eq!(reference.state_digest(), before);
}

#[test]
fn absent_save_probe_drives_the_pi_but_does_not_create_storage() {
    // libdragon 98154daf src/libcart/cart.c ed_init probes an absent
    // EverDrive with a key store and version read. Like upper PI probes,
    // busy reads get the word latch. Once idle the address drives the bus.
    let mut reference = pio_program(&[
        0x3c08_a804, // t0 = absent save window
        0x3c09_a460, // t1 = PI
        0x240a_1234,
        0xad0a_0020, // sw t2, ED_KEY_REG
        0xad00_0028, // another store while IO_BUSY cannot displace the key
        0x8d22_0010, // PI_STATUS
        0x8d23_0004, // PI_CART_ADDR
        0x9d04_002c, // pending latch
        0x8d25_0010, // PI_STATUS
        0x9d06_002c, // idle ED_VER_REG
        0x9d07_0020, // idle key address, no device retained the data
        0x8d30_0004, // cursor after the last read
    ]);
    assert_eq!(run(&mut reference, 4).exit, ExecutionExit::BudgetExhausted);
    let snapshot = reference.snapshot();
    let request = RunRequest {
        instruction_budget: 8,
        stop_at: None,
        event_at: None,
    };
    let expected = reference.run(request);
    assert_eq!(expected.exit, ExecutionExit::BudgetExhausted);
    for (register, value) in [
        (2, 2),
        (3, 0x0804_0024),
        (4, 0x1234),
        (5, 0),
        (6, 0x002c_002c),
        (7, 0x0020_0020),
        (16, 0x0804_0024),
    ] {
        assert_eq!(reference.observe_cpu().register(register), Some(value));
    }
    let mut restored = Machine::new(VirtualAddress(0));
    restored.restore(&snapshot);
    assert_eq!(restored.run_integer_ir(request).run, expected);
    assert_eq!(restored.state_digest(), reference.state_digest());
}

#[test]
fn empty_save_stores_use_sysad_lanes_and_require_two_unpopulated_halfwords() {
    for (store, cursor, word) in [
        (0xa10c_0001, 0x0800_0004, 0x1234_0000), // sb byte lane 1
        (0xa50c_0002, 0x0800_0006, 0x1234),      // sh starts on the second halfword
        (0xfd0a_0000, 0x0800_0004, 0x91ab_d225), // sd drives the upper word
    ] {
        let mut machine = pio_program(&[
            0x3c08_a800,
            0x3c09_a460,
            0x3c0b_a000,
            0xdd6a_0200,
            0x240c_1234,
            store,
            0x8d22_0004,
            0x9d03_0020,
        ]);
        assert_eq!(run(&mut machine, 8).exit, ExecutionExit::BudgetExhausted);
        assert_eq!(machine.observe_cpu().register(2), Some(cursor));
        assert_eq!(machine.observe_cpu().register(3), Some(word));
    }

    let mut machine = pio_program(&[0x3c08_b000, 0xa500_fffe]); // sh zero, -2(t0)
    assert_eq!(run(&mut machine, 1).retired, 1);
    let before = machine.state_digest();
    assert_eq!(
        run(&mut machine, 1).exit,
        ExecutionExit::UnsupportedAddress {
            address: VirtualAddress(0xffff_ffff_afff_fffe),
            access: Access::Store,
        }
    );
    assert_eq!(machine.state_digest(), before);
}

#[test]
fn absent_save_store_expires_on_domain_two_timing() {
    // Domain 2 LAT = 10, PWD and RLS = 0. (15+10+2*2)*3/2 rounds
    // up to 44 ticks. Domain 1 defaults would expire after 29.
    let mut program = vec![
        0x3c08_a804,
        0x3c09_a460,
        0x240a_000a,
        0xad2a_0024, // PI_BSD_DOM2_LAT
        0xad0a_0020,
    ];
    program.extend(std::iter::repeat_n(0, 42));
    program.extend([0x8d22_0010, 0x8d23_0010, 0x9d04_002c]);
    let mut machine = pio_program(&program);
    assert_eq!(
        run(&mut machine, program.len() as u64).exit,
        ExecutionExit::BudgetExhausted
    );
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(2), Some(2));
    assert_eq!(cpu.register(3), Some(0));
    assert_eq!(cpu.register(4), Some(0x002c_002c));
}

#[test]
fn upper_cartridge_pio_write_latches_once_and_has_no_device_recipient() {
    let program = [
        0x3c08_bfff, // t0 = upper PI aperture, no attached device
        0x3c09_a460, // t1 = PI registers
        0x3c0a_5f55, // t2 = $5f554e4c
        0x354a_4e4c,
        0xad0a_0010, // sw t2, $10(t0), the first SC64 unlock word
        0x8d22_0010, // lw v0, PI_STATUS (IO_BUSY)
        0x8d23_0004, // lw v1, PI_CART_ADDR
        0x9d04_000c, // lwu a0, $c(t0), the pending latch
        0x8d25_0010, // lw a1, PI_STATUS (idle)
        0x9d06_000c, // lwu a2, $c(t0), open bus
        0x8d27_0004, // lw a3, PI_CART_ADDR after the idle read
    ];
    let mut reference = pio_program(&program);
    assert_eq!(run(&mut reference, 5).exit, ExecutionExit::BudgetExhausted);
    let snapshot = reference.snapshot();
    let request = RunRequest {
        stop_at: None,
        instruction_budget: 6,
        event_at: None,
    };
    let expected = reference.run(request);
    assert_eq!(expected.exit, ExecutionExit::BudgetExhausted);
    for (register, value) in [
        (2, 2),
        (3, 0x1fff_0014),
        (4, 0x5f55_4e4c),
        (5, 0),
        (6, 0x000c_000c),
        (7, 0x1fff_0010),
    ] {
        assert_eq!(reference.observe_cpu().register(register), Some(value));
    }
    let mut restored = Machine::new(VirtualAddress(0));
    restored.restore(&snapshot);
    assert_eq!(restored.run_integer_ir(request).run, expected);
    assert_eq!(restored.state_digest(), reference.state_digest());
}

#[test]
fn open_bus_load_during_rom_write_preserves_the_pending_cursor() {
    let mut machine = pio_program(&[
        0x3c08_b000, // t0 = ROM
        0x3c09_a460, // t1 = PI registers
        0x3c0a_a500, // t2 = unpopulated 64DD register window
        0x240b_5577,
        0xad0b_0000, // latch a ROM write
        0x9d4c_0120, // existing open-bus response during the ROM write
        0x8d2d_0004, // PI_CART_ADDR must still belong to the first write
        0x8d2e_0010, // IO_BUSY
        0x9d0f_0000, // ROM read still returns the original latch
    ]);
    let result = run(&mut machine, 9);
    assert_eq!(result.exit, ExecutionExit::BudgetExhausted);
    assert_eq!(result.retired, 9);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(12), Some(0x0120_0120));
    assert_eq!(cpu.register(13), Some(0x1000_0004));
    assert_eq!(cpu.register(14), Some(2));
    assert_eq!(cpu.register(15), Some(0x5577));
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
            exit: ExecutionExit::BudgetExhausted,
            retired: 2,
        },
    );
    assert_eq!(machine.observe_cpu().register(2), Some(0x6161_6161));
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
        assert_eq!(
            run(&mut machine, 1),
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: 1,
            }
        );
        let before = machine.state_digest();
        assert_eq!(
            run(&mut machine, 1),
            RunReport {
                exit: ExecutionExit::UnsupportedAddress {
                    address: VirtualAddress(ENTRY + 0x24),
                    access: Access::Fetch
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
    // The cartridge profile has a VI but no M1 scanout.
    assert_eq!(
        machine.video_registers().map(|registers| registers[0]),
        Some(0)
    );
    assert_eq!(machine.video_frame(), Ok(None));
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
fn uncached_rom_word_merges_take_the_lanes_of_the_original_address() {
    // nemu64-test 2084333b cart_memory: LWL from the cartridge is like LH
    // and LB, so its bus address is the original one with bit 0 cleared.
    // LWR starts at the aligned word. v0 holds $abcd8001 and a0 $fedcba98.
    let data = [0xab, 0xcd, 0x80, 1, 0xfe, 0xdc, 0xba, 0x98];
    for (opcode, register, offset, expected) in [
        (0x22, 4, 0, 0xabcd_8001u32), // LWL
        (0x22, 4, 1, 0xcd80_0198),
        (0x22, 2, 2, 0xfedc_8001),
        (0x22, 2, 3, 0xdccd_8001),
        (0x26, 4, 0, 0xfedc_baab), // LWR
        (0x26, 4, 1, 0xfedc_abcd),
        (0x26, 4, 2, 0xfeab_cd80),
        (0x26, 4, 3, 0xabcd_8001),
    ] {
        let instruction = (opcode << 26) | (8 << 21) | (register << 16) | offset;
        let mut machine =
            Machine::load_cartridge_test_program(image(instruction, data), VirtualAddress(ENTRY))
                .unwrap();
        let report = run(&mut machine, 9);
        assert_eq!(report.exit, ExecutionExit::BudgetExhausted);
        assert_eq!(
            machine.observe_cpu().register(register as u8),
            Some(expected as i32 as u64),
            "{opcode:#x} +{offset}"
        );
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

#[test]
fn pi_data_latch_keeps_the_full_pio_word_through_restore() {
    let program = [
        0x3c08_a460, // t0 = PI
        0x3c09_b000, // t1 = ROM
        0x8d20_0000, // read the ROM header, discarding the CPU result
        0x9d02_0034, // lwu v0, PI bus latch
        0x9103_0037, // lbu v1, low byte
        0x9d04_0078, // second latch address in the next mirror
        0x3c0a_7123,
        0x354a_4567,
        0xad2a_0000, // an accepted ROM store latches but does not change ROM
        0x8d05_0034,
        0x8d06_0010, // reading the latch register did not end IO_BUSY
    ];
    let mut machine = pio_program(&program);
    assert_eq!(run(&mut machine, 3).retired, 3);
    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&machine.snapshot());
    for candidate in [&mut machine, &mut replay] {
        assert_eq!(run(candidate, 8).retired, 8);
        let cpu = candidate.observe_cpu();
        assert_eq!(cpu.register(2), Some(0x8037_1240));
        assert_eq!(cpu.register(3), Some(0x40));
        assert_eq!(cpu.register(4), Some(0x8037_1240));
        assert_eq!(cpu.register(5), Some(0x7123_4567));
        assert_eq!(cpu.register(6), Some(2));
    }
    assert_eq!(machine.state_digest(), replay.state_digest());
}

// Accu64 6de3fc75, timing-state.md PBA1. A busy ROM read returns
// the posted word or the earlier idle read, keeping the owner's cursor.
#[test]
fn occupied_pi_returns_the_latch_and_sets_error_on_a_rom_load() {
    for dma in [true, false] {
        let mut program = vec![
            0x3c08_b000, // t0 = ROM
            0x3c09_a460, // t1 = PI
            0x9d00_0000, // prime latch with header 80371240
        ];
        if dma {
            program.extend([
                0x240a_0400,
                0xad2a_0000, // PI_DRAM_ADDR
                0x3c0a_1000,
                0x354a_0080,
                0xad2a_0004, // PI_CART_ADDR
                0x240a_003f,
                0xad2a_000c, // 64 bytes from ROM
            ]);
        } else {
            program.extend([0x240a_1234, 0xad0a_0008]); // post 1234
        }
        program.extend([
            0x9d02_0004, // lwu v0, 4(t0), zero when idle
            0x8d23_0010, // PI_STATUS
        ]);
        if !dma {
            program.push(0x8d24_0004); // PI_CART_ADDR after the write drains
        }
        if dma {
            // The address alone cannot select a ROM word beyond this image.
            let mut outside = program.clone();
            let probe = outside.len() - 2;
            outside[probe] = 0x9d02_4000; // lwu v0, $4000(t0)
            let mut m = pio_program(&outside);
            assert_eq!(run(&mut m, probe as u64).retired, probe as u64);
            let before = m.state_digest();
            assert_eq!(
                run(&mut m, 1).exit,
                ExecutionExit::UnsupportedAddress {
                    address: VirtualAddress(0xffff_ffff_b000_4000),
                    access: Access::Load,
                }
            );
            assert_eq!(m.state_digest(), before);
        }
        let mut machine = pio_program(&program);
        let n = program.len() as u64;
        let report = run(&mut machine, n);
        assert_eq!(report.retired, n, "{report:?}");
        let cpu = machine.observe_cpu();
        assert_eq!(
            cpu.register(2),
            Some(if dma { 0x8037_1240 } else { 0x1234 })
        );
        assert_eq!(cpu.register(3), Some(if dma { 5 } else { 4 }));
        if !dma {
            assert_eq!(cpu.register(4), Some(0x1000_000c));
        }
    }
}
