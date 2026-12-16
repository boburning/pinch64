// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    CartridgeImage, ExecutionExit, Machine, PhysicalAddress, RunReport, RunRequest, VirtualAddress,
};

const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_b000_1000);

fn fixture(words: &[u32]) -> Machine {
    let mut image = vec![0; 0x1000];
    image[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    image.extend(words.iter().flat_map(|word| word.to_be_bytes()));
    Machine::load_cartridge_test_program(CartridgeImage::from_bytes(image).unwrap(), ENTRY).unwrap()
}

/// Insert `count` NOPs before each listed word index. These programs
/// retire one instruction per CPU tick. A transfer's first beat lands
/// 25 ticks after its length write, and a row's first beat at least 19
/// ticks after the previous row's first beat and 2 after its last.
fn with_nops(words: &[u32], gaps: &[(usize, usize)]) -> Vec<u32> {
    let mut program = Vec::new();
    for (index, &word) in words.iter().enumerate() {
        for &(at, count) in gaps {
            if at == index {
                program.extend(std::iter::repeat_n(0, count));
            }
        }
        program.push(word);
    }
    program
}

fn run(machine: &mut Machine, instructions: u64) {
    assert_eq!(
        machine.run(RunRequest {
            stop_at: None,
            instruction_budget: instructions,
            event_at: None,
        }),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: instructions,
        }
    );
}

#[test]
fn aligned_rows_wrap_inside_imem_and_replay_between_beats() {
    // N64brew RSP Interface rev. 5376 and the pinned nemu64-test SP DMA
    // probes establish alignment, row length, skip and the in-bank wrap.
    let words = [
        0x3c08_a404, // t0 = SP registers
        0x3c09_a000, // t1 = uncached RDRAM
        0x3c0a_a400, // t2 = SP memory
        0x240b_5533, // t3 = first word on first beat, and DMEM sentinel
        0xad2b_0300,
        0xad4b_0000,
        0x240b_7722, // t3 = first word on second beat
        0xad2b_0308,
        0x240b_6611, // t3 = first word on third beat, after skipped bytes
        0xad2b_0318,
        0x240b_4411, // t3 = first word on fourth beat
        0xad2b_0320,
        0x240b_1fff, // align SP address to IMEM + 0xff8
        0xad0b_0000,
        0x240b_0303, // align RDRAM address to 0x300
        0xad0b_0004,
        0x8d0c_0000, // programming the next SP cursor is not visible yet
        0x8d0d_0004,
        0x3c0b_00f0, // bytes = 16, rows = 2, skip = 8 (low bits ignored)
        0x356b_100f,
        0xad0b_0008,
        0x8d0e_0018, // busy before the first beat
        0x8d4f_1ff8, // first beat visible at the next guest boundary
        0x8d50_1000, // second beat still unpublished at this load
        0x8d51_1000, // after second beat, wrap is at start of IMEM
        0x8d12_0010, // HALT | DMA_BUSY, sampled before third beat
        0x8d53_1008,
        0x8d14_0018, // busy at access, fourth beat publishes at retirement
        0x8d15_0018, // idle after final beat
        0x8d16_0000,
        0x8d17_0004,
        0x8d18_0008,
        0x8d19_000c,
        0x8d5a_1010,
        0x8d5b_0000, // DMEM untouched
    ];
    // Wait for the first beat, then for the second row's first beat.
    let words = with_nops(&words, &[(22, 23), (26, 15)]);
    let mut machine = fixture(&words);
    run(&mut machine, 22);
    let mid = machine.snapshot();
    let digest = machine.state_digest();
    let mut ended = None;
    for _ in 0..2 {
        run(&mut machine, (words.len() - 22) as u64);
        let cpu = machine.observe_cpu();
        for (reg, value) in [
            (12, 0),
            (13, 0),
            (14, 1),
            (15, 0x5533),
            (16, 0),
            (17, 0x7722),
            (18, 5),
            (19, 0x6611),
            (20, 1),
            (21, 0),
            (22, 0x1018),
            (23, 0x328),
            (24, 0x0080_0ff8),
            (25, 0x0080_0ff8),
            (26, 0x4411),
            (27, 0x5533),
        ] {
            assert_eq!(cpu.register(reg), Some(value), "r{reg}");
        }
        let result = machine.state_digest();
        assert_eq!(*ended.get_or_insert(result), result);
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&mid);
        assert_eq!(machine.state_digest(), digest);
    }
}

#[test]
fn snapshots_preserve_a_queued_write_until_active_read_completes() {
    let words = [
        0x3c08_a404, // t0 = SP registers
        0x3c09_a000, // t1 = uncached RDRAM
        0x240a_5a11,
        0xad2a_0310, // payload read into DMEM + 0x10 by first DMA
        0xad00_0000,
        0x240a_0300,
        0xad0a_0004,
        0x240a_003f,
        0xad0a_0008, // RDRAM 0x300 to DMEM, 64 bytes
        0x240a_0017,
        0xad0a_0000, // next DMA starts at DMEM + 0x10, round down
        0x240a_0407,
        0xad0a_0004, // next DMA writes RDRAM 0x400, round down
        0xad00_000c, // queue one beat in the opposite direction
        0x8d0b_0014, // FULL reads 1 while first DMA runs
        0x8d0c_0010, // HALT | DMA_BUSY | DMA_FULL
        0x8d2d_0400, // output still absent
        0x0000_000f, // SYNC orders CPU memory without draining SP DMA
        0,
        0,
        0,
        0,
        0,
        0,
        0x8d0e_0014, // no queue once second has started
        0x8d13_0018, // second busy, before its beat publishes
        0x8d2f_0400, // agreed frontier: destination now visible
        0x8d10_0010, // back to HALT alone
        0x8d11_0000,
        0x8d12_0004,
    ];
    // Wait out the first transfer's start and beats. The queued write's
    // beat follows 19 ticks after the read's last row started.
    let words = with_nops(&words, &[(24, 23), (26, 3)]);
    let mut machine = fixture(&words);
    run(&mut machine, 16);
    let queued = machine.snapshot();
    assert_eq!(machine.observe_cpu().register(11), Some(1));
    assert_eq!(machine.observe_cpu().register(12), Some(13));
    let mut mixed = Machine::new(VirtualAddress(0));
    mixed.restore(&queued);
    let sync = mixed.run_integer_ir(RunRequest {
        stop_at: None,
        instruction_budget: 2,
        event_at: None,
    });
    assert_eq!(
        sync.run,
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: 2
        }
    );
    assert_eq!(sync.ir_retired, 2);
    assert_eq!(mixed.observe_word(PhysicalAddress(0x400)), Some(0));
    run(&mut machine, 2);
    assert_eq!(mixed.state_digest(), machine.state_digest());
    machine.restore(&queued);
    let mut ended = None;
    for _ in 0..2 {
        run(&mut machine, (words.len() - 16) as u64);
        let cpu = machine.observe_cpu();
        for (reg, value) in [
            (13, 0),
            (14, 0),
            (15, 0x5a11),
            (16, 1),
            (17, 0x18),
            (18, 0x408),
            (19, 1),
        ] {
            assert_eq!(cpu.register(reg), Some(value), "r{reg}");
        }
        assert_eq!(machine.observe_word(PhysicalAddress(0x400)), Some(0x5a11));
        let result = machine.state_digest();
        assert_eq!(*ended.get_or_insert(result), result);
        machine.restore(&queued);
    }
    let remaining = (words.len() - 18) as u64;
    let rest = mixed.run_integer_ir(RunRequest {
        stop_at: None,
        instruction_budget: remaining,
        event_at: None,
    });
    assert_eq!(
        rest.run,
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: remaining
        }
    );
    assert_eq!(rest.ir_retired, remaining);
    assert_eq!(mixed.state_digest(), ended.unwrap());
}

#[test]
fn cpu_and_rsp_share_dma_registers_without_advancing_cpu_time_on_rsp_run() {
    use pinch64_core::{RspExit, RspRunReport};

    let words = [
        0x3c08_a400, // t0 = SP memory
        0x3c09_a000, // t1 = uncached RDRAM
        0x3c0a_a404, // t2 = SP registers
        0x240b_5555,
        0xad2b_0200,
        0x3c0b_2401,
        0x356b_0008,
        0xad0b_1000, // RSP: addiu r1, zero, 8
        0x3c0b_4081,
        0xad0b_1004, // RSP: mtc0 r1, c0
        0x3c0b_2401,
        0x356b_0200,
        0xad0b_1008, // RSP: addiu r1, zero, 0x200
        0x3c0b_4081,
        0x356b_0800,
        0xad0b_100c, // RSP: mtc0 r1, c1
        0x3c0b_4080,
        0x356b_1000,
        0xad0b_1010, // RSP: mtc0 zero, c2, starts one beat
        0x3c0b_4002,
        0x356b_3000,
        0xad0b_1014, // RSP: mfc0 r2, c6, sees busy
        0x3c0b_ac02,
        0xad0b_1018, // RSP: sw r2, 0(zero), signal busy readback
        0x240b_000d,
        0xad0b_101c, // RSP: break
        0x240b_0001,
        0xad4b_0010, // release HALT
        0x8d4c_0018, // CPU sees same busy indicator
        0x8d4d_0000, // active SP pointer
        0x8d4e_0018, // idle 25 CPU retirements after the RSP's write
        0x8d4f_0000, // advanced SP pointer
        0x8d10_0000, // RSP previously observed BUSY = 1
        0x8d11_0008, // DMA wrote the authored RDRAM word
    ];
    // The beat lands 25 CPU ticks after the RSP's length write.
    let words = with_nops(&words, &[(30, 23)]);
    let mut machine = fixture(&words);
    run(&mut machine, 28);
    assert_eq!(
        machine.run_rsp(8),
        Some(RspRunReport {
            exit: RspExit::Break,
            retired: 8
        })
    );
    assert_eq!(machine.observe_cpu().time.ticks(), 28);
    run(&mut machine, 6 + 23);
    let cpu = machine.observe_cpu();
    for (reg, value) in [(12, 1), (13, 8), (14, 0), (15, 16), (16, 1), (17, 0x5555)] {
        assert_eq!(cpu.register(reg), Some(value), "r{reg}");
    }
}

#[test]
fn cpu_and_rsp_writes_to_dma_status_mirrors_leave_the_active_and_queued_dma_intact() {
    use pinch64_core::{RspExit, RspRunReport};

    // Expose the documented read-only SP DMA registers to both processors.
    let ucode = [
        0x4080_2800u32, // mtc0 zero, c5 (FULL)
        0x4080_3000,    // mtc0 zero, c6 (BUSY)
        0x4002_2800,    // mfc0 r2, c5
        0x4003_3000,    // mfc0 r3, c6
        0xac02_0080,    // record both readbacks outside the DMA targets
        0xac03_0084,
        0x0000_000d, // break
    ];
    let mut words = vec![
        0x3c08_a404, // t0 = SP registers
        0x3c09_a000, // t1 = uncached RDRAM
        0x3c0a_a400, // t2 = SP memory
    ];
    for (index, instruction) in ucode.into_iter().enumerate() {
        words.extend([
            0x3c0b_0000 | (instruction >> 16),
            0x356b_0000 | (instruction & 0xffff),
            0xad4b_1000 | (4 * index as u32),
        ]);
    }
    words.extend([
        0x240b_ffff,
        0xad0b_0014, // attempt to set idle FULL
        0xad0b_0018, // attempt to set idle BUSY
        0x8d10_0014,
        0x8d11_0018,
        0x240b_5a11,
        0xad2b_0310, // payload for the chained DMA
        0xad00_0000, // first transfer's DMEM address
        0x240b_0300,
        0xad0b_0004,
        0x240b_003f,
        0xad0b_0008, // start 64 bytes RDRAM -> DMEM
    ]);
    // A 25-tick start, then seven intervals: six of two ticks and one of one.
    let first_finished = words.len() - 1 + 25 + 13;
    words.extend([
        0x240b_0010,
        0xad0b_0000,
        0x240b_0400,
        0xad0b_0004,
        0xad00_000c, // queue one beat from DMEM + $10 to RDRAM $400
        0xad00_0014, // attempt to clear FULL while both transfers are pending
        0xad00_0018, // attempt to clear BUSY
        0x8d12_0014,
        0x8d13_0018,
        0x240b_0001,
        0xad0b_0010, // release RSP HALT
    ]);
    let released = words.len() as u64;
    // The queued one-beat transfer's beat follows 19 ticks after the first
    // transfer's single row began.
    words.resize(first_finished + 5, 0);
    words.extend([
        0x8d54_0080, // RSP readback of FULL
        0x8d55_0084, // RSP readback of BUSY
        0x8d16_0014, // final FULL
        0x8d17_0018, // final BUSY
        0x8d38_0400, // committed chained DMA word
    ]);

    let mut machine = fixture(&words);
    run(&mut machine, released);
    let snapshot = machine.snapshot();
    let mut final_digest = None;
    for _ in 0..2 {
        machine.restore(&snapshot);
        assert_eq!(
            machine.run_rsp(ucode.len() as u64),
            Some(RspRunReport {
                exit: RspExit::Break,
                retired: ucode.len() as u64,
            })
        );
        assert_eq!(machine.observe_cpu().time.ticks(), released);
        assert_eq!(machine.observe_word(PhysicalAddress(0x400)), Some(0));
        run(&mut machine, words.len() as u64 - released);
        let cpu = machine.observe_cpu();
        for (register, expected) in [
            (16, 0),
            (17, 0), // CPU idle mirrors
            (18, 1),
            (19, 1), // CPU active and queued mirrors
            (20, 1),
            (21, 1), // RSP mirrors at the same clock coordinate
            (22, 0),
            (23, 0),      // CPU final mirrors
            (24, 0x5a11), // expected order of DMA data dependencies
        ] {
            assert_eq!(cpu.register(register), Some(expected), "r{register}");
        }
        let digest = machine.state_digest();
        assert_eq!(*final_digest.get_or_insert(digest), digest);
    }
}

#[test]
fn absent_rdram_supplies_zero_without_aliasing_populated_rdram() {
    let mut words = vec![
        0x3c08_a400, // t0 = SP memory
        0x3c09_a404, // t1 = SP registers
        0x3c0a_a000, // t2 = uncached RDRAM
        0x240b_57ab,
        0xad0b_1000, // seed both ends of IMEM and a DMEM control
        0xad0b_1ffc,
        0xad0b_0000,
        0xad4b_2000, // populated RDRAM at the same low address
        0x240b_1000,
        0xad2b_0000,
        0x3c0b_0080,
        0x356b_2000,
        0xad2b_0004,
        0x240b_0fff,
        0xad2b_0008, // the authenticated IPL3 clear geometry
    ];
    // Padding covers a 25-tick start and 511 intervals of at most two ticks.
    words.extend([0; 23 + 1023]);
    words.extend([
        0x8d2c_0018,
        0x8d0d_1000,
        0x8d0e_1ffc,
        0x8d0f_0000,
        0x8d50_2000,
        0x8d31_0000,
        0x8d32_0004,
    ]);
    let mut machine = fixture(&words);
    run(&mut machine, words.len() as u64);
    let cpu = machine.observe_cpu();
    for (reg, value) in [
        (12, 0),
        (13, 0),
        (14, 0),
        (15, 0x57ab),
        (16, 0x57ab),
        (17, 0x1000),
        (18, 0x0080_3000),
    ] {
        assert_eq!(cpu.register(reg), Some(value), "r{reg}");
    }
}
