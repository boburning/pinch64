// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    Access, AiActivity, CartridgeImage, ExecutionExit, Machine, PhysicalAddress, RunReport,
    RunRequest, VirtualAddress,
};

const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_b000_1000);
const VECTOR: VirtualAddress = VirtualAddress(0xffff_ffff_8000_0180);
const FIRST_STARTED: u64 = 15;
const SETUP_WORDS: usize = 32;
// DACRATE=1103. Ceil(n * 1104 * 93,750,000 / 48,681,818).
const SAMPLE_TICKS: [u64; 4] = [2127, 4253, 6379, 8505];
// DACRATE=989, an exact fit for AI_BITRATE 14. Ceil(n * 990 * 93,750,000 / 48,681,818).
const EXACT_SAMPLE_TICKS: [u64; 4] = [1907, 3814, 5720, 7627];
const FRAMES: [[i16; 2]; 4] = [[0x1234, -1], [i16::MIN, i16::MAX], [258, -1024], [-2, 1]];

fn program(first: u16, second: u16) -> [u32; SETUP_WORDS] {
    [
        0x3c08_a450, // lui t0, $a450 (AI)
        0x8d0f_002c, // lw t7, mirrored AI_STATUS before programming
        0x3c09_a430, // lui t1, $a430 (MI)
        0x340a_044f, // ori t2, zero, 1103
        0xad0a_0010, // sw t2, AI_DACRATE
        0x340a_000f, // ori t2, zero, 15
        0xad0a_0014, // sw t2, AI_BITRATE
        0x340a_0000 | u32::from(first),
        0xad0a_0000, // sw t2, AI_DRAM_ADDR
        0x340b_0008, // ori t3, zero, 8
        0xad0b_0004, // sw t3, AI_LEN -- submit while gated, interrupt asserts
        0x8d30_0008, // lw s0, MI_INTERRUPT
        0x8d17_000c, // lw s7, AI_STATUS while gated
        0x340a_0001, // ori t2, zero, 1
        0xad0a_0008, // sw t2, AI_CONTROL -- initial PCM clock starts
        0x8d11_000c, // lw s1, AI_STATUS
        0xad00_000c, // sw zero, AI_STATUS -- acknowledge first start
        0x340a_0000 | u32::from(second),
        0xad0a_0000, // sw t2, AI_DRAM_ADDR
        0xad0b_0004, // sw t3, AI_LEN -- queue the second buffer
        0x340c_0001, // ori t4, zero, 1
        0xad0c_0008, // sw t4, AI_CONTROL -- already enabled, preserve phase
        0x8d12_000c, // lw s2, AI_STATUS
        0x8d13_0004, // lw s3, AI_LEN
        0x3c0a_0080, // lui t2, $80 (outside installed RDRAM)
        0xad0a_0000, // sw t2, AI_DRAM_ADDR -- full, ignore
        0xad0b_0004, // sw t3, AI_LEN -- full, ignore
        0x8d34_0008, // lw s4, MI_INTERRUPT
        0x340c_0020, // ori t4, zero, MI mask set AI
        0xad2c_000c, // sw t4, MI_MASK
        0x340c_0401, // ori t4, zero, IM2 | IE
        0x408c_6000, // mtc0 t4, Status
    ]
}

fn put_bytes(machine: &mut Machine, start: u32, contents: impl IntoIterator<Item = u8>) {
    for (offset, byte) in contents.into_iter().enumerate() {
        machine
            .record_test_write(PhysicalAddress(start + offset as u32), byte)
            .unwrap();
    }
}

fn load(first: u16, second: u16, second_physical: u32) -> Machine {
    load_program(
        first,
        second_physical,
        program(first, second),
        SAMPLE_TICKS[3],
    )
}

fn load_program(
    first: u16,
    second_physical: u32,
    words: [u32; SETUP_WORDS],
    last_sample_offset: u64,
) -> Machine {
    let last_sample_tick = FIRST_STARTED + last_sample_offset;
    let mut rom = vec![0; 0x1000 + 4 * (last_sample_tick + 2) as usize];
    rom[..4].copy_from_slice(&0x8037_1240u32.to_be_bytes());
    for (dst, word) in rom[0x1000..].as_chunks_mut::<4>().0.iter_mut().zip(words) {
        *dst = word.to_be_bytes();
    }
    let handler = [
        0x4015_6800u32, // mfc0 s5, Cause
        0x8d36_0008,    // lw s6, MI_INTERRUPT
        0xad00_000c,    // sw zero, AI_STATUS
        0x4200_0018,    // eret
    ];
    // At the final sample boundary, four earlier retirements belong to
    // the interrupt handler instead of the linear ROM instruction stream.
    let after_last_sample = last_sample_tick - handler.len() as u64;
    let at = 0x1000 + 4 * after_last_sample as usize;
    rom[at..at + 4].copy_from_slice(&0x8d10_002cu32.to_be_bytes()); // lw s0, mirrored AI_STATUS
    let cartridge = CartridgeImage::from_bytes(rom).unwrap();
    let mut machine = Machine::load_cartridge_test_program(cartridge, ENTRY).unwrap();
    put_bytes(
        &mut machine,
        0x180,
        handler.into_iter().flat_map(u32::to_be_bytes),
    );
    for (target, frames) in [
        (u32::from(first), &FRAMES[..2]),
        (second_physical, &FRAMES[2..]),
    ] {
        let bytes = frames
            .iter()
            .flatten()
            .flat_map(|sample| sample.to_be_bytes());
        put_bytes(&mut machine, target, bytes);
    }
    machine
}

fn run(machine: &mut Machine, instruction_budget: u64) -> RunReport {
    machine.run(RunRequest {
        stop_at: None,
        instruction_budget,
        event_at: None,
    })
}

fn tick(machine: &mut Machine, target: u64) {
    let retired = target - machine.observe_cpu().time.ticks();
    assert_eq!(
        run(machine, retired),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired
        }
    );
}

fn assert_queued(machine: &Machine) {
    let cpu = machine.observe_cpu();
    let status_bits = 0xc310_0001;
    assert_eq!(cpu.register(15).unwrap() as u32 & status_bits, 0x0110_0000);
    assert_eq!(cpu.register(16), Some(4));
    assert_eq!(cpu.register(17).unwrap() as u32 & status_bits, 0x4310_0000);
    assert_eq!(cpu.register(18).unwrap() as u32 & status_bits, 0xc310_0001);
    assert_eq!(cpu.register(23).unwrap() as u32 & status_bits, 0x4110_0000);
    assert_eq!(cpu.register(19), Some(8));
    assert_eq!(cpu.register(20), Some(0));
}

fn finish(machine: &mut Machine, sample_ticks: [u64; 4], clocks_per_sample: u16) {
    let [first, second, third, fourth] = sample_ticks.map(|offset| FIRST_STARTED + offset);
    tick(machine, first - 1);
    assert!(machine.audio_samples().is_none());
    tick(machine, first);
    assert_eq!(machine.audio_samples().unwrap().samples, FRAMES[..1]);
    tick(machine, second - 1);
    assert_eq!(machine.audio_samples().unwrap().samples, FRAMES[..1]);
    tick(machine, second);
    assert_eq!(machine.audio_samples().unwrap().samples, FRAMES[..2]);
    assert_eq!(
        run(machine, 1),
        RunReport {
            exit: ExecutionExit::InterruptDelivered,
            retired: 0
        }
    );
    assert_eq!(machine.observe_cpu().pc, VECTOR);
    let handler_end = second + 4;
    tick(machine, handler_end);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(21), Some(0x400));
    assert_eq!(cpu.register(22), Some(4));
    assert_eq!(cpu.pc, VirtualAddress(ENTRY.0 + 4 * (handler_end - 4)));
    tick(machine, third - 1);
    assert_eq!(machine.audio_samples().unwrap().samples, FRAMES[..2]);
    tick(machine, third);
    assert_eq!(machine.audio_samples().unwrap().samples, FRAMES[..3]);
    tick(machine, fourth - 1);
    assert_eq!(machine.audio_samples().unwrap().samples, FRAMES[..3]);
    tick(machine, fourth);
    let audio = machine.audio_samples().unwrap();
    assert_eq!(
        (audio.clock_hz, audio.clocks_per_sample),
        (48_681_818, clocks_per_sample)
    );
    assert_eq!(audio.samples, FRAMES);
    assert!(!audio.incomplete);
    tick(machine, fourth + 1);
    assert_eq!(machine.observe_cpu().register(16), Some(0x0310_0000));
}

#[test]
fn cartridge_ai_plays_full_width_pcm_at_the_libdragon_mixer_rate() {
    // libdragon 98154da mixertest requests 48,000 Hz. audio_init rounds
    // 48,681,818 / 48,000 to 1014 clocks per frame and uses 1014 / 66 = 15
    // clocks per serial half-period (integer division). Both registers store
    // the count minus one. The deadlines are ceil(n * 1014 * 93,750,000 /
    // 48,681,818) after the first enable.
    const MIXER_SAMPLE_TICKS: [u64; 4] = [1953, 3906, 5859, 7811];
    let mut words = program(0x200, 0x300);
    words[3] = 0x340a_03f5; // DACRATE = 1013
    words[5] = 0x340a_000e; // BITRATE = 14
    let mut machine = load_program(0x200, 0x300, words, MIXER_SAMPLE_TICKS[3]);
    tick(&mut machine, SETUP_WORDS as u64);
    assert_queued(&machine);
    // FRAMES includes odd positive and negative samples in both buffers.
    finish(&mut machine, MIXER_SAMPLE_TICKS, 1014);
}

#[test]
fn cartridge_bitrate_writes_mask_the_register_field_without_restarting_dma() {
    let mut words = program(0x200, 0x300);
    words[5] = 0x340a_f00f; // high bits outside the four-bit field
    words[21] = 0xa10c_0037; // sb t4 into the low byte of the AI_BITRATE mirror
    for value in [0xef, 0xee, 0xe1] {
        // Repeat or change the serial clock while the FIFO is full.
        words[20] = 0x340c_0000 | value;
        let mut machine = load_program(0x200, 0x300, words, SAMPLE_TICKS[3]);
        tick(&mut machine, 21); // full FIFO, about to write the mirrored register
        let mut replay = Machine::new(VirtualAddress(0));
        replay.restore(&machine.snapshot());
        for candidate in [&mut machine, &mut replay] {
            tick(candidate, SETUP_WORDS as u64);
            assert_queued(candidate);
            finish(candidate, SAMPLE_TICKS, 1104);
        }
        assert_eq!(machine.state_digest(), replay.state_digest());
    }
}

#[test]
fn cartridge_bitrate_refuses_stopped_or_too_slow_clocks_without_retiring() {
    let mut words = program(0x200, 0x300);
    words[21] = 0xa10c_0037; // sb t4 into the low byte of the AI_BITRATE mirror
    // Field 14 fits exactly at DACRATE 989. One clock less is too short,
    // and zero stops the bit clock even with ample framing time.
    words[3] = 0x340a_03dd; // DACRATE = 989
    words[20] = 0x340c_00ee;
    let mut exact = load_program(0x200, 0x300, words, SAMPLE_TICKS[3]);
    tick(&mut exact, SETUP_WORDS as u64);
    assert_queued(&exact);

    for (dacrate, value) in [(1103, 0xe0), (988, 0xee)] {
        words[3] = 0x340a_0000 | dacrate;
        words[20] = 0x340c_0000 | value;
        let mut machine = load_program(0x200, 0x300, words, SAMPLE_TICKS[3]);
        tick(&mut machine, 21); // full FIFO, about to write the mirrored register
        let before = machine.state_digest();
        assert_eq!(
            run(&mut machine, 1),
            RunReport {
                exit: ExecutionExit::UnsupportedAddress {
                    address: VirtualAddress(0xffff_ffff_a450_0037),
                    access: Access::Store,
                },
                retired: 0,
            },
            "DACRATE {dacrate}, mirrored BITRATE byte {value:#x}"
        );
        assert_eq!(machine.state_digest(), before);
    }
}

#[test]
fn cartridge_bitrate_before_the_dac_rate_is_checked_when_a_buffer_is_submitted() {
    // PeterLemon's public-domain PCM examples write AI_BITRATE = 7 before
    // AI_DACRATE. At that point the cartridge DAC rate is still the reset
    // value, which leaves no room for 66 half periods of 8 clocks. The rate
    // written next (1103 here) fits them: 66 * 8 = 528 <= 1104.
    let mut words = program(0x200, 0x300);
    words[3] = 0x340a_0007; // ori t2, zero, 7
    words[4] = 0xad0a_0014; // sw t2, AI_BITRATE -- no buffer queued yet
    words[5] = 0x340a_044f; // ori t2, zero, 1103
    words[6] = 0xad0a_0010; // sw t2, AI_DACRATE
    let mut machine = load_program(0x200, 0x300, words, SAMPLE_TICKS[3]);
    tick(&mut machine, SETUP_WORDS as u64);
    assert_queued(&machine);
    finish(&mut machine, SAMPLE_TICKS, 1104);

    // Field 14 fits exactly at DACRATE 989. With 988 written after it, the
    // gated AI_LEN that submits the first buffer is refused instead.
    words[3] = 0x340a_000e; // ori t2, zero, 14
    words[5] = 0x340a_03dd; // ori t2, zero, 989
    let mut machine = load_program(0x200, 0x300, words, EXACT_SAMPLE_TICKS[3]);
    tick(&mut machine, SETUP_WORDS as u64);
    assert_queued(&machine);
    finish(&mut machine, EXACT_SAMPLE_TICKS, 990);
    words[5] = 0x340a_03dc; // ori t2, zero, 988
    let mut machine = load_program(0x200, 0x300, words, SAMPLE_TICKS[3]);
    expect_store_refusal(&mut machine, 10, 0xffff_ffff_a450_0004);

    // Zero stops the bit clock. A program may do that while nothing plays,
    // but the AI_LEN that would play a buffer is refused.
    words[3] = 0x340a_0000; // ori t2, zero, 0
    words[5] = 0x340a_044f; // ori t2, zero, 1103
    let mut machine = load_program(0x200, 0x300, words, SAMPLE_TICKS[3]);
    expect_store_refusal(&mut machine, 10, 0xffff_ffff_a450_0004);
}

#[test]
fn cartridge_dacrate_refuses_a_rate_too_short_for_the_serial_frame_while_queued() {
    // BITRATE 14 and DACRATE 989 fit exactly. The buffer is queued while
    // gated; a later rate of 988 no longer fits and is refused.
    let mut words = program(0x200, 0x300);
    words[3] = 0x340a_03dd; // ori t2, zero, 989
    words[5] = 0x340a_000e; // ori t2, zero, 14
    words[11] = 0x340c_03dc; // ori t4, zero, 988
    words[12] = 0xad0c_0010; // sw t4, AI_DACRATE -- buffer queued while gated
    let mut machine = load_program(0x200, 0x300, words, SAMPLE_TICKS[3]);
    expect_store_refusal(&mut machine, 12, 0xffff_ffff_a450_0010);
    // Rewriting the same rate still fits. The buffer is gated, so it still
    // waits for the enable at word 14 and plays at 990 clocks per sample.
    words[11] = 0x340c_03dd; // ori t4, zero, 989
    words[12] = 0xad0c_0010; // sw t4, AI_DACRATE
    let mut machine = load_program(0x200, 0x300, words, EXACT_SAMPLE_TICKS[3]);
    tick(&mut machine, SETUP_WORDS as u64);
    finish(&mut machine, EXACT_SAMPLE_TICKS, 990);
}

/// Runs the setup program to word `refused_at` and expects that store to
/// stop without retiring or changing state.
fn expect_store_refusal(machine: &mut Machine, refused_at: u64, address: u64) {
    tick(machine, refused_at);
    let before = machine.state_digest();
    assert_eq!(
        run(machine, 1),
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

#[test]
fn portable_diagnostic_bitrate_keeps_its_precise_value_guard() {
    for value in [0xf00f, 14] {
        let words = [
            0x3c08_a450u32, // lui t0, AI
            0x340a_03f5,    // DACRATE = 1013
            0xad0a_0010,    // sw t2, AI_DACRATE
            0x340a_0000 | value,
            0xad0a_0014, // sw t2, AI_BITRATE
        ];
        let program: Vec<_> = words.into_iter().flat_map(u32::to_be_bytes).collect();
        let mut machine = Machine::load_m1_program(
            PhysicalAddress(0x1000),
            VirtualAddress(0xffff_ffff_a000_1000),
            &program,
        )
        .unwrap();
        tick(&mut machine, 4);
        let before = machine.state_digest();
        assert_eq!(
            run(&mut machine, 1),
            RunReport {
                exit: ExecutionExit::UnsupportedAddress {
                    address: VirtualAddress(0xffff_ffff_a450_0014),
                    access: Access::Store,
                },
                retired: 0,
            },
            "BITRATE {value:#x}"
        );
        assert_eq!(machine.state_digest(), before);
    }
}

#[test]
fn ai_samples_before_pi_publication_on_the_shared_retirement() {
    check_ai_pi([[0x1234, -3], [0x7890, -5]], [[0x2345, -7], [0x4567, -9]]);
}

#[test]
fn ai_activity_classifies_both_directions_of_a_live_overwrite() {
    let silent = [[0; 2]; 2];
    let signal = [[0, -3], [0x4567, 0]];
    check_ai_pi(silent, signal);
    check_ai_pi(signal, silent);
}

fn check_ai_pi(original: [[i16; 2]; 2], replacement: [[i16; 2]; 2]) {
    const BUFFER: u32 = 0x200;
    const ROM_SOURCE: usize = 0x1800;
    let bytes = |frames: [[i16; 2]; 2]| -> Vec<u8> {
        frames
            .into_iter()
            .flatten()
            .flat_map(i16::to_be_bytes)
            .collect()
    };
    let replacement_bytes = bytes(replacement);
    let original_bytes = bytes(original);

    for (pi_lead_ticks, expected_first) in [(0, original[0]), (1, replacement[0])] {
        let mut words = vec![
            0x3c08_a450u32, // t0 = AI registers
            0x3c09_a460,    // t1 = PI registers
            0x340a_0000 | BUFFER,
            0xad0a_0000, // AI_DRAM_ADDR
            0xad2a_0000, // PI_DRAM_ADDR points to the same buffer
            0x3c0b_1000,
            0x356b_0000 | ROM_SOURCE as u32,
            0xad2b_0004, // PI_CART_ADDR
            0xad20_0014, // Domain 1 LAT = 0
            0xad20_0018, // Domain 1 PWD = 0
            0xad20_001c, // Domain 1 PGS = 0 (four-byte pages)
            0xad20_0020, // Domain 1 RLS = 0
            0x340a_003f,
            0xad0a_0010, // AI_DACRATE = 63
            0x340a_000f,
            0xad0a_0014, // AI_BITRATE = 15
            0x340a_0001,
            0xad0a_0008, // enable AI DMA
            0x340a_0008,
            0xad0a_0004, // queue two stereo frames
        ];
        let queued_at = words.len() as u64;
        // NTSC AI deadlines are ceil(n * 64 * 93,750,000 / 48,681,818).
        let first_sample = queued_at + 124;
        let second_sample = queued_at + 247;
        // The two PI pages and four halfwords use 38 RCP clocks.
        // Setup and writeback use 34 more half CPU ticks.
        let pi_issue = first_sample - pi_lead_ticks - 74;
        words.push(0x340b_0007); // t3 = eight DMA bytes minus one
        words.resize(pi_issue as usize, 0);
        words.push(0xad2b_000c); // PI_WR_LEN
        words.resize(second_sample as usize, 0);
        let mut rom = vec![0; ROM_SOURCE + replacement_bytes.len()];
        rom[..4].copy_from_slice(&0x8037_1240u32.to_be_bytes());
        for (slot, word) in rom[0x1000..ROM_SOURCE]
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(words)
        {
            *slot = word.to_be_bytes();
        }
        rom[ROM_SOURCE..].copy_from_slice(&replacement_bytes);
        let mut machine =
            Machine::load_cartridge_test_program(CartridgeImage::from_bytes(rom).unwrap(), ENTRY)
                .unwrap();
        put_bytes(&mut machine, BUFFER, original_bytes.iter().copied());
        let mut tracked = Machine::new(VirtualAddress(0));
        tracked.restore(&machine.snapshot());
        tracked.enable_ai_activity();
        let mut replay = Machine::new(VirtualAddress(0));
        replay.restore(&machine.snapshot());
        replay.enable_ai_activity();
        tick(&mut replay, first_sample - 2);
        tick(&mut tracked, first_sample - 2);
        tick(&mut machine, first_sample - 2);
        assert_eq!(machine.state_digest(), tracked.state_digest());
        assert_eq!(machine.take_ai_activity(), None);
        assert_eq!(
            tracked.take_ai_activity(),
            Some(AiActivity {
                submitted_buffers: 1,
                submitted_frames: 2,
                ..Default::default()
            })
        );
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(BUFFER), 8),
            Some(original_bytes.as_slice())
        );
        assert!(machine.audio_samples().is_none());

        // Restore discards even matching pending observations, retaining counters.
        replay.restore(&machine.snapshot());
        for candidate in [&mut machine, &mut replay, &mut tracked] {
            tick(candidate, first_sample - 1);
            assert!(candidate.audio_samples().is_none());
            let visible = if pi_lead_ticks == 0 {
                &original_bytes
            } else {
                &replacement_bytes
            };
            assert_eq!(
                candidate.observe_bytes(PhysicalAddress(BUFFER), 8),
                Some(visible.as_slice())
            );
            tick(candidate, first_sample);
            assert_eq!(candidate.audio_samples().unwrap().samples, [expected_first]);
            assert_eq!(
                candidate.observe_bytes(PhysicalAddress(BUFFER), 8),
                Some(replacement_bytes.as_slice())
            );
            tick(candidate, second_sample - 1);
            assert_eq!(candidate.audio_samples().unwrap().samples, [expected_first]);
            tick(candidate, second_sample);
            assert_eq!(
                candidate.audio_samples().unwrap().samples,
                [expected_first, replacement[1]]
            );
        }
        assert_eq!(machine.state_digest(), replay.state_digest());
        assert_eq!(machine.state_digest(), tracked.state_digest());

        // PI one tick early replaces both frames. On the shared tick
        // the first original sample survives. Either channel can be live.
        let later = 1 + pi_lead_ticks;
        let mut expected = AiActivity::default();
        let mut resumed = AiActivity {
            submitted_buffers: 1,
            submitted_frames: 2,
            ..Default::default()
        };
        if original == [[0; 2]; 2] {
            expected.silent_to_nonzero = later;
            expected.silent_to_silent = 2 - later;
            resumed.unpaired_nonzero = later;
        } else if replacement == [[0; 2]; 2] {
            expected.nonzero_to_silent = later;
            expected.nonzero_to_nonzero = 2 - later;
            resumed.unpaired_nonzero = 2 - later;
        } else {
            expected.nonzero_to_nonzero = 2;
            resumed.unpaired_nonzero = 2;
        }
        resumed.unpaired_silent = 2 - resumed.unpaired_nonzero;
        assert_eq!(tracked.take_ai_activity(), Some(expected));
        assert_eq!(replay.take_ai_activity(), Some(resumed));
    }
}

#[test]
fn ai_activity_pairs_only_the_latest_sp_write_with_each_submission() {
    const BUFFER: u32 = 0x200;
    const SIGNAL: u32 = 0x1234;
    let mut words = vec![
        0x3c08_a450u32, // t0 = AI registers
        0x3c09_a404,    // t1 = SP registers
        0x3c0a_a400,    // t2 = DMEM
        0x3c0b_a000,    // t3 = uncached RDRAM
        0x340c_0000 | SIGNAL,
        0xad4c_0000, // first DMA source: signal, zero, zero, zero
        0xad4c_0018, // second DMA source: zero, zero, signal, signal
        0xad4c_001c,
        0xad20_0000, // SP_MEM_ADDR = 0
        0x340d_0000 | BUFFER,
        0xad2d_0004, // SP_DRAM_ADDR
        0x340e_000f,
        0xad2e_000c, // SP_WR_LEN starts two beats from DMEM to RDRAM
    ];
    // The beats land 25 and 27 ticks after each length write.
    words.resize(words.len() + 26, 0);
    let first_dma = words.len() as u64;
    words.extend([
        0x340f_0010,
        0xad2f_0000, // SP_MEM_ADDR = 0x10
        0xad2d_0004, // same RDRAM destination
        0xad2e_000c, // replace both beats
        0x340f_0003,
        0xad0f_0010, // AI_DACRATE
        0xad0d_0000, // AI_DRAM_ADDR
    ]);
    words.resize(words.len() + 23, 0);
    let second_dma = words.len() as u64;
    words.extend([
        0xad6c_0000 | (BUFFER + 4), // overwrite a silent SP frame with signal
        0xad60_0000 | (BUFFER + 8), // overwrite a nonzero SP frame with silence
        0x340e_0010,                // length in bytes
    ]);
    let before_submit = words.len() as u64;
    words.extend([
        0xad0e_0004, // first gated AI_LEN
        0xad0d_0000, // same AI_DRAM_ADDR
        0xad0e_0004, // second accepted AI_LEN
        0x340f_0001,
        0xad0f_0008, // AI_CONTROL starts the sample clock
    ]);
    let enabled = words.len() as u64;
    // Eight frames at four NTSC video clocks each take 62 CPU ticks.
    let last_sample = enabled + 62;
    words.resize(last_sample as usize, 0);
    let mut rom = vec![0; 0x1000];
    rom[..4].copy_from_slice(&0x8037_1240u32.to_be_bytes());
    rom.extend(words.into_iter().flat_map(u32::to_be_bytes));

    for restore_before_submit in [false, true] {
        let cart = CartridgeImage::from_bytes(rom.clone()).unwrap();
        let mut machine = Machine::load_cartridge_test_program(cart, ENTRY).unwrap();
        machine.enable_ai_activity();
        tick(&mut machine, first_dma);
        assert_eq!(machine.observe_word(PhysicalAddress(BUFFER)), Some(SIGNAL));
        tick(&mut machine, second_dma);
        assert_eq!(machine.observe_word(PhysicalAddress(BUFFER)), Some(0));
        assert_eq!(
            machine.observe_word(PhysicalAddress(BUFFER + 12)),
            Some(SIGNAL)
        );
        // Draining counters before AI_LEN leaves the latest SP observations live.
        assert_eq!(machine.take_ai_activity(), Some(AiActivity::default()));
        tick(&mut machine, before_submit);
        if restore_before_submit {
            machine.restore(&machine.snapshot());
        }

        tick(&mut machine, before_submit + 1);
        let paired = u64::from(!restore_before_submit);
        assert_eq!(
            machine.take_ai_activity(),
            Some(AiActivity {
                sp_silent_to_silent: paired,
                sp_nonzero_to_silent: paired,
                sp_silent_to_nonzero: paired,
                sp_nonzero_to_nonzero: paired,
                submitted_buffers: 1,
                submitted_frames: 4,
                ..Default::default()
            })
        );
        tick(&mut machine, enabled);
        assert_eq!(
            machine.take_ai_activity(),
            Some(AiActivity {
                submitted_buffers: 1,
                submitted_frames: 4,
                ..Default::default()
            })
        );
        tick(&mut machine, last_sample);
        assert_eq!(
            machine.audio_samples().unwrap().samples,
            [[0, 0], [0, SIGNAL as i16]].repeat(4)
        );
        assert_eq!(
            machine.take_ai_activity(),
            Some(AiActivity {
                silent_to_silent: 4,
                nonzero_to_nonzero: 4,
                ..Default::default()
            })
        );
    }
}

#[test]
fn ai_pi_and_sp_dma_share_the_same_buffer_on_one_retirement() {
    const BUFFER: u32 = 0x200;
    const ROM_SOURCE: usize = 0x1800;
    const INITIAL: [u8; 8] = [0x12, 0x34, 0xff, 0xfd, 0x78, 0x90, 0xff, 0xfb];
    const PI: [u8; 8] = [0x23, 0x45, 0xff, 0xf9, 0x45, 0x67, 0xff, 0xf7];
    const PI_TAIL: [u8; 8] = [0xba, 0xd0, 0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc];
    const SP: [u8; 8] = [0x33, 0x44, 0xff, 0x11, 0x55, 0x66, 0xff, 0x22];

    for (sp_lead, earlier, final_bytes, pcm) in [
        (0, INITIAL, SP, [[0x1234, -3], [0x5566, -222]]),
        (1, SP, PI, [[0x3344, -239], [0x4567, -9]]),
    ] {
        let mut program = vec![
            0x3c08_a450u32, // t0 = AI registers
            0x3c09_a460,    // t1 = PI registers
            0x3c0a_a404,    // t2 = SP registers
            0x3c0b_a400,    // t3 = DMEM
            0x3c0d_3344,    // t5 = $3344ff11
            0x35ad_ff11,
            0xad6d_0000, // first SP stereo frame
            0x3c0d_5566, // t5 = $5566ff22
            0x35ad_ff22,
            0xad6d_0004, // second SP stereo frame
            0x340c_0000 | BUFFER,
            0xad0c_0000, // AI_DRAM_ADDR
            0xad2c_0000, // PI_DRAM_ADDR
            0xad4c_0004, // SP_DRAM_ADDR
            0xad40_0000, // SP_MEM_ADDR = DMEM + 0
            0x3c0d_1000,
            0x35ad_0000 | ROM_SOURCE as u32,
            0xad2d_0004, // PI_CART_ADDR
            0xad20_0014, // Domain 1 LAT = 0
            0xad20_0018, // Domain 1 PWD = 0
            0xad20_001c, // Domain 1 PGS = 0 (four-byte pages)
            0xad20_0020, // Domain 1 RLS = 0
            0x340d_004f,
            0xad0d_0010, // AI_DACRATE = 79
            0x340d_000f,
            0xad0d_0014, // AI_BITRATE = 15
            0x340d_0001,
            0xad0d_0008, // enable AI
            0x340d_0008,
            0xad0d_0004, // queue two stereo frames
        ];
        let queued_at = program.len();
        program.push(0x340d_000f); // PI length register value for sixteen bytes
        // NTSC sample boundaries are ceil(n * 80 * 93,750,000 / 48,681,818).
        let first_sample = queued_at + 155;
        let second_sample = queued_at + 309;
        // Four PI page starts at 15 RCP clocks and eight halfwords at two
        // clocks give 114 CPU ticks. Setup and writeback add 19. The SP
        // beat is due 24 retirements after its start store.
        let pi_start = first_sample - 132;
        let sp_start = first_sample - sp_lead - 24;
        program.resize(pi_start - 1, 0);
        program.push(0xad2d_000c); // PI_WR_LEN starts ROM to RDRAM
        program.push(0x340d_0007); // SP length register value for eight bytes
        program.resize(sp_start - 1, 0);
        program.push(0xad4d_000c); // SP_WR_LEN starts DMEM to RDRAM

        let mut rom = vec![0; ROM_SOURCE + PI.len() + PI_TAIL.len()];
        rom[..4].copy_from_slice(&0x8037_1240u32.to_be_bytes());
        for (slot, word) in rom[0x1000..ROM_SOURCE]
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(program)
        {
            *slot = word.to_be_bytes();
        }
        rom[ROM_SOURCE..ROM_SOURCE + PI.len()].copy_from_slice(&PI);
        rom[ROM_SOURCE + PI.len()..].copy_from_slice(&PI_TAIL);
        let cart = CartridgeImage::from_bytes(rom).unwrap();
        let mut machine = Machine::load_cartridge_test_program(cart, ENTRY).unwrap();
        put_bytes(&mut machine, BUFFER, INITIAL);
        tick(&mut machine, sp_start as u64);
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(BUFFER), 8),
            Some(INITIAL.as_slice())
        );

        let mut replay = Machine::new(VirtualAddress(0));
        replay.restore(&machine.snapshot());
        for candidate in [&mut machine, &mut replay] {
            tick(candidate, (first_sample - 1) as u64);
            assert!(candidate.audio_samples().is_none());
            assert_eq!(
                candidate.observe_bytes(PhysicalAddress(BUFFER), 8),
                Some(earlier.as_slice())
            );

            // The untouched tail independently shows that the PI publication
            // occurred on the shared tick even when SP replaces the head.
            assert_eq!(
                candidate.observe_bytes(PhysicalAddress(BUFFER + 8), 8),
                Some(&[0; 8][..])
            );
            tick(candidate, first_sample as u64);
            assert_eq!(candidate.audio_samples().unwrap().samples, pcm[..1]);
            assert_eq!(
                candidate.observe_bytes(PhysicalAddress(BUFFER + 8), 8),
                Some(PI_TAIL.as_slice())
            );
            assert_eq!(
                candidate.observe_bytes(PhysicalAddress(BUFFER), 8),
                Some(final_bytes.as_slice())
            );

            tick(candidate, second_sample as u64);
            assert_eq!(candidate.audio_samples().unwrap().samples, pcm);
        }
        assert_eq!(machine.state_digest(), replay.state_digest());
    }
}

#[test]
fn cartridge_ai_queues_pcm_and_interrupts_on_each_buffer_start_across_restore() {
    let mut machine = load(0x200, 0x300, 0x300);
    tick(&mut machine, SETUP_WORDS as u64);
    assert_queued(&machine);
    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&machine.snapshot());
    for candidate in [&mut machine, &mut replay] {
        finish(candidate, SAMPLE_TICKS, 1104);
    }
    assert_eq!(machine.state_digest(), replay.state_digest());
    let digest = machine.state_digest();
    assert_eq!(machine.take_audio().unwrap().samples, FRAMES);
    assert_eq!(machine.state_digest(), digest);
}

#[test]
fn cartridge_ai_delayed_page_carry_selects_the_next_physical_buffer() {
    let mut machine = load(0x1ff8, 0x2400, 0x4400);
    machine.enable_ai_activity();
    tick(&mut machine, SETUP_WORDS as u64);
    finish(&mut machine, SAMPLE_TICKS, 1104);
    // Ignore the third write to a full FIFO. Use the carried address
    // of the queued buffer, not the original (silent) programmed one.
    assert_eq!(
        machine.take_ai_activity(),
        Some(AiActivity {
            submitted_buffers: 2,
            submitted_frames: 4,
            nonzero_to_nonzero: 4,
            ..Default::default()
        })
    );
}

#[test]
fn cartridge_ai_preserves_the_sample_clock_across_dma_pause_and_restore() {
    // DACRATE=3, so ceil(n * 4 * 93,750,000 / 48,681,818) from tick 9
    // gives frame deadlines 17, 25, 33, 40, 48, 56, 63.
    let mut code = [0u32; 64];
    code[..14].copy_from_slice(&[
        0x3c08_a450, // t0 = AI registers
        0x2409_0003, // t1 = DACRATE
        0xad09_0010,
        0x2409_0001, // t1 = DMA enable
        0xad09_0008,
        0x240a_0200, // t2 = first PCM buffer
        0xad0a_0000,
        0x240a_0008, // t2 = both buffer lengths
        0xad0a_0004, // active clock starts at tick 9
        0xad00_000c, // clear first-buffer interrupt
        0x240b_0300, // t3 = second PCM buffer
        0xad0b_0000,
        0xad0a_0004, // queue the second buffer
        0x3c0c_a430, // t4 = MI registers
    ]);
    code[18..21].copy_from_slice(&[
        0xad00_0008, // pause after the first frame
        0x8d10_000c, // s0 = AI_STATUS
        0x8d11_0004, // s1 = AI_LEN
    ]);
    code[43] = 0xad09_0008; // resume after three skipped DAC deadlines
    code[48..51].copy_from_slice(&[
        0x8d92_0008, // s2 = MI_INTERRUPT after queued promotion
        0xad00_000c, // clear AI interrupt
        0x8d93_0008, // s3 = MI_INTERRUPT after acknowledgement
    ]);
    let mut rom = vec![0; 0x1000];
    rom[..4].copy_from_slice(&0x8037_1240u32.to_be_bytes());
    rom.extend(code.into_iter().flat_map(u32::to_be_bytes));
    let mut machine =
        Machine::load_cartridge_test_program(CartridgeImage::from_bytes(rom).unwrap(), ENTRY)
            .unwrap();
    for (address, frames) in [(0x200, &FRAMES[..2]), (0x300, &FRAMES[2..])] {
        put_bytes(
            &mut machine,
            address,
            frames
                .iter()
                .flatten()
                .flat_map(|sample| sample.to_be_bytes()),
        );
    }

    tick(&mut machine, 21);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(16).unwrap() as u32 & 0xc200_0001, 0xc000_0001);
    assert_eq!(cpu.register(17), Some(8));
    assert_eq!(machine.audio_samples().unwrap().samples, FRAMES[..1]);
    let paused = machine.snapshot();
    let checkpoint = machine.state_digest();
    let mut digest = None;
    for _ in 0..2 {
        machine.restore(&paused);
        assert_eq!(machine.state_digest(), checkpoint);
        tick(&mut machine, 43);
        assert_eq!(machine.audio_samples().unwrap().samples, FRAMES[..1]);
        tick(&mut machine, 47);
        assert_eq!(machine.audio_samples().unwrap().samples, FRAMES[..1]);
        tick(&mut machine, 48);
        assert_eq!(machine.audio_samples().unwrap().samples, FRAMES[..2]);
        tick(&mut machine, 51);
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(18), Some(4));
        assert_eq!(cpu.register(19), Some(0));
        tick(&mut machine, 55);
        assert_eq!(machine.audio_samples().unwrap().samples, FRAMES[..2]);
        tick(&mut machine, 56);
        assert_eq!(machine.audio_samples().unwrap().samples, FRAMES[..3]);
        tick(&mut machine, 63);
        assert_eq!(machine.audio_samples().unwrap().samples, FRAMES);
        let end = machine.state_digest();
        assert_eq!(*digest.get_or_insert(end), end);
    }
}

#[test]
fn dacrate_writes_keep_gated_and_running_dma_on_its_original_phase() {
    for last_write in [0xad0b_0010, 0xad0e_0010] {
        // DACRATE 7 gives deadlines at 27 and 42 from the enable boundary at 11.
        let mut code = [0u32; 42];
        code[..17].copy_from_slice(&[
            0x3c08_a450, // t0 = AI registers
            0x2409_0007,
            0xad09_0010, // AI_DACRATE = 7
            0x240a_0200,
            0xad0a_0000, // AI_DRAM_ADDR
            0x240a_0008,
            0xad0a_0004, // queue two frames while gated
            0x340b_c007, // same rate with unimplemented bits set
            0xad0b_0010, // repeated AI_DACRATE write while gated
            0x240c_0001,
            0xad0c_0008, // AI_CONTROL releases the DMA at tick 11
            0xad00_000c, // acknowledge the IRQ from submission
            0xad0b_0010, // repeated AI_DACRATE write while running
            0x3c0d_a430,
            0x8db0_0008, // s0 = MI interrupt state
            0x8d11_0004, // s1 = remaining bytes
            0x240e_0008, // a different rate for the second case
        ]);
        code[30] = last_write;
        let mut rom = vec![0; 0x1000];
        rom[..4].copy_from_slice(&0x8037_1240u32.to_be_bytes());
        rom.extend(code.into_iter().flat_map(u32::to_be_bytes));
        let mut machine =
            Machine::load_cartridge_test_program(CartridgeImage::from_bytes(rom).unwrap(), ENTRY)
                .unwrap();
        put_bytes(
            &mut machine,
            0x200,
            FRAMES[..2]
                .iter()
                .flatten()
                .flat_map(|sample| sample.to_be_bytes()),
        );
        tick(&mut machine, 26);
        assert!(machine.audio_samples().is_none());
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(16), Some(0));
        assert_eq!(cpu.register(17), Some(8));
        tick(&mut machine, 27);
        assert_eq!(machine.audio_samples().unwrap().samples, FRAMES[..1]);
        let in_flight = machine.snapshot();
        let mut digest = None;
        for _ in 0..2 {
            machine.restore(&in_flight);
            tick(&mut machine, 30);
            tick(&mut machine, 41);
            assert_eq!(machine.audio_samples().unwrap().samples, FRAMES[..1]);
            // A new rate in the middle of the buffer (DACRATE 8 at tick 30)
            // keeps the deadline in progress at 42; that sample is captured
            // at the new rate.
            tick(&mut machine, 42);
            let expected = if last_write == 0xad0e_0010 {
                vec![(8, FRAMES[..1].to_vec()), (9, FRAMES[1..2].to_vec())]
            } else {
                vec![(8, FRAMES[..2].to_vec())]
            };
            assert_eq!(captured(&mut machine), expected);
            let end = machine.state_digest();
            assert_eq!(*digest.get_or_insert(end), end);
        }
    }
}

#[test]
fn empty_ai_buffer_promotes_the_queued_pcm_without_reading_rdram() {
    // DACRATE=7 gives sample boundaries at ticks 26, 41 and 57 from tick 10.
    let mut code = [0u32; 58];
    code[..20].copy_from_slice(&[
        0x3c08_a450, // t0 = AI registers
        0x3c0c_a430, // t4 = MI registers
        0x2409_0007, // t1 = DACRATE
        0xad09_0010,
        0x2409_0001, // t1 = DMA enable
        0xad09_0008,
        0x3c0a_0080, // t2 = unselected RDRAM
        0xad0a_0000,
        0x240a_0007, // the low three length bits are discarded
        0xad0a_0004, // empty AI transfer starts its clock at tick 10
        0x8d10_000c, // s0 = BUSY, enabled
        0x8d11_0004, // s1 = zero bytes remaining
        0x8d92_0008, // s2 = AI interrupt for accepting the empty entry
        0x240b_0200, // t3 = PCM buffer
        0xad0b_0000,
        0x240a_0008,
        0xad0a_0004, // queue PCM behind the empty buffer
        0x8d13_000c, // s3 = FIFO full
        0xad00_000c,
        0x8d94_0008, // s4 = cleared AI interrupt before promotion
    ]);
    code[26..29].copy_from_slice(&[
        0x8d95_0008, // s5 = AI interrupt on promoting the PCM buffer
        0x8d16_000c, // s6 = FIFO busy with one entry
        0x8d17_0004, // s7 = eight bytes remaining
    ]);
    let mut rom = vec![0; 0x1000];
    rom[..4].copy_from_slice(&0x8037_1240u32.to_be_bytes());
    rom.extend(code.into_iter().flat_map(u32::to_be_bytes));
    let mut machine =
        Machine::load_cartridge_test_program(CartridgeImage::from_bytes(rom).unwrap(), ENTRY)
            .unwrap();
    put_bytes(
        &mut machine,
        0x200,
        FRAMES[..2]
            .iter()
            .flatten()
            .flat_map(|sample| sample.to_be_bytes()),
    );

    machine.enable_ai_activity();
    tick(&mut machine, 20);
    assert_eq!(
        machine.take_ai_activity(),
        Some(AiActivity {
            submitted_buffers: 2,
            submitted_frames: 2,
            ..Default::default()
        })
    );
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(16), Some(0x4310_0000));
    assert_eq!(cpu.register(17), Some(0));
    assert_eq!(cpu.register(18), Some(4));
    assert_eq!(cpu.register(19).unwrap() as u32, 0xc310_0001);
    assert_eq!(cpu.register(20), Some(0));
    let queued = machine.snapshot();
    let mut digest = None;
    for _ in 0..2 {
        machine.restore(&queued);
        tick(&mut machine, 29);
        assert!(machine.audio_samples().is_none());
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(21), Some(4));
        assert_eq!(cpu.register(22), Some(0x4310_0000));
        assert_eq!(cpu.register(23), Some(8));
        tick(&mut machine, 40);
        assert!(machine.audio_samples().is_none());
        tick(&mut machine, 41);
        assert_eq!(machine.audio_samples().unwrap().samples, FRAMES[..1]);
        tick(&mut machine, 57);
        assert_eq!(machine.audio_samples().unwrap().samples, FRAMES[..2]);
        let end = machine.state_digest();
        assert_eq!(*digest.get_or_insert(end), end);
    }
}

#[test]
fn setting_the_rate_before_first_enable_preserves_two_queued_buffers() {
    // Initial enable retires at 20. Four video clocks per frame give
    // ceil(n * 4 * 93_750_000 / 48_681_818) = 8, 16, 24, 31 CPU ticks.
    let mut code = [0u32; 53];
    code[..20].copy_from_slice(&[
        0x3c08_a450, // lui t0, AI
        0x2409_0007, // addiu t1, zero, 7 (initial DACRATE)
        0xad09_0010, // sw t1, AI_DACRATE
        0x240a_0200, // addiu t2, zero, $200
        0xad0a_0000, // sw t2, AI_DRAM_ADDR
        0x240b_0008, // addiu t3, zero, 8
        0xad0b_0004, // sw t3, AI_LEN
        0x240a_0220, // addiu t2, zero, $220
        0xad0a_0000, // sw t2, AI_DRAM_ADDR
        0xad0b_0004, // sw t3, AI_LEN (second buffer)
        0x3c0d_a430, // lui t5, MI
        0x8db0_0008, // lw s0, MI_INTERRUPT
        0xad00_000c, // sw zero, AI_STATUS (acknowledge enqueue)
        0x340c_c003, // ori t4, zero, $c003 (final DACRATE, masked to 3)
        0xad0c_0010, // sw t4, AI_DACRATE
        0x8d11_000c, // lw s1, AI_STATUS
        0x8d12_0004, // lw s2, AI_LEN
        0x8db3_0008, // lw s3, MI_INTERRUPT
        0x240e_0001, // addiu t6, zero, 1
        0xad0e_0008, // sw t6, AI_CONTROL
    ]);
    code[34] = 0x8db4_0008; // MI before second frame of the first buffer
    code[36] = 0x8db5_0008; // MI after promotion of the second buffer
    code[37] = 0xad00_000c; // acknowledge promotion
    code[51] = 0x8db6_0008; // MI after final frame
    code[52] = 0x8d17_000c; // AI_STATUS after final frame

    let mut rom = vec![0; 0x1000];
    rom[..4].copy_from_slice(&0x8037_1240u32.to_be_bytes());
    rom.extend(code.into_iter().flat_map(u32::to_be_bytes));
    let mut reference =
        Machine::load_cartridge_test_program(CartridgeImage::from_bytes(rom).unwrap(), ENTRY)
            .unwrap();
    for (address, samples) in [(0x200, &FRAMES[..2]), (0x220, &FRAMES[2..])] {
        put_bytes(
            &mut reference,
            address,
            samples
                .iter()
                .flatten()
                .flat_map(|sample| sample.to_be_bytes()),
        );
    }
    tick(&mut reference, 14);
    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&reference.snapshot());
    assert!(reference.audio_samples().is_none());

    for (at, frames) in [
        (18, 0),
        (27, 0),
        (28, 1),
        (35, 1),
        (36, 2),
        (43, 2),
        (44, 3),
        (50, 3),
        (51, 4),
        (53, 4),
    ] {
        let budget = at - replay.observe_cpu().time.ticks();
        tick(&mut reference, at);
        let mixed = replay.run_integer_ir(RunRequest {
            stop_at: None,
            instruction_budget: budget,
            event_at: None,
        });
        assert_eq!(
            mixed.run,
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: budget
            }
        );
        assert_eq!(mixed.ir_retired, budget);
        assert_eq!(replay.state_digest(), reference.state_digest());
        assert_eq!(replay.audio_samples(), reference.audio_samples());
        if frames == 0 {
            assert!(reference.audio_samples().is_none());
        } else {
            let audio = reference.audio_samples().unwrap();
            assert_eq!(audio.clocks_per_sample, 4);
            assert_eq!(audio.samples, FRAMES[..frames]);
            assert!(!audio.incomplete);
        }
    }
    assert_eq!(
        &reference.observe_cpu().registers()[16..24],
        &[4, 0xffff_ffff_c110_0001, 8, 0, 0, 4, 0, 0x0310_0000]
    );
}

#[test]
fn changing_dacrate_while_gated_still_refuses_a_started_phase() {
    for (enable, bytes) in [(0xad0a_0008, 8), (0, 0)] {
        // The first case enables then pauses a nonempty transfer before it
        // emits a sample. The second schedules a zero-length entry while gated.
        let code = [
            0x3c08_a450u32, // lui t0, AI
            0x2409_0007,
            0xad09_0010, // sw t1, AI_DACRATE
            0x240a_0001,
            enable,
            0x240b_0000 | bytes,
            0xad0b_0004, // sw t3, AI_LEN
            0xad00_0008, // sw zero, AI_CONTROL
            0x240c_0009,
            0xad0c_0010, // sw t4, AI_DACRATE
        ];
        let mut rom = vec![0; 0x1000];
        rom[..4].copy_from_slice(&0x8037_1240u32.to_be_bytes());
        rom.extend(code.into_iter().flat_map(u32::to_be_bytes));
        let mut machine =
            Machine::load_cartridge_test_program(CartridgeImage::from_bytes(rom).unwrap(), ENTRY)
                .unwrap();
        tick(&mut machine, 9);
        let before = machine.state_digest();
        assert_eq!(
            run(&mut machine, 1),
            RunReport {
                exit: ExecutionExit::UnsupportedAddress {
                    address: VirtualAddress(0xffff_ffff_a450_0010),
                    access: Access::Store,
                },
                retired: 0,
            }
        );
        assert_eq!(machine.state_digest(), before);
        assert!(machine.audio_samples().is_none());
    }
}

/// A cartridge program from `code`, with two-frame PCM buffers at 0x200
/// (`FRAMES[..2]`) and 0x210 (`FRAMES[2..]`).
fn rate_change_machine(code: &[u32]) -> Machine {
    let mut rom = vec![0; 0x1000];
    rom[..4].copy_from_slice(&0x8037_1240u32.to_be_bytes());
    rom.extend(code.iter().flat_map(|word| word.to_be_bytes()));
    let mut machine =
        Machine::load_cartridge_test_program(CartridgeImage::from_bytes(rom).unwrap(), ENTRY)
            .unwrap();
    for (target, frames) in [(0x200, &FRAMES[..2]), (0x210, &FRAMES[2..])] {
        let bytes = frames
            .iter()
            .flatten()
            .flat_map(|sample| sample.to_be_bytes());
        put_bytes(&mut machine, target, bytes);
    }
    machine
}

/// Every captured frame so far, by batch: `(clocks_per_sample, frames)`.
fn captured(machine: &mut Machine) -> Vec<(u16, Vec<[i16; 2]>)> {
    std::iter::from_fn(|| machine.take_audio())
        .map(|batch| {
            assert!(!batch.incomplete);
            (batch.clocks_per_sample, batch.samples)
        })
        .collect()
}

// Deadlines below are ceil(n * (DACRATE + 1) * 93,750,000 / 48,681,818) CPU
// ticks after a buffer's start: 16, 31, 47 for DACRATE 7 and 8, 16 for 3.
// After a rate change, ceil(n * 4 * ...) follows the kept deadline.

#[test]
fn a_running_buffer_takes_a_new_rate_before_its_first_sample() {
    let mut code = vec![
        0x3c08_a450, // t0 = AI registers
        0x2409_0007,
        0xad09_0010, // AI_DACRATE = 7
        0x240a_0200,
        0xad0a_0000, // AI_DRAM_ADDR
        0x240a_0008,
        0xad0a_0004, // queue two frames while gated
        0x240c_0001,
        0xad0c_0008, // AI_CONTROL releases the DMA: the buffer starts at 9
        0x240d_0003,
        0xad0d_0010, // AI_DACRATE = 3 at tick 10, before the first sample
    ];
    code.resize(40, 0);
    let mut machine = rate_change_machine(&code);
    tick(&mut machine, 11);
    let changed = machine.snapshot();
    let mut digest = None;
    for _ in 0..2 {
        machine.restore(&changed);
        // The deadline in progress stays at the old rate's 9 + 16 = 25 and
        // the new period follows it: 25 + 8 = 33.
        tick(&mut machine, 24);
        assert!(machine.audio_samples().is_none());
        tick(&mut machine, 25);
        assert_eq!(machine.audio_samples().unwrap().samples, FRAMES[..1]);
        tick(&mut machine, 32);
        assert_eq!(machine.audio_samples().unwrap().samples, FRAMES[..1]);
        tick(&mut machine, 33);
        assert_eq!(captured(&mut machine), [(4, FRAMES[..2].to_vec())]);
        let end = machine.state_digest();
        assert_eq!(*digest.get_or_insert(end), end);
    }
}

#[test]
fn a_chained_buffer_keeps_its_deadline_in_progress_at_a_new_rate() {
    let mut code = vec![
        0x3c08_a450, // t0 = AI registers
        0x2409_0007,
        0xad09_0010, // AI_DACRATE = 7
        0x240a_0200,
        0xad0a_0000, // AI_DRAM_ADDR = first buffer
        0x240a_0008,
        0xad0a_0004, // queue two frames while gated
        0x240b_0210,
        0xad0b_0000, // AI_DRAM_ADDR = second buffer
        0xad0a_0004, // queue two more frames
        0x240c_0001,
        0xad0c_0008, // AI_CONTROL releases the DMA: the chain starts at 12
    ];
    code.resize(44, 0);
    code.extend([
        0x240d_0003,
        0xad0d_0010, // AI_DACRATE = 3 at tick 46, before the second buffer's
                     // first sample (old deadlines 28, 43, then 59)
    ]);
    code.resize(80, 0);
    let mut machine = rate_change_machine(&code);
    tick(&mut machine, 43);
    assert_eq!(machine.audio_samples().unwrap().samples, FRAMES[..2]);
    tick(&mut machine, 47);
    let changed = machine.snapshot();
    let mut digest = None;
    for _ in 0..2 {
        machine.restore(&changed);
        // The deadline in progress stays at the old rate's 12 + 47 = 59 and
        // the new period follows it: 59 + 8 = 67.
        tick(&mut machine, 58);
        assert_eq!(captured(&mut machine), [(8, FRAMES[..2].to_vec())]);
        tick(&mut machine, 59);
        tick(&mut machine, 66);
        assert_eq!(captured(&mut machine), [(4, FRAMES[2..3].to_vec())]);
        tick(&mut machine, 67);
        assert_eq!(captured(&mut machine), [(4, FRAMES[3..].to_vec())]);
        let end = machine.state_digest();
        assert_eq!(*digest.get_or_insert(end), end);
    }
}

#[test]
fn a_pause_after_a_rate_change_resumes_on_the_kept_phase() {
    let mut code = vec![
        0x3c08_a450, // t0 = AI registers
        0x2409_0007,
        0xad09_0010, // AI_DACRATE = 7
        0x240a_0200,
        0xad0a_0000, // AI_DRAM_ADDR
        0x240a_0008,
        0xad0a_0004, // queue two frames while gated
        0x240c_0001,
        0xad0c_0008, // AI_CONTROL releases the DMA: the buffer starts at 9
        0x240d_0003,
        0xad0d_0010, // AI_DACRATE = 3 at tick 10: deadlines 25, 33, 41, ...
    ];
    code.resize(28, 0);
    code.push(0xad00_0008); // AI_CONTROL = 0 at tick 28, after the first sample
    code.resize(36, 0);
    code.push(0xad0c_0008); // AI_CONTROL = 1 at tick 36, past the deadline at 33
    code.resize(60, 0);
    let mut machine = rate_change_machine(&code);
    tick(&mut machine, 25);
    assert_eq!(machine.audio_samples().unwrap().samples, FRAMES[..1]);
    // The skipped deadline at 33 reads nothing; the next one on the phase
    // is 25 + ceil(2 * 4 * 93,750,000 / 48,681,818) = 41.
    tick(&mut machine, 40);
    assert_eq!(machine.audio_samples().unwrap().samples, FRAMES[..1]);
    tick(&mut machine, 41);
    assert_eq!(captured(&mut machine), [(4, FRAMES[..2].to_vec())]);
}

#[test]
fn a_pause_after_a_mid_buffer_rate_change_resumes_on_the_kept_phase() {
    let mut code = vec![
        0x3c08_a450, // t0 = AI registers
        0x2409_0007,
        0xad09_0010, // AI_DACRATE = 7
        0x240a_0200,
        0xad0a_0000, // AI_DRAM_ADDR = first buffer
        0x240a_0008,
        0xad0a_0004, // queue two frames while gated
        0x240b_0210,
        0xad0b_0000, // AI_DRAM_ADDR = second buffer
        0xad0a_0004, // queue two more frames
        0x240c_0001,
        0xad0c_0008, // AI_CONTROL releases the DMA: the chain starts at 12
        0x240d_0003,
    ];
    code.resize(30, 0);
    // AI_DACRATE = 3 at tick 30, after the first sample (28): the deadline
    // in progress stays at 12 + 31 = 43, then 51, 59, ... at the new rate.
    code.push(0xad0d_0010);
    code.resize(44, 0);
    code.push(0xad00_0008); // AI_CONTROL = 0 at tick 44
    code.resize(56, 0);
    code.push(0xad0c_0008); // AI_CONTROL = 1 at tick 56, past 51
    code.resize(80, 0);
    let mut machine = rate_change_machine(&code);
    tick(&mut machine, 42);
    assert_eq!(captured(&mut machine), [(8, FRAMES[..1].to_vec())]);
    tick(&mut machine, 43);
    assert_eq!(captured(&mut machine), [(4, FRAMES[1..2].to_vec())]);
    // The deadline at 51 passes while paused; the next on the kept phase
    // is 43 + ceil(2 * 4 * 93,750,000 / 48,681,818) = 59.
    tick(&mut machine, 58);
    assert!(machine.audio_samples().is_none());
    tick(&mut machine, 59);
    assert_eq!(captured(&mut machine), [(4, FRAMES[2..3].to_vec())]);
}

#[test]
fn a_second_rate_change_keeps_the_first_kept_deadline() {
    let mut code = vec![
        0x3c08_a450, // t0 = AI registers
        0x2409_0007,
        0xad09_0010, // AI_DACRATE = 7
        0x240a_0200,
        0xad0a_0000, // AI_DRAM_ADDR
        0x240a_0008,
        0xad0a_0004, // queue two frames while gated
        0x240c_0001,
        0xad0c_0008, // AI_CONTROL releases the DMA: the buffer starts at 9
        0x240d_0003,
        0xad0d_0010, // AI_DACRATE = 3 at tick 10: the deadline at 25 stays
        0x240e_000f,
        0xad0e_0010, // AI_DACRATE = 15 at tick 12: it still stays
        0xad00_0008, // AI_CONTROL = 0 at tick 13, before that deadline
        0xad0c_0008, // AI_CONTROL = 1 at tick 14: resume before it
    ];
    code.resize(80, 0);
    let mut machine = rate_change_machine(&code);
    tick(&mut machine, 24);
    assert!(machine.audio_samples().is_none());
    tick(&mut machine, 25);
    assert_eq!(machine.audio_samples().unwrap().samples, FRAMES[..1]);
    // The second frame follows at the last rate: 25 + ceil(16 * 93,750,000
    // / 48,681,818) = 25 + 31 = 56.
    tick(&mut machine, 55);
    assert_eq!(machine.audio_samples().unwrap().samples, FRAMES[..1]);
    tick(&mut machine, 56);
    assert_eq!(captured(&mut machine), [(16, FRAMES[..2].to_vec())]);
}
