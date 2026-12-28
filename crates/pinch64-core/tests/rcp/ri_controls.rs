// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    Access, CartridgeImage, ExecutionExit, Machine, PhysicalAddress, RunReport, RunRequest,
    VirtualAddress,
};

const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_b000_1000);

fn load(words: &[u32]) -> Machine {
    let mut image = vec![0; 0x1000 + 4 * words.len()];
    image[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    for (bytes, word) in image[0x1000..].as_chunks_mut::<4>().0.iter_mut().zip(words) {
        *bytes = word.to_be_bytes();
    }
    Machine::load_cartridge_test_program(CartridgeImage::from_bytes(image).unwrap(), ENTRY).unwrap()
}

fn run(machine: &mut Machine, budget: u64) -> RunReport {
    machine.run(RunRequest {
        stop_at: None,
        instruction_budget: budget,
        event_at: None,
    })
}

#[test]
fn ri_cold_controls_read_back_programming_through_the_documented_mirrors() {
    // N64brew RI rev. 5302: MODE holds STOP_R, STOP_T and OP_MODE.
    // CONFIG holds AutoCC and CC[5:0]; SELECT holds only TX/RX timings.
    // Libdragon tests SELECT=0 on cold boot. It later programs 0x14.
    let initial = [
        0x3c08_a470, // lui t0, $a470
        0x3c0a_a47f, // lui t2, $a47f
        0x354a_ffe0, // ori t2, t2, $ffe0, final RI mirror
        0x8d02_000c, // lw v0, RI_SELECT(t0), cold
        0x8d03_0000, // lw v1, RI_MODE(t0), both stop gates
        0x8d04_0004, // lw a0, RI_CONFIG(t0)
        0x3409_ff42, // ori t1, zero, $ff42, configuration with undefined bits
        0xad49_0004, // sw t1, RI_CONFIG mirror(t2)
        0x3409_ff14, // ori t1, zero, $ff14, selector with undefined bits
        0xad09_000c, // sw t1, RI_SELECT(t0)
        0x3409_aaae, // ori t1, zero, $aaae, standard mode
        0xad49_0000, // sw t1, RI_MODE mirror(t2)
    ];
    let after = [
        0x8d05_0004, // lw a1, RI_CONFIG(t0)
        0x8d46_000c, // lw a2, RI_SELECT mirror(t2)
        0x8d07_0000, // lw a3, RI_MODE(t0)
        0xad00_0000, // sw zero, RI_MODE(t0), program reset mode
        0x8d4b_0000, // lw t3, RI_MODE mirror(t2)
        0x8d4c_000c, // lw t4, RI_SELECT mirror(t2), retained
    ];
    let mut machine = load(&[initial.as_slice(), &after].concat());
    assert_eq!(
        run(&mut machine, initial.len() as u64),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: initial.len() as u64,
        }
    );
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(2), Some(0));
    assert_eq!(cpu.register(3), Some(0x0c));
    assert_eq!(cpu.register(4), Some(0));
    let snapshot = machine.snapshot();
    let saved = machine.state_digest();
    for _ in 0..2 {
        assert_eq!(
            run(&mut machine, after.len() as u64).exit,
            ExecutionExit::BudgetExhausted
        );
        let cpu = machine.observe_cpu();
        for (register, expected) in [(5, 0x42), (6, 0x14), (7, 0x0e), (11, 0), (12, 0x14)] {
            assert_eq!(cpu.register(register), Some(expected), "r{register}");
        }
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&snapshot);
        assert_eq!(machine.state_digest(), saved);
    }
}

#[test]
fn ri_refresh_reads_programmed_fields_through_mirrors_and_replays() {
    // N64brew RI rev. 5302 defines bits 22:0. A two-chip libdragon
    // initialization enables optimized automatic refresh with mask 3,
    // dirty delay 54 and clean delay 52.
    let prefix = [
        0x3c08_a470, // lui t0, $a470
        0x3c0a_a47f, // lui t2, $a47f
        0x354a_ffe0, // ori t2, t2, $ffe0, final RI mirror
        0x8d02_0010, // lw v0, RI_REFRESH(t0), cold
        0x3c09_001e, // lui t1, $001e
        0x3529_3634, // ori t1, t1, $3634
        0xad09_0010, // sw t1, RI_REFRESH(t0)
        0x8d43_0010, // lw v1, RI_REFRESH mirror(t2)
    ];
    let suffix = [
        0x8d4b_0010, // lw t3, read saved RI_REFRESH before changing it
        0x3c09_ffff, // lui t1, $ffff, including undefined bits
        0x3529_cafe, // ori t1, t1, $cafe
        0xad49_0010, // sw t1, RI_REFRESH mirror(t2)
        0x8d04_0010, // lw a0, RI_REFRESH(t0)
        0x9145_0011, // lbu a1, byte containing the bank and enable fields
        0x9506_0012, // lhu a2, the two delay fields
        0xa506_0012, // sh a2, the zero-extended delays are the full device word
        0x8d07_0010, // lw a3, RI_REFRESH(t0)
    ];
    let mut machine = load(&[prefix.as_slice(), &suffix].concat());
    assert_eq!(
        run(&mut machine, prefix.len() as u64),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: prefix.len() as u64,
        }
    );
    assert_eq!(machine.observe_cpu().register(2), Some(0));
    assert_eq!(machine.observe_cpu().register(3), Some(0x001e_3634));
    let snapshot = machine.snapshot();
    let mut end = None;
    for _ in 0..2 {
        assert_eq!(
            run(&mut machine, suffix.len() as u64),
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: suffix.len() as u64,
            }
        );
        let cpu = machine.observe_cpu();
        for (register, expected) in [
            (4, 0x007f_cafe),
            (5, 0x7f),
            (6, 0xcafe),
            (7, 0xcafe),
            (11, 0x001e_3634),
        ] {
            assert_eq!(cpu.register(register), Some(expected), "r{register}");
        }
        let digest = machine.state_digest();
        assert_eq!(*end.get_or_insert(digest), digest);
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&snapshot);
    }
}

#[test]
fn automatic_refresh_keeps_ticking_while_the_vi_beam_is_stopped() {
    // Accu64 #1230 sees alternating BANK with VI_CONTROL zero at both
    // H_SYNC values. Compare the nominal line cadence, including a CPU
    // read on each edge before the device update. Real polls can see
    // longer intervals.
    for total in [1023, 2047] {
        let mut words = vec![
            0x3c08_a470, // RI
            0x3c09_a440, // VI
            0x340a_0000 | total,
            0xad2a_001c, // VI_H_SYNC
            0x3c0a_001e,
            0x354a_3634,
            0xad0a_0010, // RI_REFRESH with EN, OPT and bank 0
        ];
        let edges: [u64; 9] = std::array::from_fn(|index| {
            let clocks = 2048 + index as u64 * u64::from(total + 1);
            (clocks * 93_750_000).div_ceil(48_681_818)
        });
        for edge in edges {
            words.resize(edge as usize - 1, 0);
            words.extend([0x8d02_0010, 0x8d03_0030]); // RI_REFRESH and mirror
        }
        let mut machine = load(&words);
        let mut before = 0x001e_3634;
        for edge in edges {
            let budget = edge + 1 - machine.observe_cpu().time.ticks();
            assert_eq!(run(&mut machine, budget).retired, budget);
            let cpu = machine.observe_cpu();
            assert_eq!(cpu.register(2), Some(before), "before {edge}");
            before ^= 1 << 16;
            assert_eq!(cpu.register(3), Some(before), "after {edge}");
            assert_eq!(machine.video_registers().unwrap()[4], 0);
        }
    }
}

#[test]
fn current_load_reads_mode_and_select_bits_through_ri_mirrors() {
    // N64brew RI rev. 5302 and pinned ares describe the mixed readback.
    let prefix = [
        0x3c08_a470, // t0 = RI base
        0x3c0a_a47f,
        0x354a_ffe0, // t2 = final RI mirror
        0x8d02_0008, // v0 = reset value with STOP_R set
        0x3409_0014,
        0xad49_000c, // program TSEL[0] through the mirror
        0x8d43_0008, // v1 = STOP_R | TSEL[0] | 6
    ];
    let suffix = [
        0x3409_0002,
        0xad09_0000, // clear STOP_R
        0x9144_000b, // lbu a0, low lane of the mirrored register
        0xad00_000c, // clear TSEL[0]
        0x9505_000a, // lhu a1, low halfword of the base register
        0x3409_0008,
        0xad49_0000, // set STOP_R with TSEL[0] still clear
        0x3409_007e,
        0xad49_0008, // the write still strobes RI_CONFIG, regardless of data
        0x8d06_0008, // a2 = readback derived from mode and select, not the store value
    ];
    let mut machine = load(&[prefix.as_slice(), &suffix].concat());
    let retired = prefix.len() as u64;
    assert_eq!(
        run(&mut machine, retired),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired
        }
    );
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(2), Some(0x0e));
    assert_eq!(cpu.register(3), Some(0x1e));
    let snapshot = machine.snapshot();
    let mut digest = None;
    for _ in 0..2 {
        machine.restore(&snapshot);
        let retired = suffix.len() as u64;
        assert_eq!(
            run(&mut machine, retired),
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired
            }
        );
        let cpu = machine.observe_cpu();
        for (register, expected) in [(4, 0x16), (5, 0x06), (6, 0x0e)] {
            assert_eq!(cpu.register(register), Some(expected), "r{register}");
        }
        let current = machine.state_digest();
        assert_eq!(*digest.get_or_insert(current), current);
    }
}

#[test]
fn current_load_latches_the_configured_source_and_ignores_store_data() {
    let words = [
        0x3c08_a470, // lui t0, $a470
        0x3c0c_a000, // lui t4, $a000
        0x3c0b_a47f, // lui t3, $a47f
        0x356b_ffe0, // ori t3, t3, $ffe0, final RI mirror
        0x8d89_0100, // lw t1, config
        0x8d8a_0104, // lw t2, ignored command data
        0xad09_0004, // sw t1, RI_CONFIG(t0)
        0xad6a_0008, // sw t2, RI_CURRENT_LOAD mirror(t3)
        0xad00_0004, // sw zero, RI_CONFIG(t0)
        0x0000_4825, // or t1, zero, zero
        0x0000_5025, // or t2, zero, zero
    ];
    let digest = |config, data| {
        let mut machine = load(&words);
        for (offset, byte) in [(0x103, config), (0x107, data)] {
            machine
                .record_test_write(PhysicalAddress(offset), byte)
                .unwrap();
        }
        assert_eq!(run(&mut machine, 8).retired, 8);
        let snapshot = machine.snapshot();
        let loaded = machine.state_digest();
        let mut complete = None;
        for _ in 0..2 {
            assert_eq!(run(&mut machine, 3).retired, 3);
            for offset in [0x103, 0x107] {
                machine
                    .record_test_write(PhysicalAddress(offset), 0)
                    .unwrap();
            }
            // Guest RAM, registers and staging CONFIG now match across runs.
            let fingerprint = machine.state_digest();
            assert_eq!(*complete.get_or_insert(fingerprint), fingerprint);
            machine = Machine::new(VirtualAddress(0));
            machine.restore(&snapshot);
            assert_eq!(machine.state_digest(), loaded);
        }
        complete.unwrap()
    };
    let manual = digest(0x0c, 0);
    assert_eq!(manual, digest(0x0c, 0x8a));
    assert_ne!(manual, digest(0x2d, 0));
    let automatic = digest(0x40, 0);
    assert_eq!(automatic, digest(0x7f, 0xed));
    assert_ne!(manual, automatic);
}

#[test]
fn doubleword_current_load_read_exits_before_effects() {
    let mut machine = load(&[0x3c08_a470, 0xdd02_0008]); // ld v0, RI_CURRENT_LOAD(t0)
    assert_eq!(run(&mut machine, 1).retired, 1);
    let before = machine.state_digest();
    assert_eq!(
        run(&mut machine, 1),
        RunReport {
            exit: ExecutionExit::UnsupportedAddress {
                address: VirtualAddress(0xffff_ffff_a470_0008),
                access: Access::Load,
            },
            retired: 0,
        }
    );
    assert_eq!(machine.state_digest(), before);
}

const DELAY_SETUP: [u32; 14] = [
    0x3c08_a470, // lui t0, $a470, RI
    0x3c09_a430, // lui t1, $a430, MI
    0x3c0a_a3f8, // lui t2, $a3f8, broadcast
    0x340b_0040, // configure AutoCC
    0xad0b_0004,
    0xad00_0008, // strobe RI_CURRENT_LOAD
    0x340b_0014, // select the documented receive/transmit modes
    0xad0b_000c,
    0x340b_000e, // select standard mode
    0xad0b_0000,
    0x340b_010f, // arm 16-byte MI Repeat
    0xad2b_0000,
    0x3c0c_1808, // half-rotated Delay word at the VR4300 bus boundary
    0x358c_2838,
];

#[test]
fn refresh_bank_and_addressed_ref_row_pause_and_resume_together() {
    // Accu64 #1231. Observe the first enabled chip through MI Upper,
    // running a progressive beam with both display windows closed.
    let mut words = DELAY_SETUP.to_vec();
    words.extend([
        0xad4c_0008, // broadcast Delay
        0x3c0d_0600,
        0x35ad_0300,
        0xad4d_0014, // mark the row-number bits separately from BANK
        0x3c0d_4600,
        0xad4d_000c, // enable the chips
        0x3c0e_a3f0, // first chip
        0x3c0f_a440, // VI
        0x240d_020d,
        0xaded_0018, // VI_V_SYNC = 525
        0x240d_03ff,
        0xaded_001c, // VI_H_SYNC = 1023
        0x3c0d_03ff,
        0x35ad_03ff,
        0xaded_0020, // VI_LEAP
        0x240d_0002,
        0xaded_0000, // VI_CONTROL
        0x3c0d_001a,
        0x35ad_3634,
        0xad0d_0010, // automatic refresh, OPT clear
        0x240b_2000,
        0xad2b_0000, // set MI Upper
    ]);
    // One word per tick. The VI_CONTROL store at tick 30 (video clock 15)
    // starts line 0, so HSYNCs fall every 1024 clocks from clock 1039:
    // ticks 2001, 3973, 5945, ... 47_357, 49_329.
    words.resize(2100, 0);
    words.extend([
        0x8d02_0010, // first refresh
        0x8dc3_0014, // addressed REF_ROW
        0x3c0b_0002,
        0x004b_6026, // xor t4, v0, t3: clear EN only
        0xad0c_0010,
    ]);
    let paused_at = words.len();
    words.resize(4100, 0); // just past the first disabled HSYNC
    words.extend([0x8d10_0010, 0x8dd1_0014]);
    words.resize(46_100, 0); // hold through 22,000 Count
    words.extend([
        0x8d04_0010,
        0x8dc5_0014,
        0xad02_0010, // restore EN
    ]);
    // One horizontal period later. The beam continued during the hold.
    words.resize(48_072, 0);
    words.extend([0x8d06_0010, 0x8dc7_0014]);
    let mut machine = load(&words);
    let first = paused_at as u64;
    let remaining = (words.len() - paused_at) as u64;
    assert_eq!(run(&mut machine, first).retired, first);
    let paused = pinch64_core::Snapshot::from_bytes(&machine.snapshot_bytes(), &machine).unwrap();
    let finish = |machine: &mut Machine| {
        assert_eq!(run(machine, remaining).retired, remaining);
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(2), Some(0x001b_3634));
        assert_eq!(cpu.register(3), Some(0x0608_0300));
        assert_eq!(cpu.register(16), Some(0x0019_3634));
        assert_eq!(cpu.register(17), cpu.register(3));
        assert_eq!(cpu.register(4), cpu.register(16));
        assert_eq!(cpu.register(5), cpu.register(3));
        assert_eq!(cpu.register(6), Some(0x001a_3634));
        assert_eq!(cpu.register(7), Some(0x0600_0300));
        machine.state_digest()
    };
    let end = finish(&mut machine);
    machine.restore(&paused);
    assert_eq!(finish(&mut machine), end);
}

#[test]
fn delay_broadcast_programs_the_cold_bus_and_consumes_repeat_after_restore() {
    let mut machine = load(
        &[
            DELAY_SETUP.as_slice(),
            &[
                0xad4c_0488, // broadcast Delay in a register mirror
                0x8d22_0000, // read MI_MODE after the broadcast
                0x3c0c_2838, // unrotated write once WriteDelay is one cycle
                0x358c_1808,
                0xad4c_0008,
            ],
        ]
        .concat(),
    );
    assert_eq!(run(&mut machine, 14).retired, 14);
    let before = machine.snapshot();
    let mut after = None;
    for _ in 0..2 {
        assert_eq!(run(&mut machine, 5).retired, 5);
        assert_eq!(machine.observe_cpu().register(2), Some(0x0f));
        let digest = machine.state_digest();
        assert_eq!(*after.get_or_insert(digest), digest);
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&before);
    }
}

#[test]
fn uncovered_delay_writes_preserve_repeat_and_the_bus_state() {
    for (setup_index, replacement, store, address) in [
        (10, 0x340b_010e, 0xad4c_0008, 0xffff_ffff_a3f8_0008), // repeat too short
        (5, 0, 0xad4c_0008, 0xffff_ffff_a3f8_0008),            // current unloaded
        (2, 0x3c0a_a3f0, 0xad4c_0008, 0xffff_ffff_a3f0_0008),  // unicast
        (2, DELAY_SETUP[2], 0xad4c_0208, 0xffff_ffff_a3f8_0208), // row space
    ] {
        let mut setup = DELAY_SETUP;
        setup[setup_index] = replacement;
        let mut machine = load(&[setup.as_slice(), &[store]].concat());
        assert_eq!(run(&mut machine, 14).retired, 14);
        let before = machine.state_digest();
        assert_eq!(
            run(&mut machine, 1),
            RunReport {
                exit: ExecutionExit::UnsupportedAddress {
                    address: VirtualAddress(address),
                    access: Access::Store,
                },
                retired: 0,
            }
        );
        assert_eq!(machine.state_digest(), before);
    }
}

#[test]
fn cold_chip_discovery_replays_the_sin_sout_chain_and_upper_mode() {
    // The pinned libdragon sequence assigns all chips ID 511, then remaps
    // and enables the first disabled chip and repeats with the next one.
    let discover_first = [
        0xad4c_0008, // finish the earlier broadcast Delay setup
        0x3c0d_fc80,
        0x35ad_0300, // DeviceId = 511 in bus byte order
        0xad4d_0004, // broadcast DeviceId
        0x3c0d_4400, // CCI multiplier and AutoSkip; DeviceEnable clear
        0xad4d_000c, // broadcast Mode
        0x3c0d_0608,
        0x35ad_0300,
        0xad4d_0014, // broadcast a RefRow pattern, instead of IPL3's zero
        0x3c0e_a3f7,
        0x35ce_fc00, // direct select 511 (odd ID bit ignored for 2 MiB)
        0x3c0f_a3f0, // direct select 0
        0x8df0_000c, // odd device register without Upper reads zero
        0x240d_2000,
        0xad2d_0000, // enable MI Upper
        0x8d31_0000,
        0x8dd2_000c, // disabled chip does not supply a Mode value
        0xad20_0000, // writing a zero command does not clear Upper
        0xadc0_0004, // move first disabled chip to device 0
        0x3c10_5600, // also write read-only SkipValue, which stays zero
        0xadf0_000c, // enable device 0, making the next disabled chip selectable
    ];
    let discover_second = [
        0x8df2_000c, // device 0 Mode, digital fields plus documented inversion
        0x8df3_0014, // broadcast RefRow retained on first chip
        0x3c14_0800, // DeviceId = 2
        0xadd4_0004, // move the remaining disabled chip from 511 to 2
        0x3c14_4600,
        0xadf4_080c, // enable device 2
        0x8df5_0404, // select 1 aliases 0 on a 2-MiB device
        0x8df6_0c04, // select 3 aliases 2
        0x8df7_0c14, // broadcast RefRow retained on second chip
        0x8df8_100c, // absent device 4 reads zero
        0xadc0_0004, // no third chip remains at ID 511
        0x8df9_0c04, // second chip ID unchanged
        0x240d_1000,
        0xad2d_0000, // clear MI Upper
        0x8dfa_000c, // odd Mode read again sees no data
        0x8d3b_0000, // MI Upper readback cleared
    ];
    let words = [DELAY_SETUP.as_slice(), &discover_first, &discover_second].concat();
    let mut machine = load(&words);
    let initial = (DELAY_SETUP.len() + discover_first.len()) as u64;
    assert_eq!(
        run(&mut machine, initial).exit,
        ExecutionExit::BudgetExhausted
    );
    let cpu = machine.observe_cpu();
    for (reg, value) in [(17, 0x20f), (18, 0)] {
        assert_eq!(cpu.register(reg), Some(value), "r{reg}");
    }
    let programmed = machine.snapshot();
    let digest = machine.state_digest();
    let mut finished = None;
    for _ in 0..2 {
        assert_eq!(
            run(&mut machine, discover_second.len() as u64).exit,
            ExecutionExit::BudgetExhausted
        );
        let cpu = machine.observe_cpu();
        for (reg, value) in [
            (18, 0xffff_ffff_86c0_c0c0),
            (19, 0x0608_0300),
            (21, 0),
            (22, 0x0800_0000),
            (23, 0x0608_0300),
            (24, 0),
            (25, 0x0800_0000),
            (26, 0),
            (27, 0x0f), // RepeatCount from the Delay setup
        ] {
            assert_eq!(cpu.register(reg), Some(value), "r{reg}");
        }
        let end = machine.state_digest();
        assert_eq!(*finished.get_or_insert(end), end);
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&programmed);
        assert_eq!(machine.state_digest(), digest);
    }
}

#[test]
fn stores_to_read_only_chip_registers_use_up_repeat() {
    // nemu64-test 2084333b, RdramRegisterWrite and RdramRegisterStoreWidths.
    let arm = [
        0xad4c_0008, // apply Delay and consume Repeat
        0x3c0e_a3f0, // t6 = device registers
        0x3c0f_a000, // t7 = RDRAM
        0x340b_010f,
        0xad2b_0000, // arm 16-byte MI Repeat
    ];
    for (store, address) in [
        (0xadcb_0024_u32, None), // sw t3, DeviceManufacturer(t6)
        (0xa1cb_0024, None),     // sb
        (0xa5cb_0024, None),     // sh
        (0xfdcb_0028, None),     // sd to reserved words
        (0xa9cb_0025, None),     // swl
        (0xb9cb_0026, None),     // swr
        // These bursts would reach registers that hold state.
        (0xadcb_000c, Some(0xffff_ffff_a3f0_000c)),
        (0xfdcb_0038, Some(0xffff_ffff_a3f0_0038)),
    ] {
        let mut machine = load(
            &[
                DELAY_SETUP.as_slice(),
                &arm,
                &[store, 0x8d22_0000, 0xadeb_0100], // lw v0, MI_MODE; sw t3, $100(t7)
            ]
            .concat(),
        );
        assert_eq!(
            run(&mut machine, (DELAY_SETUP.len() + arm.len()) as u64).exit,
            ExecutionExit::BudgetExhausted
        );
        let digest = machine.state_digest();
        if let Some(address) = address {
            assert_eq!(
                run(&mut machine, 1).exit,
                ExecutionExit::UnsupportedAddress {
                    address: VirtualAddress(address),
                    access: Access::Store,
                }
            );
            assert_eq!(machine.state_digest(), digest);
            continue;
        }
        assert_eq!(run(&mut machine, 3).retired, 3, "{store:08x}");
        assert_eq!(machine.observe_cpu().register(2), Some(0x0f), "{store:08x}");
        assert_eq!(
            [0x100, 0x104].map(|at| machine.observe_word(PhysicalAddress(at))),
            [Some(0x10f), Some(0)],
            "{store:08x}"
        );
    }
}

#[test]
fn unqualified_chip_traffic_stops_before_changing_state() {
    let configured = [
        0xad4c_0008, // apply Delay and consume Repeat
        0x3c0d_4600,
        0xad4d_000c, // enable both devices for the negative decoder probes
        0x3c0e_a3f0,
        0x3c0f_a000,
        0x240d_2000,
        0xad2d_0000, // MI Upper enabled
        0x3c0d_46c0, // contains unsupported per-device current data
    ];
    for (word, access, address) in [
        (0xadcd_000c, Access::Store, 0xffff_ffff_a3f0_000c), // current control
        (0x8d42_000c, Access::Load, 0xffff_ffff_a3f8_000c),  // broadcast read
        (0x91c2_000c, Access::Load, 0xffff_ffff_a3f0_000c),  // narrow read
        (0x8dc2_0204, Access::Load, 0xffff_ffff_a3f0_0204),  // Row space
        (0x8de2_0004, Access::Load, 0xffff_ffff_a000_0004),  // ordinary RAM in Upper
        (0xade0_0004, Access::Store, 0xffff_ffff_a000_0004),
    ] {
        let mut machine = load(&[DELAY_SETUP.as_slice(), &configured, &[word]].concat());
        assert_eq!(
            run(&mut machine, (DELAY_SETUP.len() + configured.len()) as u64).exit,
            ExecutionExit::BudgetExhausted
        );
        let digest = machine.state_digest();
        assert_eq!(
            run(&mut machine, 1),
            RunReport {
                exit: ExecutionExit::UnsupportedAddress {
                    address: VirtualAddress(address),
                    access
                },
                retired: 0
            }
        );
        assert_eq!(machine.state_digest(), digest);
    }
}

#[test]
fn device_description_and_per_chip_ras_register_follow_address_and_lane_selection() {
    // N64brew RDRAM rev. 5944 makes DeviceType and DeviceManufacturer
    // read-only and gives RAS four reversed five-bit fields. The pinned
    // Nemu and ares observations ground the NEC profile values.
    let setup = [
        0xad4c_0008, // qualify physical chip-register communication with Delay
        0x3c0e_a3f0,
        0x3c0f_a3f7,
        0x35ef_fc00, // highest device select (511)
        0x8dd0_0000, // reset chip is disabled
        0x3c0d_fc80,
        0x35ad_0300,
        0xad4d_0004, // assign 511 to both chips
        0xade0_0004, // claim first chip as device 0
        0x3c0d_4600,
        0xadcd_000c, // enable first chip
        0x3c0d_0800,
        0xaded_0004, // claim next chip as device 2
        0x3c0d_4600,
        0xadcd_080c, // enable second chip
        0x240d_0102,
        0xad4d_0018, // broadcast a distinct RAS value to both devices
        0x3c0d_f0fc,
        0x35ad_aac4,
        0xadcd_0018, // first device retains the four five-bit fields only
        0xadcd_0000, // type write ignored
        0xad4d_0024, // manufacturer broadcast write ignored
    ];
    let readback = [
        0x8dd1_0400, // DeviceType of 0 through odd select 1, even lane
        0x8dd2_0c40, // DeviceType of 2 through select 3 and word mirror
        0x8dd3_0000, // first device type unaffected by the store
        0x8dd4_0018, // RAS on device 0
        0x8dd5_0818, // RAS on device 2
        0x8dd6_0024, // DeviceManufacturer is on the odd 32-bit lane
        0x240d_2000,
        0xad2d_0000, // MI Upper exposes odd chip registers
        0x8dd7_0024,
        0x8dd8_0824,
        0x8dd9_1000, // absent device type
        0x8dda_1024, // absent device manufacturer
    ];
    let mut machine = load(&[DELAY_SETUP.as_slice(), &setup, &readback].concat());
    let initial = (DELAY_SETUP.len() + setup.len()) as u64;
    assert_eq!(
        run(&mut machine, initial),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: initial
        }
    );
    assert_eq!(machine.observe_cpu().register(16), Some(0));
    let snapshot = machine.snapshot();
    let before = machine.state_digest();
    let mut terminal = None;
    for _ in 0..2 {
        assert_eq!(
            run(&mut machine, readback.len() as u64).exit,
            ExecutionExit::BudgetExhausted
        );
        let cpu = machine.observe_cpu();
        for (reg, value) in [
            (17, 0xffff_ffff_b419_0010),
            (18, 0xffff_ffff_b419_0010),
            (19, 0xffff_ffff_b419_0010),
            (20, 0x101c_0a04),
            (21, 0x0102),
            (22, 0),
            (23, 0x0500),
            (24, 0x0500),
            (25, 0),
            (26, 0),
        ] {
            assert_eq!(cpu.register(reg), Some(value), "r{reg}");
        }
        let end = machine.state_digest();
        assert_eq!(*terminal.get_or_insert(end), end);
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&snapshot);
        assert_eq!(machine.state_digest(), before);
    }
}

/// Claims chips 0 and 2 and enables both, as in the description test above.
const TWO_CHIP_SETUP: [u32; 25] = [
    0xad4c_0008, // qualify physical chip-register communication with Delay
    0x3c0e_a3f0,
    0x3c0f_a3f7,
    0x35ef_fc00, // highest device select (511)
    0x8dd0_0000,
    0x3c0d_fc80,
    0x35ad_0300,
    0xad4d_0004, // assign 511 to both chips
    0xade0_0004, // claim first chip as device 0
    0x3c0d_4600,
    0xadcd_000c, // enable first chip
    0x3c0d_0800,
    0xaded_0004, // claim next chip as device 2
    0x3c0d_4600,
    0xadcd_080c, // enable second chip
    0x240d_0102,
    0xad4d_0018, // broadcast a distinct RAS value to both devices
    0x3c0d_f0fc,
    0x35ad_aac4,
    0xadcd_0018, // device 0 keeps 0x101c0a04
    0x3c03_83f0, // lui v1, $83f0: the cached register aperture
    0x3c08_7006, // lui t0, $7006
    0x3508_e463, // ori t0, $e463: Config with K0 cacheable
    0x4088_8000, // mtc0 t0, Config
    0,
];

#[test]
fn cpu_loads_of_any_width_read_the_chip_register_file() {
    // The pinned nemu64-test rdram-regs probes record hardware values for
    // device 0 after IPL3: Delay 0x2b3b1a0b, zero at RefInterval,
    // AddressSelect and the reserved words, and DeviceType 0xb4190010 in
    // the high word of LD with a zero odd word. Pinned ares reads Delay as
    // the programmed fields with the low bits of each field fixed at 3, 3,
    // 2 and 3; this program's broadcast samples 0x28381808.
    let readback = [
        0x8dd1_0008, // lw s1, 8(t6): Delay
        0x8dd2_0010, // lw s2, $10(t6): RefInterval
        0x8dd3_0020, // lw s3, $20(t6): AddressSelect
        0x8dd4_0038, // lw s4, $38(t6): reserved
        0xddd5_0000, // ld s5, 0(t6)
        0x85d6_0000, // lh s6, 0(t6)
        0x81d7_0001, // lb s7, 1(t6)
        0x3c09_7654, // lui t1, $7654
        0x3529_3210, // ori t1, $3210
        0x89c9_0001, // lwl t1, 1(t6)
        0xdc78_0000, // ld t8, 0(v1): cached line fill
        0x8c79_0008, // lw t9, 8(v1): same line (model choice, see ARCHITECTURE)
        0x8c7a_0018, // lw k0, $18(v1): next line, RasInterval (model choice)
    ];
    let mut machine = load(&[DELAY_SETUP.as_slice(), &TWO_CHIP_SETUP, &readback].concat());
    let initial = (DELAY_SETUP.len() + TWO_CHIP_SETUP.len()) as u64;
    assert_eq!(
        run(&mut machine, initial).exit,
        ExecutionExit::BudgetExhausted
    );
    let snapshot = machine.snapshot();
    let before = machine.state_digest();
    let mut terminal = None;
    for _ in 0..2 {
        assert_eq!(
            run(&mut machine, readback.len() as u64),
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: readback.len() as u64
            }
        );
        let cpu = machine.observe_cpu();
        for (reg, value) in [
            (17, 0x2b3b_1a0b),
            (18, 0),
            (19, 0),
            (20, 0),
            (21, 0xb419_0010_0000_0000),
            (22, 0xffff_ffff_ffff_b419),
            (23, 0x19),
            (9, 0x1900_1010),
            (24, 0xb419_0010_0000_0000),
            (25, 0x2b3b_1a0b),
            (26, 0x101c_0a04),
        ] {
            assert_eq!(cpu.register(reg), Some(value), "r{reg}");
        }
        let end = machine.state_digest();
        assert_eq!(*terminal.get_or_insert(end), end);
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&snapshot);
        assert_eq!(machine.state_digest(), before);
    }
}

#[test]
fn uncached_word_loads_read_row_separately_from_device_type() {
    // NEC uPD488170L Table 4-1 assigns Row to register 128. Libdragon's
    // entropy sampler reads it at both device selectors 0 and 1. The Row
    // readback uses pinned ares's zero-initialized value.
    let readback = [
        0x3412_0001, // ori s2, zero, 1: nonzero Row destination
        0x3414_0002, // ori s4, zero, 2: nonzero Row destination
        0x8dd1_0000, // lw s1, 0(t6): DeviceType, select 0
        0x8dd2_0200, // lw s2, $200(t6): Row, select 0
        0x8dd3_0400, // lw s3, $400(t6): DeviceType, select 1
        0x8dd4_0600, // lw s4, $600(t6): Row, select 1
    ];
    let adjacent = [0x8dc2_0208]; // lw v0, $208(t6): an unmodeled upper offset
    let mut machine = load(
        &[
            DELAY_SETUP.as_slice(),
            &TWO_CHIP_SETUP,
            &readback,
            &adjacent,
        ]
        .concat(),
    );
    let retired = (DELAY_SETUP.len() + TWO_CHIP_SETUP.len() + readback.len()) as u64;
    assert_eq!(
        run(&mut machine, retired),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired,
        }
    );
    let cpu = machine.observe_cpu();
    for (reg, value) in [
        (17, 0xffff_ffff_b419_0010),
        (18, 0),
        (19, 0xffff_ffff_b419_0010),
        (20, 0),
    ] {
        assert_eq!(cpu.register(reg), Some(value), "r{reg}");
    }
    let before = machine.state_digest();
    assert_eq!(
        run(&mut machine, 1),
        RunReport {
            exit: ExecutionExit::UnsupportedAddress {
                address: VirtualAddress(0xffff_ffff_a3f0_0208),
                access: Access::Load,
            },
            retired: 0,
        }
    );
    assert_eq!(machine.state_digest(), before);
}

#[test]
fn chip_register_stores_outside_the_programmed_words_stop_before_effects() {
    const LOAD_LINE: u32 = 0x8c79_0000; // lw t9, 0(v1): cached register line
    const SET_UPPER: [u32; 2] = [0x240d_2000, 0xad2d_0000]; // MI Upper on
    for (prefix, store, address) in [
        (&[][..], 0xac60_0000, 0xffff_ffff_83f0_0000), // cached sw: no register write-back
        (&[][..], 0xadc0_0010, 0xffff_ffff_a3f0_0010), // RefInterval is unmodeled
        (&[][..], 0xadc0_0008, 0xffff_ffff_a3f0_0008), // Delay changes only by broadcast
        (&[][..], 0xadcd_0200, 0xffff_ffff_a3f0_0200), // Row store is unmodeled
        // A resident register line cannot be dirtied once Upper changes
        // the decoded block read.
        (
            &[LOAD_LINE, SET_UPPER[0], SET_UPPER[1]][..],
            0xac60_0004,
            0xffff_ffff_83f0_0004,
        ),
    ] {
        let mut machine =
            load(&[DELAY_SETUP.as_slice(), &TWO_CHIP_SETUP, prefix, &[store]].concat());
        let initial = (DELAY_SETUP.len() + TWO_CHIP_SETUP.len() + prefix.len()) as u64;
        assert_eq!(
            run(&mut machine, initial).exit,
            ExecutionExit::BudgetExhausted
        );
        let before = machine.state_digest();
        assert_eq!(
            run(&mut machine, 1).exit,
            ExecutionExit::UnsupportedAddress {
                address: VirtualAddress(address),
                access: Access::Store,
            }
        );
        assert_eq!(machine.state_digest(), before);
    }
}

#[test]
fn uncached_word_loads_with_upper_read_delay_and_zero_registers() {
    // With Upper, a word load reads the addressed register, so odd words
    // become visible. Delay at an even word follows pinned ares, which does
    // not model Upper; MinInterval and the odd reserved words hold the zero
    // that ares powers them at, since the model accepts no store to them.
    let readback = [
        0x240d_2000,
        0xad2d_0000, // MI Upper on
        0x8dd1_0008, // lw s1, 8(t6): Delay
        0x8dd2_001c, // lw s2, $1c(t6): MinInterval
        0x8dd3_002c, // lw s3, $2c(t6): reserved odd word
    ];
    let mut machine = load(&[DELAY_SETUP.as_slice(), &TWO_CHIP_SETUP, &readback].concat());
    let total = (DELAY_SETUP.len() + TWO_CHIP_SETUP.len() + readback.len()) as u64;
    assert_eq!(
        run(&mut machine, total).exit,
        ExecutionExit::BudgetExhausted
    );
    let cpu = machine.observe_cpu();
    for (reg, value) in [(17, 0x2b3b_1a0b), (18, 0), (19, 0)] {
        assert_eq!(cpu.register(reg), Some(value), "r{reg}");
    }
}
