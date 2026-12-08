// SPDX-License-Identifier: GPL-3.0-or-later

//! Cartridge VI registers, line counter, interrupt and field starts.
//!
//! Register widths and the line model come from the pinned ares comparator
//! (`ares/n64/vi/io.cpp` and `vi.cpp` at 99a40a48677075c4b6b120ef69c656fe48fbed98).
//! The NTSC presets are libdragon's `vi_ntsc_p` and `vi_ntsc_i`
//! (`src/vi.h` at e356bf3f56f7afbf7e5246329562f145965cfdfc). A blank VI checks
//! its type every 0x800 video clocks. An active line lasts H_SYNC + 1 clocks,
//! except line 1, which uses the selected H_SYNC_LEAP value (0xc15 here).
//! Guest time converts video clocks to CPU ticks by the ceiling of
//! `clocks * 93,750,000 / 48,681,818`.

use pinch64_core::{
    Access, CartridgeImage, ExecutionExit, GuestTime, Machine, PhysicalAddress, RunReport,
    RunRequest, VirtualAddress,
};

const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_b000_1000);
/// The first blank check (0x800 clocks) sees the type written at tick 24.
const FIRST_LINE_CLOCK: u64 = 0x800;
/// Lines 1 (3093 clocks) and 2..=262 plus 0 (3094 clocks each).
const PROGRESSIVE_FIELD_CLOCKS: u64 = 3093 + 262 * 3094;
/// Hand-computed ceilings of the conversion above.
const FIRST_LINE_TICK: u64 = 3944;
const FIRST_FIELD_START_TICK: u64 = 105_234;
const SECOND_FIELD_START_TICK: u64 = 1_672_274;
const SECOND_INTERRUPT_TICK: u64 = 1_570_984;

fn ticks(clocks: u64) -> u64 {
    (u128::from(clocks) * 93_750_000).div_ceil(48_681_818) as u64
}

/// Program the preset, select V_INTR 2 and start 16-bit output at tick 24.
fn preset(v_sync: u32, v_video: u32) -> Vec<u32> {
    vec![
        0x3c08_a440, // lui t0, $a440 (VI)
        0x3c09_03e5, // lui t1, $03e5
        0x3529_2239, // ori t1, t1, $2239
        0xad09_0014, // sw t1, VI_BURST
        0x3409_0000 | v_sync,
        0xad09_0018, // sw t1, VI_V_SYNC
        0x3409_0c15, // ori t1, zero, $c15
        0xad09_001c, // sw t1, VI_H_SYNC
        0x3c09_0c15, // lui t1, $0c15
        0x3529_0c15, // ori t1, t1, $0c15
        0xad09_0020, // sw t1, VI_H_SYNC_LEAP
        0x3c09_006c, // lui t1, $006c
        0x3529_02ec, // ori t1, t1, $02ec
        0xad09_0024, // sw t1, VI_H_VIDEO
        0x3c09_0000 | v_video >> 16,
        0x3529_0000 | v_video & 0xffff,
        0xad09_0028, // sw t1, VI_V_VIDEO
        0x3c09_000e, // lui t1, $000e
        0x3529_0204, // ori t1, t1, $0204
        0xad09_002c, // sw t1, VI_V_BURST
        0x3409_0002, // ori t1, zero, 2
        0xad09_000c, // sw t1, VI_V_INTR
        0x3409_3002, // ori t1, zero, pixel advance 3 | 16-bit
        0xad09_0000, // sw t1, VI_CTRL (tick 24)
    ]
}

/// Poll V_CURRENT into s0 and MI_INTERRUPT into s1 until RAM word 0x100 is
/// nonzero, then blank the VI and keep polling.
fn polling_program() -> Vec<u32> {
    let mut words = preset(0x20d, 0x0025_01ff);
    words.extend([
        0x3c0a_a430, // lui t2, $a430 (MI)
        0x3c0b_a000, // lui t3, $a000
        0x8d10_0010, // loop: lw s0, VI_V_CURRENT (ticks 27 + 5n)
        0x8d51_0008, // lw s1, MI_INTERRUPT
        0x8d6c_0100, // lw t4, $100(t3)
        0x1180_fffc, // beq t4, zero, loop
        0x0000_0000,
        0xad00_0000, // sw zero, VI_CTRL
        0x8d10_0010, // blank: lw s0, VI_V_CURRENT
        0x8d51_0008, // lw s1, MI_INTERRUPT
        0x1000_fffd, // beq zero, zero, blank
        0x0000_0000,
    ]);
    words
}

fn cartridge(words: &[u32]) -> CartridgeImage {
    let mut rom = vec![0; 0x1000];
    rom[..4].copy_from_slice(&0x8037_1240u32.to_be_bytes());
    rom.extend(words.iter().flat_map(|word| word.to_be_bytes()));
    CartridgeImage::from_bytes(rom).unwrap()
}

fn load(words: &[u32]) -> Machine {
    Machine::load_cartridge_test_program(cartridge(words), ENTRY).unwrap()
}

fn run_until(machine: &mut Machine, tick: u64) {
    let retired = tick - machine.observe_cpu().time.retired();
    assert_eq!(
        machine.run(RunRequest {
            stop_at: None,
            instruction_budget: retired,
            event_at: None,
        }),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired
        }
    );
}

/// Progressive line number in effect after the tick `tick` (and its line start).
fn progressive_line(tick: u64) -> u32 {
    if tick < ticks(FIRST_LINE_CLOCK) {
        return 0;
    }
    let mut start = FIRST_LINE_CLOCK;
    let mut line = 1;
    loop {
        let duration = if line == 1 { 3093 } else { 3094 };
        if ticks(start + duration) > tick {
            return line;
        }
        start += duration;
        line = (line + 1) % 263;
    }
}

#[test]
fn hand_computed_ticks_match_the_documented_conversion() {
    assert_eq!(ticks(FIRST_LINE_CLOCK), FIRST_LINE_TICK);
    let field_start = FIRST_LINE_CLOCK + 3093 + 16 * 3094;
    assert_eq!(ticks(field_start), FIRST_FIELD_START_TICK);
    assert_eq!(
        ticks(field_start + PROGRESSIVE_FIELD_CLOCKS),
        SECOND_FIELD_START_TICK
    );
    assert_eq!(
        ticks(FIRST_LINE_CLOCK + PROGRESSIVE_FIELD_CLOCKS),
        SECOND_INTERRUPT_TICK
    );
}

#[test]
fn registers_keep_their_field_widths_and_mirror_every_64_bytes() {
    let mut words = vec![
        0x3c08_a440, // lui t0, $a440
        0x3c0b_a000, // lui t3, $a000
        0x8d02_000c, // lw v0, VI_V_INTR before any write
        0x2409_ffff, // addiu t1, zero, -1
    ];
    for register in 0..14u32 {
        let offset = 4 * register;
        words.extend([
            0xad09_0000 | offset, // sw t1, register
            0x8d0a_0000 | offset, // lw t2, register
            0xad6a_0100 | offset, // sw t2, $100 + offset(t3)
        ]);
    }
    words.extend([
        0x3c0c_a44f, // lui t4, $a44f
        0x8d83_ffc4, // lw v1, $a44effc4 (VI_ORIGIN mirror)
        0x8d04_0038, // lw a0, VI offset $38
        0x0000_0000,
    ]);
    let mut machine = load(&words);
    let stores = 4 + 3 * 14 + 2;
    run_until(&mut machine, stores as u64);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(2), Some(0x100), "comparator power-on V_INTR");
    assert_eq!(cpu.register(3), Some(0x00ff_ffff));

    // ares io.cpp field widths, plus libdragon's VI_CTRL dedither bit 16.
    // A V_CURRENT store only acknowledges; the blank counter reads zero.
    let expected = [
        0x0001_ffff,
        0x00ff_ffff,
        0x0000_0fff,
        0x0000_03ff,
        0,
        0x3fff_ffff,
        0x0000_03ff,
        0x001f_0fff,
        0x0fff_0fff,
        0x03ff_03ff,
        0x03ff_03ff,
        0x03ff_03ff,
        0x0fff_0fff,
        0x0fff_0fff,
    ];
    for (register, value) in expected.into_iter().enumerate() {
        assert_eq!(
            machine.observe_word(PhysicalAddress(0x100 + 4 * register as u32)),
            Some(value),
            "register {register}"
        );
    }
    assert_eq!(machine.video_registers(), Some(expected));

    let before = machine.state_digest();
    assert_eq!(
        machine.run(RunRequest {
            stop_at: None,
            instruction_budget: 1,
            event_at: None,
        }),
        RunReport {
            exit: ExecutionExit::UnsupportedAddress {
                address: VirtualAddress(0xffff_ffff_a440_0038),
                access: Access::Load,
            },
            retired: 0
        }
    );
    assert_eq!(machine.state_digest(), before);
}

#[test]
fn guest_reads_follow_the_line_counter_and_interrupt_line() {
    let mut machine = load(&polling_program());
    // Each polling iteration reads V_CURRENT at tick 27 + 5n and MI_INTERRUPT
    // one tick later. A read observes the lines started before its tick.
    for stop in [
        FIRST_LINE_TICK - 1,
        FIRST_LINE_TICK + 3,
        FIRST_LINE_TICK + 6000,
        FIRST_FIELD_START_TICK + 5,
        500_000,
        SECOND_INTERRUPT_TICK - 4,
        SECOND_INTERRUPT_TICK + 5,
    ] {
        run_until(&mut machine, stop);
        let read = stop - (stop - 27) % 5;
        let mi_read = stop - (stop - 28) % 5;
        let cpu = machine.observe_cpu();
        assert_eq!(
            cpu.register(16),
            Some(u64::from(2 * progressive_line(read - 1))),
            "V_CURRENT read at tick {read}"
        );
        // V_INTR 2 matches line 1. Nothing acknowledges, so MI stays raised.
        let raised = mi_read > FIRST_LINE_TICK;
        assert_eq!(cpu.register(17), Some(if raised { 8 } else { 0 }));
    }
}

#[test]
fn run_to_field_stops_at_each_active_image_start() {
    let mut machine = load(&polling_program());
    assert_eq!(
        machine.run_to_field(FIRST_FIELD_START_TICK),
        Some(RunReport {
            exit: ExecutionExit::EventDue {
                at: GuestTime::from_retired(FIRST_FIELD_START_TICK)
            },
            retired: FIRST_FIELD_START_TICK
        })
    );
    // V_VIDEO starts at half-line 0x25, so line 18.
    let registers = machine.video_registers().unwrap();
    assert_eq!(registers[4], 36);
    assert_eq!(registers[0], 0x3002);

    let budget = SECOND_FIELD_START_TICK - FIRST_FIELD_START_TICK;
    assert_eq!(
        machine.run_to_field(budget - 1),
        Some(RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: budget - 1
        })
    );
    assert_eq!(
        machine.run_to_field(1),
        Some(RunReport {
            exit: ExecutionExit::EventDue {
                at: GuestTime::from_retired(SECOND_FIELD_START_TICK)
            },
            retired: 1
        })
    );

    // A blank VI holds the counter at zero and starts no fields.
    machine
        .record_test_write(PhysicalAddress(0x103), 1)
        .unwrap();
    let blank_check = ticks(FIRST_LINE_CLOCK + 2 * PROGRESSIVE_FIELD_CLOCKS) + 6000;
    let report = machine.run_to_field(blank_check).unwrap();
    assert_eq!(report.exit, ExecutionExit::BudgetExhausted);
    assert_eq!(machine.video_registers().unwrap()[4], 0);
    assert_eq!(machine.observe_cpu().register(16), Some(0));
}

#[test]
fn restore_with_a_pending_interrupt_continues_identically() {
    let mut original = load(&polling_program());
    run_until(&mut original, FIRST_LINE_TICK + 50_000);
    let snapshot = original.snapshot();
    let digest = original.state_digest();

    let mut restored = load(&polling_program());
    run_until(&mut restored, 1000);
    restored.restore(&snapshot);
    assert_eq!(restored.state_digest(), digest);

    for machine in [&mut original, &mut restored] {
        assert_eq!(
            machine.run_to_field(u64::MAX).unwrap().exit,
            ExecutionExit::EventDue {
                at: GuestTime::from_retired(FIRST_FIELD_START_TICK)
            }
        );
        assert_eq!(machine.observe_cpu().register(17), Some(8));
    }
    assert_eq!(original.state_digest(), restored.state_digest());
    assert_ne!(original.state_digest(), digest);
}

#[test]
fn interrupt_enters_the_guest_vector_and_a_v_current_store_acknowledges() {
    let mut words = preset(0x20d, 0x0025_01ff);
    words.extend([
        0x3c0a_a430, // lui t2, $a430 (MI)
        0x3409_0080, // ori t1, zero, MI mask set VI
        0xad49_000c, // sw t1, MI_MASK
        0x3409_0401, // ori t1, zero, IM2 | IE
        0x4089_6000, // mtc0 t1, Status
        0x1000_ffff, // idle: beq zero, zero, idle
        0x0000_0000,
    ]);
    let mut machine = load(&words);
    let handler = [
        0x8d52_0008u32, // lw s2, MI_INTERRUPT
        0xad00_0010,    // sw zero, VI_V_CURRENT (acknowledge)
        0x8d53_0008,    // lw s3, MI_INTERRUPT
        0x2694_0001,    // addiu s4, s4, 1
        0x4200_0018,    // eret
    ];
    for (offset, byte) in handler
        .iter()
        .flat_map(|word| word.to_be_bytes())
        .enumerate()
    {
        machine
            .record_test_write(PhysicalAddress(0x180 + offset as u32), byte)
            .unwrap();
    }
    let run = |machine: &mut Machine, budget| {
        machine.run(RunRequest {
            stop_at: None,
            instruction_budget: budget,
            event_at: None,
        })
    };
    for (count, tick) in [(1, FIRST_LINE_TICK), (2, SECOND_INTERRUPT_TICK)] {
        let report = run(&mut machine, u64::MAX);
        assert_eq!(report.exit, ExecutionExit::InterruptDelivered);
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.time, GuestTime::from_retired(tick));
        assert_eq!(cpu.pc, VirtualAddress(0xffff_ffff_8000_0180));
        assert_eq!(run(&mut machine, 5).exit, ExecutionExit::BudgetExhausted);
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(18), Some(8), "VI source raised");
        assert_eq!(cpu.register(19), Some(0), "acknowledged");
        assert_eq!(cpu.register(20), Some(count));
    }
}

#[test]
fn interlaced_fields_alternate_parity_and_length() {
    // vi_ntsc_i: V_SYNC 0x20c and V_VIDEO start 0x23, so line 17.
    let mut machine = load(&polling_program_with(0x20c, 0x0023_01fd));
    let first = FIRST_LINE_CLOCK + 3093 + 15 * 3094;
    // Field 0 has 263 lines; field 1 wraps one line earlier.
    let starts = [first, first + 813_721, first + 813_721 + 810_627];
    for (index, clocks) in starts.into_iter().enumerate() {
        let report = machine.run_to_field(u64::MAX).unwrap();
        assert_eq!(
            report.exit,
            ExecutionExit::EventDue {
                at: GuestTime::from_retired(ticks(clocks))
            }
        );
        let field = index as u32 & 1;
        assert_eq!(machine.video_registers().unwrap()[4], 34 | field);
    }
}

fn polling_program_with(v_sync: u32, v_video: u32) -> Vec<u32> {
    let mut words = polling_program();
    words.splice(..24, preset(v_sync, v_video));
    words
}

#[test]
fn state_digest_covers_vi_registers() {
    let words = [
        0x3c08_a440, // lui t0, $a440
        0x3c0b_a000, // lui t3, $a000
        0x8d69_0100, // lw t1, $100(t3)
        0xad09_0004, // sw t1, VI_ORIGIN
        0xad60_0100, // sw zero, $100(t3)
        0x3409_0000, // ori t1, zero, 0
        0x0000_0000,
    ];
    let digests = [0u8, 8].map(|origin| {
        let mut machine = load(&words);
        machine
            .record_test_write(PhysicalAddress(0x103), origin)
            .unwrap();
        run_until(&mut machine, 6);
        assert_eq!(machine.observe_word(PhysicalAddress(0x100)), Some(0));
        assert_eq!(machine.video_registers().unwrap()[1], u32::from(origin));
        machine.state_digest()
    });
    assert_ne!(digests[0], digests[1]);
}
