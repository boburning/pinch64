// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    BootTelevision, CartridgeImage, EepromMode, ExecutionExit, FlashModel, GuestTime,
    Ipl3BootError, Machine, PhysicalAddress, RdpCommands, RdpOutput, RunReport, RunRequest,
    SaveDevice, SaveSource, Snapshot, SnapshotError, VirtualAddress,
};

const LIBDRAGON: &[u8; 4096] = include_bytes!("fixtures/libdragon-ipl3-compat.z64");
const IPL3_ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_a400_0040);
const SP_CLEAR_REQUESTED: VirtualAddress = VirtualAddress(0xffff_ffff_a400_03d4);
/// No_Op sets no RDP state and reads no RDRAM: a reference submission of the
/// same length that records the same state as a rendered fill rectangle. It
/// also takes as long as a rectangle drawn before any scissor is set, which
/// covers nothing, so cache fills wait beside either list alike.
const NO_OP: u32 = 0;
const FIRST_CHIP_CURRENT_ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_a400_04dc);

#[test]
fn authenticated_ipl3_profiles_select_the_sram_board() {
    for start in [
        Machine::start_ntsc_6102_ipl3 as fn(CartridgeImage) -> Result<Machine, Ipl3BootError>,
        Machine::start_pal_7101_ipl3,
    ] {
        for unit in [1, 2, 4] {
            let mut bytes = LIBDRAGON.to_vec();
            bytes[0x3c..0x40].copy_from_slice(&[b'E', b'D', 0, 0x30]);
            for chunk in bytes.chunks_exact_mut(unit) {
                chunk.reverse();
            }
            let image = CartridgeImage::from_bytes(bytes).unwrap();
            let machine = start(image).unwrap();
            assert_eq!(machine.observe_cpu().pc, IPL3_ENTRY);
            assert_eq!(machine.observe_cpu().time.ticks(), 0);
            assert_eq!(machine.cartridge_eeprom_bytes(), None);
            assert!(
                machine
                    .cartridge_sram()
                    .unwrap()
                    .iter()
                    .all(|&byte| byte == 0xff)
            );

            let mut restored = Machine::new(VirtualAddress(0));
            restored.restore(&machine.snapshot());
            assert_eq!(restored.state_digest(), machine.state_digest());
            assert_eq!(restored.cartridge_sram(), machine.cartridge_sram());
        }
    }
}

#[test]
fn authenticated_ipl3_profiles_pick_up_eeprom_from_each_image_byte_order() {
    for (start, tv) in [
        (
            Machine::start_ntsc_6102_ipl3 as fn(CartridgeImage) -> Result<Machine, Ipl3BootError>,
            1,
        ),
        (Machine::start_pal_7101_ipl3, 0),
    ] {
        for (save, size) in [(0x10, 512), (0x20, 2048)] {
            for unit in [1, 2, 4] {
                let mut bytes = LIBDRAGON.to_vec();
                // The save declaration precedes the authenticated IPL3 area.
                bytes[0x3c..0x40].copy_from_slice(&[b'E', b'D', 0, save]);
                for chunk in bytes.chunks_exact_mut(unit) {
                    chunk.reverse();
                }
                let image = CartridgeImage::from_bytes(bytes).unwrap();
                let mut machine = start(image).unwrap();
                let cpu = machine.observe_cpu();
                assert_eq!(cpu.pc, IPL3_ENTRY);
                assert_eq!(cpu.time.ticks(), 0);
                assert_eq!(cpu.register(20), Some(tv));
                let blank = vec![0xff; size];
                assert_eq!(machine.cartridge_eeprom_bytes(), Some(blank.as_slice()));
                let snapshot = machine.snapshot();
                machine = Machine::new(VirtualAddress(0));
                machine.restore(&snapshot);
                assert_eq!(machine.cartridge_eeprom_bytes(), Some(blank.as_slice()));
            }
        }
    }
}

#[test]
fn authentic_cartridge_guest_reads_committed_sram_after_cold_restart() {
    check_sram_cold_restart(0x30, 32 * 1024, 0x0800, 0);
}

#[test]
fn authentic_cartridge_guest_reads_third_sram_bank_after_cold_restart() {
    check_sram_cold_restart(0x40, 96 * 1024, 0x0808, 64 * 1024);
}

#[test]
fn authentic_cartridge_guest_reads_contiguous_sram_after_cold_restart() {
    check_sram_cold_restart(0x60, 128 * 1024, 0x0801, 64 * 1024);
}

fn check_sram_cold_restart(save_code: u8, capacity: usize, pi_address_upper: u32, offset: usize) {
    const RECORD: [u8; 8] = [0x10, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef];
    // This compatibility payload first reads the configured SRAM. On a
    // blank board it writes a record. Later boots read the same record.
    let payload = [
        0x3c08_a460u32,                 // t0 = PI registers
        0x3c09_0000 | pi_address_upper, // t1 = physical PI address of the record
        0x240a_2000,                    // t2 = physical buffer
        0xad0a_0000,                    // PI_DRAM_ADDR
        0xad09_0004,                    // PI_CART_ADDR
        0x240b_0007,                    // t3 = 8 bytes minus one
        0xad0b_000c,                    // PI_WR_LEN reads the SRAM record
        0x8d0c_0010,                    // poll PI_STATUS.DMA_BUSY
        0x318c_0001,
        0x1580_fffd,
        0,
        0x240c_0002,
        0xad0c_0010, // clear PI completion interrupt
        0x3c0d_a000, // t5 = uncached RDRAM
        0x8db0_2000, // lw s0, first record word
        0x9db1_2004, // lwu s1, second record word
        0x0000_7027, // t6 = all ones, erased SRAM
        0x160e_0010, // if not erased, branch to the final boundary
        0,
        0x3c0f_1023,
        0x35ef_4567,
        0xadaf_2000,
        0x3c0f_89ab,
        0x35ef_cdef,
        0xadaf_2004,
        0xad0a_0000,
        0xad09_0004,
        0xad0b_0008, // PI_RD_LEN writes the new SRAM record
        0x8d0c_0010, // poll PI_STATUS.DMA_BUSY
        0x318c_0001,
        0x1580_fffd,
        0,
        0x240c_0002,
        0xad0c_0010, // clear PI completion interrupt
        0,           // final boundary
    ];
    let mut rom = LIBDRAGON.to_vec();
    rom[0x10..0x14].copy_from_slice(&(4 * payload.len() as u32).to_be_bytes());
    rom[0x3c..0x40].copy_from_slice(&[b'E', b'D', b'E', save_code]);
    rom.extend(payload.into_iter().flat_map(u32::to_be_bytes));
    let request = RunRequest {
        stop_at: Some(VirtualAddress(
            0xffff_ffff_8000_0400 + 4 * (payload.len() - 1) as u64,
        )),
        instruction_budget: 2_000_000,
        event_at: None,
    };

    let cartridge = CartridgeImage::from_bytes(rom.clone()).unwrap();
    let mut first = Machine::start_cartridge_ipl3(cartridge).unwrap();
    let first_run = first.run(request);
    assert_eq!(first_run.exit, ExecutionExit::ReachedPc, "{first_run:?}");
    assert_eq!(first.observe_cpu().register(16), Some(u64::MAX));
    assert_eq!(first.observe_cpu().register(17), Some(0xffff_ffff));
    let committed = first.cartridge_sram_bytes().unwrap();
    assert_eq!(committed.len(), capacity);
    let (before, tail) = committed.split_at(offset);
    let (record, after) = tail.split_at(RECORD.len());
    assert_eq!(record, RECORD);
    assert!(before.iter().chain(after).all(|&byte| byte == 0xff));

    let cartridge = CartridgeImage::from_bytes(rom).unwrap();
    let mut restarted =
        Machine::start_cartridge_ipl3_with_save(cartridge, committed.into()).unwrap();
    assert_eq!(restarted.observe_cpu().pc, IPL3_ENTRY);
    assert_eq!(restarted.observe_cpu().time.ticks(), 0);
    let restart = restarted.run(request);
    assert_eq!(restart.exit, ExecutionExit::ReachedPc, "{restart:?}");
    assert!(restart.retired < first_run.retired);
    assert_eq!(restarted.observe_cpu().register(16), Some(0x1023_4567));
    assert_eq!(restarted.observe_cpu().register(17), Some(0x89ab_cdef));
    assert_eq!(
        restarted.observe_bytes(PhysicalAddress(0x2000), 8),
        Some(RECORD.as_slice())
    );
    assert_eq!(restarted.cartridge_sram_bytes(), Some(committed));
}

#[test]
fn verified_cartridge_enters_and_executes_the_guest_ipl3_from_dmem() {
    // N64brew IPL and PIF, revs. 5596 and 5759. The authenticated payload
    // starts at ROM + 0x40, enters DMEM at +0x40, with cold NTSC boot flags.
    for unit in [1, 2, 4] {
        let mut bytes = LIBDRAGON.to_vec();
        for chunk in bytes.chunks_exact_mut(unit) {
            chunk.reverse();
        }
        let mut machine =
            Machine::start_ntsc_6102_ipl3(CartridgeImage::from_bytes(bytes).unwrap()).unwrap();
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.pc, IPL3_ENTRY);
        assert_eq!(cpu.time.ticks(), 0);
        assert_eq!(cpu.delay_slot, None);
        for (register, expected) in [
            (19, 0),                     // cartridge
            (20, 1),                     // NTSC
            (21, 0),                     // cold reset
            (22, 0x3f),                  // IPL3 seed
            (23, 1),                     // PIF version flag
            (29, 0xffff_ffff_a400_1ff0), // IPL1 stack handoff
        ] {
            assert_eq!(cpu.register(register), Some(expected), "r{register}");
        }

        let snapshot = machine.snapshot();
        let initial = machine.state_digest();
        let mut completed = None;
        for _ in 0..2 {
            // The pinned libdragon cold trace applies AutoCC, enables
            // RX/TX and enters standard mode after two more wait loops.
            // It broadcasts RDRAM Delay in repeat mode and proceeds to the
            // callback's first SP DMA busy poll, then starts a full-bank
            // RDRAM-to-IMEM clear before the callback returns.
            assert_eq!(
                machine.run(RunRequest {
                    stop_at: Some(SP_CLEAR_REQUESTED),
                    instruction_budget: 4000,
                    event_at: None,
                }),
                RunReport {
                    exit: ExecutionExit::ReachedPc,
                    retired: 2413,
                }
            );
            assert_eq!(machine.observe_cpu().pc, SP_CLEAR_REQUESTED);
            // The unmodified program broadcasts the initial chip registers,
            // remaps device 0, enables it and reads its Mode via MI Upper.
            // The current programming callback runs only after that succeeds.
            assert_eq!(
                machine.run(RunRequest {
                    stop_at: Some(FIRST_CHIP_CURRENT_ENTRY),
                    instruction_budget: 400,
                    event_at: None,
                }),
                RunReport {
                    exit: ExecutionExit::ReachedPc,
                    retired: 134,
                }
            );
            let cpu = machine.observe_cpu();
            assert_eq!(cpu.pc, FIRST_CHIP_CURRENT_ENTRY);
            assert_eq!(cpu.register(4), Some(0)); // first chip
            assert_eq!(cpu.register(5), Some(0)); // manual current control
            assert_eq!(cpu.register(6), Some(0)); // first requested value
            let digest = machine.state_digest();
            assert_eq!(*completed.get_or_insert(digest), digest);
            machine = Machine::new(VirtualAddress(0));
            machine.restore(&snapshot);
            assert_eq!(machine.state_digest(), initial);
        }
    }
}

fn production_ipl3_with_elf(elf: &[u8]) -> Vec<u8> {
    // Libdragon scans 256-byte-aligned ROM locations for the ELF. Leave
    // earlier aligned locations empty to exercise that search.
    let mut rom = include_bytes!("fixtures/libdragon-ipl3-prod.z64").to_vec();
    rom.resize(rom.len().next_multiple_of(256) + 2 * 256, 0);
    rom.extend_from_slice(elf);
    rom
}

fn production_ipl3_rom(payload: &[u32]) -> Vec<u8> {
    let header = [
        0x7f45_4c46u32,
        0x0102_0100,
        0,
        0,           // ELF32, big-endian, version 1
        0x0002_0008, // executable for MIPS
        1,           // version
        0x8000_2404, // ELF entrypoint after the leading BREAK
        52,          // program header offset
        0,           // section header offset
        0x2000_0000, // MIPS III
        0x0034_0020, // ELF header size 52, program header entry size 32
        0x0001_0000, // one program header, no section header entry size
        0,           // no section headers
    ];
    let payload_size = size_of_val(payload) as u32;
    let program_header = [
        1u32,        // PT_LOAD
        0x100,       // segment offset from ELF start
        0x8000_2400, // virtual and physical load addresses
        0x8000_2400,
        payload_size, // file and memory sizes
        payload_size,
        5,     // executable and readable
        0x100, // segment alignment
    ];
    let mut elf: Vec<_> = header
        .into_iter()
        .chain(program_header)
        .flat_map(u32::to_be_bytes)
        .collect();
    elf.resize(0x100, 0);
    elf.extend(payload.iter().copied().flat_map(u32::to_be_bytes));
    production_ipl3_with_elf(&elf)
}

#[test]
fn production_ipl3_loads_and_executes_a_big_endian_mips_elf() {
    let words = [
        0x0000_000du32, // BREAK if execution incorrectly starts at the segment base
        0x3c08_a000,    // lui t0, $a000
        0x2402_2468,    // addiu v0, zero, $2468
        0xad02_2000,    // sw v0, $2000(t0)
        0,
    ];
    let payload: Vec<_> = words.into_iter().flat_map(u32::to_be_bytes).collect();
    let cartridge = CartridgeImage::from_bytes(production_ipl3_rom(&words)).unwrap();
    assert_eq!(cartridge.header().entry_word, 0x8000_0400);
    let mut machine = Machine::start_cartridge_ipl3(cartridge).unwrap();
    assert_eq!(machine.observe_cpu().pc, IPL3_ENTRY);
    assert_eq!(machine.observe_cpu().time.ticks(), 0);
    let result = machine.run(RunRequest {
        stop_at: Some(VirtualAddress(0xffff_ffff_8000_2410)),
        instruction_budget: 2_000_000,
        event_at: None,
    });
    assert_eq!(result.exit, ExecutionExit::ReachedPc);
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(0x2400), payload.len()),
        Some(payload.as_slice())
    );
    assert_eq!(machine.observe_word(PhysicalAddress(0x2000)), Some(0x2468));
}

fn production_ipl3_compressed_payload() -> Vec<u8> {
    let words = [
        0x0000_000du32, // BREAK if execution starts at the load address
        0x3c08_a000,    // lui t0, $a000, uncached RDRAM
        0x9d03_29f0,    // lwu v1, first word of the decoded trailer
        0xad03_2000,    // sw v1, $2000(t0)
        0,
    ];
    let pattern = [0x1029_3847, 0xa1b2_c3d4, 0x5656_5656, 0x6565_6565];
    let trailer = [0x789a_bcde, 0x1324_3546, 0xa5b6_c7d8, 0x197b_5d3f];
    words
        .into_iter()
        .chain(pattern.into_iter().cycle().take(375))
        .chain(trailer)
        .flat_map(u32::to_be_bytes)
        .collect()
}

#[test]
fn production_ipl3_executes_the_guest_lz4_decoder_and_replays_the_payload() {
    let elf = include_bytes!("fixtures/libdragon-ipl3-lz4.elf");
    let decoded = production_ipl3_compressed_payload();
    let cartridge = CartridgeImage::from_bytes(production_ipl3_with_elf(elf)).unwrap();
    let mut machine = Machine::start_cartridge_ipl3(cartridge).unwrap();
    assert_eq!(machine.observe_cpu().pc, IPL3_ENTRY);
    let request = RunRequest {
        stop_at: Some(VirtualAddress(0xffff_ffff_8000_2410)),
        instruction_budget: 2_000_000,
        event_at: None,
    };
    let snapshot = machine.snapshot();
    let mut completed = None;
    for _ in 0..2 {
        let result = machine.run(request);
        assert_eq!(result.exit, ExecutionExit::ReachedPc, "{result:?}");
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(0x2400), decoded.len()),
            Some(decoded.as_slice())
        );
        assert_eq!(
            machine.observe_word(PhysicalAddress(0x2000)),
            Some(0x789a_bcde)
        );
        let run = (result, machine.state_digest());
        assert_eq!(*completed.get_or_insert(run), run);
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&snapshot);
    }
}

#[test]
fn production_ipl3_resumes_the_guest_aplib_decoder_during_cartridge_dma() {
    const PI_STATUS_READ: VirtualAddress = VirtualAddress(0xffff_ffff_803f_f780);
    const PAYLOAD_END: VirtualAddress = VirtualAddress(0xffff_ffff_8000_2410);
    const STAGING: PhysicalAddress = PhysicalAddress(0x29d8);
    const OUTPUT: PhysicalAddress = PhysicalAddress(0x2400);
    let elf = include_bytes!("fixtures/libdragon-ipl3-aplib.elf");
    let decoded = production_ipl3_compressed_payload();
    let cartridge = CartridgeImage::from_bytes(production_ipl3_with_elf(elf)).unwrap();
    let mut machine = Machine::start_cartridge_ipl3(cartridge).unwrap();

    // The production loader places the decoder on its stack. Its first
    // wait loop reads PI_STATUS before the compressed segment reaches RAM.
    assert_eq!(
        machine
            .run(RunRequest {
                stop_at: Some(PI_STATUS_READ),
                instruction_budget: 2_000_000,
                event_at: None,
            })
            .exit,
        ExecutionExit::ReachedPc
    );
    assert_eq!(machine.observe_cpu().register(8).unwrap() & 1, 1);
    assert_eq!(machine.observe_bytes(STAGING, 54), Some(&[0; 54][..]));
    assert_eq!(
        machine.observe_bytes(OUTPUT, decoded.len()),
        Some(&[0; 1536][..])
    );

    let snapshot = machine.snapshot();
    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&snapshot);
    let mut completed = None;
    for candidate in [&mut machine, &mut replay] {
        let result = candidate.run(RunRequest {
            stop_at: Some(PAYLOAD_END),
            instruction_budget: 2_000_000,
            event_at: None,
        });
        assert_eq!(result.exit, ExecutionExit::ReachedPc, "{result:?}");
        assert_eq!(
            candidate.observe_bytes(OUTPUT, decoded.len()),
            Some(decoded.as_slice())
        );
        assert_eq!(
            candidate.observe_word(PhysicalAddress(0x2000)),
            Some(0x789a_bcde)
        );
        let outcome = (result, candidate.state_digest());
        assert_eq!(*completed.get_or_insert(outcome), outcome);
    }
}

#[test]
fn production_ipl3_restores_guest_shrinkler_with_live_cached_decoder_state() {
    const OUTPUT: PhysicalAddress = PhysicalAddress(0x2400);
    const AFTER_MATCH: VirtualAddress = VirtualAddress(0xffff_ffff_803f_f6bc);
    const PAYLOAD_END: VirtualAddress = VirtualAddress(0xffff_ffff_8000_2410);
    let elf = include_bytes!("fixtures/libdragon-ipl3-shrinkler.elf");
    let decoded = production_ipl3_compressed_payload();
    let cartridge = CartridgeImage::from_bytes(production_ipl3_with_elf(elf)).unwrap();
    let mut machine = Machine::start_cartridge_ipl3(cartridge).unwrap();

    // The decoder has copied a match and is about to resume decoding. The output
    // pointer has advanced, and the first 32 bytes remain in the guest
    // data cache along with the range decoder's stack contexts.
    let mut previous_output = 0xffff_ffff_8000_2400;
    loop {
        assert_eq!(
            machine
                .run(RunRequest {
                    stop_at: Some(AFTER_MATCH),
                    instruction_budget: 2_000_000,
                    event_at: None,
                })
                .exit,
            ExecutionExit::ReachedPc
        );
        let output = machine.observe_cpu().register(6).unwrap();
        assert!(output > previous_output);
        if output >= 0xffff_ffff_8000_2425 {
            break;
        }
        previous_output = output;
        assert_eq!(
            machine.run(RunRequest {
                stop_at: None,
                instruction_budget: 1,
                event_at: None,
            }),
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: 1,
            }
        );
    }
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(6), Some(0xffff_ffff_8000_2425));
    assert_eq!(cpu.register(29), Some(0xffff_ffff_803f_ed38));
    assert_eq!(machine.observe_bytes(OUTPUT, 32), Some(&[0; 32][..]));

    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&machine.snapshot());
    let request = RunRequest {
        stop_at: Some(PAYLOAD_END),
        instruction_budget: 2_000_000,
        event_at: None,
    };
    let mut completed = None;
    for candidate in [&mut machine, &mut replay] {
        let run = candidate.run(request);
        assert_eq!(run.exit, ExecutionExit::ReachedPc, "{run:?}");
        assert_eq!(
            candidate.observe_bytes(OUTPUT, decoded.len()),
            Some(decoded.as_slice())
        );
        assert_eq!(
            candidate.observe_word(PhysicalAddress(0x2000)),
            Some(0x789a_bcde)
        );
        let outcome = (run, candidate.state_digest());
        assert_eq!(*completed.get_or_insert(outcome), outcome);
    }
}

#[test]
fn production_ipl3_guest_uses_the_destination_audio_clock() {
    let mut payload = vec![
        0x0000_000d, // trap if execution starts at the segment base
        0x3c08_a450, // t0 = AI registers
        0x3c09_a000, // t1 = uncached RDRAM
        0x3c0a_1234,
        0x354a_fffe,
        0xad2a_3000, // first stereo frame
        0x3c0a_8000,
        0x354a_0003,
        0xad2a_3004, // second stereo frame
        0x340a_003f,
        0xad0a_0010, // AI_DACRATE = 63, so one frame every 64 video clocks
        0x340a_000f,
        0xad0a_0014, // AI_BITRATE = 15 for signed 16-bit stereo
        0x340a_3000,
        0xad0a_0000, // AI_DRAM_ADDR
        0x340a_0001,
        0xad0a_0008, // AI_CONTROL enables DMA
        0x340a_0008,
        0xad0a_0004, // AI_LEN queues both frames
    ];
    let queued = VirtualAddress(0xffff_ffff_8000_2400 + 4 * payload.len() as u64);
    // Ceil(n * 64 * 93,750,000 / video_clock) for the two regions below.
    payload.resize(payload.len() + 247, 0);
    let frames = [[0x1234, -2], [i16::MIN, 3]];
    for (destination, television, clock_hz, first_tick, second_tick) in [
        (b'E', 1, 48_681_818, 124, 247),
        (b'P', 0, 49_656_530, 121, 242),
    ] {
        let mut rom = production_ipl3_rom(&payload);
        rom[0x3e] = destination;
        let image = CartridgeImage::from_bytes(rom).unwrap();
        let mut machine = Machine::start_cartridge_ipl3(image).unwrap();
        assert_eq!(machine.observe_cpu().pc, IPL3_ENTRY);
        assert_eq!(machine.observe_cpu().register(20), Some(television));
        let report = machine.run(RunRequest {
            stop_at: Some(queued),
            instruction_budget: 2_000_000,
            event_at: None,
        });
        assert_eq!(report.exit, ExecutionExit::ReachedPc);
        assert_ipl3_audio_replay(&mut machine, frames, clock_hz, [first_tick, second_tick]);
    }
}

fn assert_ipl3_audio_replay(
    machine: &mut Machine,
    frames: [[i16; 2]; 2],
    clock_hz: u32,
    [first_tick, second_tick]: [u64; 2],
) {
    assert!(machine.audio_samples().is_none());
    let snapshot = machine.snapshot();
    let mut digest = None;
    for _ in 0..2 {
        *machine = Machine::new(VirtualAddress(0));
        machine.restore(&snapshot);
        // Count guest ticks, which memory stalls separate from retirements.
        let start = machine.observe_cpu().time.ticks();
        for (deadline, count) in [
            (first_tick - 1, 0),
            (first_tick, 1),
            (second_tick - 1, 1),
            (second_tick, 2),
        ] {
            let at = GuestTime::from_ticks(start + deadline);
            assert_eq!(
                machine
                    .run(RunRequest {
                        stop_at: None,
                        instruction_budget: second_tick,
                        event_at: Some(at),
                    })
                    .exit,
                ExecutionExit::EventDue { at }
            );
            if count == 0 {
                assert!(machine.audio_samples().is_none());
            } else {
                let audio = machine.audio_samples().unwrap();
                assert_eq!((audio.clock_hz, audio.clocks_per_sample), (clock_hz, 64));
                assert_eq!(audio.samples, frames[..count]);
                assert!(!audio.incomplete);
            }
        }
        let current = machine.state_digest();
        assert_eq!(*digest.get_or_insert(current), current);
    }
}

#[test]
fn production_ipl3_replays_pcm_generated_by_the_rsp_and_consumed_by_ai() {
    use pinch64_core::ControllerState;

    const ELF_SEGMENT: u64 = 0xffff_ffff_8000_2400;
    const UCODE: u32 = 0x2600;
    const POLL: u32 = 0x2700;
    const PCM: u32 = 0x3000;
    let microcode = [
        0x8c01_0003u32, // lw r1, 3(zero), complete Joybus wire reply in DMEM
        0xac01_0020,    // sw r1, $20(zero), first stereo frame
        0x3c01_8000,    // lui r1, $8000
        0x3421_2468,    // ori r1, r1, $2468
        0xac01_0024,    // sw r1, $24(zero), second stereo frame
        0x2401_0020,
        0x4081_0000, // mtc0 r1, SP_MEM_ADDR
        0x3401_0000 | PCM,
        0x4081_0800, // mtc0 r1, SP_DRAM_ADDR
        0x4080_1800, // mtc0 zero, SP_WR_LEN, one eight-byte beat
        0x0000_000d, // break
    ];
    let mut payload = vec![
        0x0000_000d, // trap if execution starts before the ELF entry
        0x3c0e_a480, // t6 = SI registers
        0x3c0f_1fc0, // t7 = physical PIF RAM
        0x35ef_07c0,
        0x340b_0000 | POLL,
        0xadcb_0000, // SI_DRAM_ADDR selects ELF Joybus frame
        0xadcf_0010, // SI WR64B configures the poll
        0,
        0x8dd1_0018, // s1 = SI_STATUS after the old two-tick deadline
        0x8dcb_0018, // poll SI_STATUS before read issue
        0x316b_0003,
        0x1560_fffd,
        0x340b_0000 | POLL, // delay slot restores the frame address
    ];
    payload.extend([
        0xadc0_0018, // acknowledge upload so the next IRQ belongs to RD64B
        0xadcb_0000, // reset SI_DRAM_ADDR for an in-place reply
        0x3c0a_a000, // t2 = uncached RDRAM
    ]);
    let poll_issue = VirtualAddress(ELF_SEGMENT + 4 * payload.len() as u64);
    payload.push(0xadcf_0004); // SI RD64B samples held controller state
    let poll_pending = VirtualAddress(ELF_SEGMENT + 4 * payload.len() as u64);
    payload.extend([
        0,
        0x8dd2_0018,              // s2 = SI_STATUS after the old two-tick read deadline
        0x9153_0000 | (POLL + 3), // lbu s3, first button byte
        0x1260_fffe,              // wait for the first changed beat
        0,
        0x8d54_0000 | (POLL + 60), // lw s4, last word (still configure)
        0x8dd5_0018,               // s5 = SI_STATUS during publication
        0x8dd6_0000,               // s6 = SI_DRAM_ADDR
    ]);
    let split = VirtualAddress(ELF_SEGMENT + 4 * payload.len() as u64);
    payload.extend([
        0x8dcb_0018, // wait for the reply before SP DMA reads it
        0x316b_0003,
        0x1560_fffd,
        0,
        0x3c08_a404, // t0 = SP registers, after SI publishes the response
        0x3c09_a408, // t1 = SP PC register
        0xad20_0000, // install IMEM entry 0 while the RSP is halted
        0xad00_0000, // SP_MEM_ADDR selects DMEM at zero
        0x340b_0000 | POLL,
        0xad0b_0004, // SP_DRAM_ADDR selects the Joybus response
        0x340b_0007,
        0xad0b_0008, // SP_RD_LEN copies one eight-byte beat to DMEM
        0x8d0b_0018, // poll SP_DMA_BUSY before loading the next transfer
        0x1560_fffe,
        0,
        0x340b_1000,
        0xad0b_0000, // SP_MEM_ADDR selects IMEM
        0x340b_0000 | UCODE,
        0xad0b_0004, // SP_DRAM_ADDR selects ELF microcode
        0x340b_0000 | (size_of_val(&microcode) as u32 - 1),
        0xad0b_0008, // SP_RD_LEN loads IMEM
        0x8d0b_0018, // poll SP_DMA_BUSY
        0x1560_fffe,
        0,
        0x340b_0005, // clear HALT and BROKE
        0xad0b_0010, // release the RSP
    ]);
    let rsp_started = VirtualAddress(ELF_SEGMENT + 4 * payload.len() as u64);
    payload.extend([
        0x340c_0003, // t4 = expected HALT | BROKE
        0x8d0b_0010, // poll SP_STATUS
        0x316b_0003,
        0x156c_fffd,
        0,
        0x8d0b_0018, // poll SP_DMA_BUSY before giving the buffer to AI
        0x1560_fffe,
        0,
        0x8d30_0000, // s0 = final SP PC
        0x3c0d_a450, // t5 = AI registers
        0x340b_003f,
        0xadab_0010, // AI_DACRATE = 63
        0x340b_000f,
        0xadab_0014, // AI_BITRATE = 15
        0x340b_0000 | PCM,
        0xadab_0000, // AI_DRAM_ADDR
        0x340b_0001,
        0xadab_0008, // AI_CONTROL enables DMA
        0x340b_0008,
        0xadab_0004, // AI_LEN queues the RSP-produced stereo frames
    ]);
    let ai_queued = VirtualAddress(ELF_SEGMENT + 4 * payload.len() as u64);
    payload.extend([0x1000_ffff, 0]); // stay here while AI drains the buffer
    payload.resize(((UCODE - 0x2400) / 4) as usize, 0);
    payload.extend(microcode);
    payload.resize(((POLL - 0x2400) / 4) as usize, 0);
    let mut request = [0; 16];
    request[0] = 0x0104_0100; // one TX byte, four RX bytes, poll command
    request[1] = 0x0000_00fe; // end of Joybus packets
    request[15] = 1; // configure Joybus on the write
    payload.extend(request);
    let mut rom = production_ipl3_rom(&payload);
    rom[0x3e] = b'E';
    let mut machine =
        Machine::start_cartridge_ipl3(CartridgeImage::from_bytes(rom).unwrap()).unwrap();
    let run = |machine: &mut Machine, stop_at, instruction_budget| {
        machine.run(RunRequest {
            stop_at,
            instruction_budget,
            event_at: None,
        })
    };
    let before_poll = run(&mut machine, Some(poll_issue), 2_000_000);
    assert_eq!(
        before_poll.exit,
        ExecutionExit::ReachedPc,
        "{before_poll:?}"
    );
    assert_eq!(machine.observe_cpu().register(17).unwrap() & 1, 1);
    assert!(machine.set_controller(ControllerState {
        buttons: 0x8511,
        x: 127,
        y: -119,
    }));
    let sampled_at = machine.observe_cpu().time;
    assert_eq!(
        run(&mut machine, Some(poll_pending), 1),
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: 1,
        }
    );
    assert_eq!(machine.last_controller_sample(), Some(sampled_at));
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(POLL + 3), 4),
        Some(&[0; 4][..])
    );

    // Changing the held controls while SI is pending leaves the
    // already sampled wire bytes intact on both trajectories.
    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&machine.snapshot());
    for candidate in [&mut machine, &mut replay] {
        assert!(candidate.set_controller(ControllerState {
            buttons: 0x2040,
            x: -7,
            y: 34,
        }));
        let observed = run(candidate, Some(split), 90_000);
        assert_eq!(observed.exit, ExecutionExit::ReachedPc, "{observed:?}");
        let cpu = candidate.observe_cpu();
        assert_eq!(cpu.register(19), Some(0x85));
        assert_eq!(cpu.register(20), Some(1));
        assert_eq!(cpu.register(21), Some(1));
        assert_eq!(cpu.register(22), Some(u64::from(POLL + 8)));
    }
    assert_eq!(machine.state_digest(), replay.state_digest());
    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&machine.snapshot());
    for candidate in [&mut machine, &mut replay] {
        let started = run(candidate, Some(rsp_started), 90_000);
        assert_eq!(
            candidate.observe_bytes(PhysicalAddress(POLL + 60), 4),
            Some(&[0; 4][..])
        );
        assert_eq!(candidate.observe_cpu().register(18).unwrap() & 1, 1);
        assert_eq!(started.exit, ExecutionExit::ReachedPc, "{started:?}");
        assert_eq!(candidate.last_controller_sample(), Some(sampled_at));
        assert_eq!(
            candidate.observe_bytes(PhysicalAddress(POLL), 8),
            Some(&[1, 4, 1, 0x85, 0x11, 0x7f, 0x89, 0xfe][..])
        );
        assert_eq!(
            candidate.observe_bytes(PhysicalAddress(PCM), 8),
            Some(&[0; 8][..])
        );
        assert!(candidate.audio_samples().is_none());
    }
    assert_eq!(machine.state_digest(), replay.state_digest());
    let rsp_pending = machine.snapshot();

    let mut queued_digest = None;
    for _ in 0..2 {
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&rsp_pending);
        let queued = run(&mut machine, Some(ai_queued), 1_024);
        assert_eq!(queued.exit, ExecutionExit::ReachedPc, "{queued:?}");
        assert_eq!(
            machine.observe_cpu().register(16),
            Some(size_of_val(&microcode) as u64)
        );
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(PCM), 8),
            Some(&[0x85, 0x11, 0x7f, 0x89, 0x80, 0, 0x24, 0x68][..])
        );
        assert!(machine.audio_samples().is_none());
        let digest = machine.state_digest();
        assert_eq!(*queued_digest.get_or_insert(digest), digest);
    }

    // Ceil(n * 64 * 93,750,000 / 48,681,818) gives NTSC deadlines 124 and 247.
    assert_ipl3_audio_replay(
        &mut machine,
        [[-31_471, 32_649], [i16::MIN, 0x2468]],
        48_681_818,
        [124, 247],
    );
}

#[test]
fn production_ipl3_guest_reads_programmed_flashram_after_cold_restart() {
    // The ED declaration names a board, not a chip. The pinned ares
    // table lists NMQ as Flash with an unknown model. Both use Pinch64's
    // Matsushita fallback, with different evidence for the board.
    for (header, source) in [
        (b"\0EDE\x50", SaveSource::Homebrew),
        (b"NMQE\0", SaveSource::HeaderHint),
    ] {
        check_flashram_cold_restart(
            header,
            (FlashModel::Matsushita, source),
            0x9180,
            0x1111_8001_0032_00f1,
            [0x0001_0001, 0x0001_0001, 0x0084_0084],
        );
    }
}

#[test]
fn production_ipl3_guest_reads_programmed_mx29l1100_after_cold_restart() {
    // ares 99a40a48677075c4b6b120ef69c656fe48fbed98 maps retail NZS to MX29L1100
    // in mia/medium/nintendo-64.cpp. The IPL3 fixture and ELF are authored.
    // N64brew Flash rev. 5773 describes the stale first status halfword.
    // The pinned ares flash.cpp returns the last halfword read before A5.
    check_flashram_cold_restart(
        b"NZSJ\0",
        (FlashModel::Mx29l1100, SaveSource::HeaderHint),
        0x48c0,
        0x1111_8001_00c2_001e,
        [0xcdef_000d, 0x000d_000d, 0x008c_008c],
    );
}

fn check_flashram_cold_restart(
    header: &[u8; 5],
    (model, source): (FlashModel, SaveSource),
    array_pi_offset: u32,
    silicon_id: u64,
    [first_busy, busy, ready]: [u64; 3],
) {
    // N64brew Flash rev. 5773. Page $123 is stored at byte offset $9180.
    // Its array address is $9180 on Matsushita and $48c0 on MX29L1100.
    // The guest reads through PI and programs a page only on the blank path.
    let read_page = [
        0x0000_000d, // trap if execution starts at the segment base
        0x3c08_a460, // t0 = PI
        0x3c09_a801, // t1 = FlashRAM command port
        0x3c0a_a800, // t2 = FlashRAM status port
        0x340b_0005, // PI Domain 2 timing from N64brew Flash rev. 5773
        0xad0b_0024,
        0x340b_000c,
        0xad0b_0028,
        0x340b_000f,
        0xad0b_002c,
        0x340b_0002,
        0xad0b_0030,
        0x340c_3000, // t4 = physical RDRAM buffer
        0x3c0d_a000, // t5 = uncached RDRAM base
        0x0000_9025, // s2 = final FlashRAM status if programmed
        0x0000_9825, // s3 = 1 if the guest enters the program path
        0x0000_a025, // s4 = first sampled FlashRAM status if programmed
        0x3c0b_e100, // Silicon ID command
        0xad2b_0000,
        0x340b_3080, // RDRAM buffer above the record page
        0xad0b_0000, // PI_DRAM_ADDR
        0x3c0b_0800,
        0xad0b_0004, // PI_CART_ADDR
        0x340b_0007,
        0xad0b_000c, // PI_WR_LEN copies all eight ID bytes in one burst
        0x8d0b_0010, // poll PI_STATUS.DMA_BUSY
        0x316b_0001,
        0x1560_fffd,
        0,
        0x340b_0002,
        0xad0b_0010, // acknowledge PI completion
        0xddb5_3080, // ld s5, ID
        0x3c0b_f000, // read array command
        0xad2b_0000,
        0xad0c_0000, // PI_DRAM_ADDR
        0x3c0b_0800,
        0x356b_0000 | array_pi_offset,
        0xad0b_0004, // PI_CART_ADDR
        0x340b_0007,
        0xad0b_000c, // PI_WR_LEN copies the eight-byte record from FlashRAM
        0x8d0b_0010, // poll PI_STATUS.DMA_BUSY
        0x316b_0001,
        0x1560_fffd,
        0,
        0x340b_0002,
        0xad0b_0010, // acknowledge PI completion
        0x8db0_3000, // lw s0, first word of record
        0x9db1_3004, // lwu s1, second word
        0x0000_7027, // t6 = all ones
    ];
    let program_page = [
        0x3413_0001, // mark that the guest took the blank path
        0x25a2_3000, // v0 = uncached buffer address
        0x244b_0080, // t3 = end of the 128-byte page
        0xac4e_0000, // fill the page with erased bytes
        0x2442_0004,
        0x144b_fffd,
        0,
        0x3c0b_6345,
        0x356b_0123,
        0xadab_3000, // first record word
        0x3c0b_89ab,
        0x356b_cdef,
        0xadab_3004, // second record word
        0x3c0b_b400, // load page-buffer command
        0xad2b_0000,
        0xad0c_0000, // PI_DRAM_ADDR
        0x3c0b_0800,
        0xad0b_0004, // PI_CART_ADDR at the start of the page buffer
        0x340b_007f,
        0xad0b_0008, // PI_RD_LEN transfers a full page into the flash buffer
        0x8d0b_0010, // poll PI_STATUS.DMA_BUSY
        0x316b_0001,
        0x1560_fffd,
        0,
        0x340b_0002,
        0xad0b_0010, // acknowledge PI completion
        0x8d4b_0004, // leave $cdef as the last halfword read from the page buffer
        0x3c0b_a500,
        0x356b_0123,
        0xad2b_0000, // program page $123
    ];
    let wait_for_program = [
        0x9d54_0000, // lwu s4, first busy status (MX29L1100 has a stale upper halfword)
        0x8d56_0000, // s6 = busy status after the stale halfword has been read
        0x8d52_0000, // s2 = status while waiting for the program to complete
        0x324b_0001,
        0x1560_fffd,
        0,
    ];
    let mut payload = read_page.to_vec();
    payload.extend([
        0x160e_0000 | ((program_page.len() + wait_for_program.len()) as u32 + 1),
        0,
    ]); // bne s0, t6, end
    payload.extend(program_page);
    let programming = VirtualAddress(0xffff_ffff_8000_2400 + 4 * payload.len() as u64);
    payload.extend(wait_for_program);
    let end = VirtualAddress(0xffff_ffff_8000_2400 + 4 * payload.len() as u64);
    payload.push(0);
    let mut rom = production_ipl3_rom(&payload);
    rom[0x3b..0x40].copy_from_slice(header);
    let request = RunRequest {
        stop_at: Some(end),
        instruction_budget: 2_000_000,
        event_at: None,
    };

    let cartridge = CartridgeImage::from_bytes(rom.clone()).unwrap();
    let board = cartridge.save_board().unwrap();
    assert_eq!(board.device, SaveDevice::FlashRam(model));
    assert_eq!(board.source, source);
    assert_eq!(board.bytes, 131072);
    let mut first = Machine::start_cartridge_ipl3(cartridge).unwrap();
    assert_eq!(first.observe_cpu().pc, IPL3_ENTRY);
    assert!(!first.cartridge_save_busy());
    let before_commit = first.run(RunRequest {
        stop_at: Some(programming),
        ..request
    });
    assert_eq!(
        before_commit.exit,
        ExecutionExit::ReachedPc,
        "{before_commit:?}"
    );
    assert!(first.cartridge_save_busy());
    assert!(
        first
            .cartridge_flashram()
            .unwrap()
            .iter()
            .all(|&b| b == 0xff)
    );
    let first_run = first.run(request);
    assert_eq!(first_run.exit, ExecutionExit::ReachedPc, "{first_run:?}");
    assert!(!first.cartridge_save_busy());
    let cpu = first.observe_cpu();
    assert_eq!(cpu.register(21), Some(silicon_id), "FlashRAM silicon ID");
    assert_eq!(cpu.register(16), Some(u64::MAX));
    assert_eq!(cpu.register(17), Some(0xffff_ffff));
    assert_eq!(cpu.register(18), Some(ready), "program completion status");
    assert_eq!(cpu.register(19), Some(1));
    assert_eq!(cpu.register(20), Some(first_busy), "first busy status read");
    assert_eq!(cpu.register(22), Some(busy), "second busy status read");
    let record = [0x63, 0x45, 0x01, 0x23, 0x89, 0xab, 0xcd, 0xef];
    let committed = first.cartridge_flashram().unwrap();
    assert_eq!(committed[0x9180..0x9188], record);
    assert!(
        committed[..0x9180]
            .iter()
            .chain(&committed[0x9188..])
            .all(|&b| b == 0xff)
    );

    let cartridge = CartridgeImage::from_bytes(rom).unwrap();
    let mut restarted =
        Machine::start_cartridge_ipl3_with_save(cartridge, committed.as_slice().into()).unwrap();
    assert_eq!(restarted.observe_cpu().pc, IPL3_ENTRY);
    assert_eq!(restarted.observe_cpu().time.ticks(), 0);
    let restart = restarted.run(request);
    assert_eq!(restart.exit, ExecutionExit::ReachedPc, "{restart:?}");
    let cpu = restarted.observe_cpu();
    assert_eq!(cpu.register(21), Some(silicon_id), "FlashRAM silicon ID");
    assert_eq!(cpu.register(16), Some(0x6345_0123));
    assert_eq!(cpu.register(17), Some(0x89ab_cdef));
    assert_eq!(cpu.register(19), Some(0));
    assert_eq!(
        restarted.observe_bytes(PhysicalAddress(0x3000), 8),
        Some(record.as_slice())
    );
    assert_eq!(restarted.cartridge_flashram(), Some(committed));
    assert!(!restarted.cartridge_save_busy());
    assert!(restart.retired < before_commit.retired + first_run.retired);
}

#[test]
fn production_ipl3_guest_reads_programmed_eeprom_after_cold_restart() {
    check_eeprom_cold_restart(0x10, 512, 0x80);
}

#[test]
fn production_ipl3_guest_reads_programmed_16_kibit_eeprom_after_cold_restart() {
    check_eeprom_cold_restart(0x20, 2048, 0xc0);
}

fn check_eeprom_cold_restart(save_code: u8, capacity: usize, device_id: u64) {
    use pinch64_core::ControllerState;

    const SEGMENT: usize = 0x2400;
    const EXCHANGE: usize = 0x2500;
    const JAL_EXCHANGE: u32 = 0x0c00_0000 | (EXCHANGE as u32 >> 2);
    const READ_FRAME: u32 = 0x2600;
    const WRITE_FRAME: u32 = 0x2640;
    const STATUS_FRAME: u32 = 0x2680;
    const POLL_FRAME: u32 = 0x26c0;
    const REPLY: u32 = 0x3000;
    const RECORD: [u8; 8] = [0x81, 0x29, 0xa3, 0x46, 0xac, 0xe0, 0x7b, 0x12];

    let mut payload = vec![
        0x0000_000d, // trap if execution starts before the ELF entry
        0x3c0d_a000, // t5 = uncached RDRAM base
        0x0000_9025, // s2 = initial write-busy status on the blank path
        0x0000_9825, // s3 = final EEPROM status
        0x0000_a025, // s4 = write response code
        0x0000_a825, // s5 = 1 if the guest takes the blank path
        0x0000_b025, // s6 = EEPROM ID on the blank path
        JAL_EXCHANGE,
        0x3404_0000 | READ_FRAME, // a0 = frame to read the final EEPROM block
        0x8db0_3008,              // lw s0, first record word
        0x9db1_300c,              // lwu s1, second record word
        0x0000_7027,              // t6 = all ones, erased EEPROM
    ];
    let program = [
        0x3415_0001, // mark the blank path
        JAL_EXCHANGE,
        0x3404_0000 | POLL_FRAME,
        0x89ae_3003, // lwl t6, first byte of the four-byte Joybus reply
        0x99ae_3006, // lwr t6, last byte of the reply
        0xadae_2648, // sw t6, first word of the EEPROM block payload
        JAL_EXCHANGE,
        0x3404_0000 | WRITE_FRAME,
        0x91b4_3010, // write acknowledgement at byte 16
        JAL_EXCHANGE,
        0x3404_0000 | STATUS_FRAME,
        0x91b6_3008, // EEPROM device ID byte
        0x91b2_3009, // EEPROM status byte during programming
    ];
    let wait_program = [
        JAL_EXCHANGE, // poll status in a fresh exchange
        0x3404_0000 | STATUS_FRAME,
        0x91b3_3009, // EEPROM status byte
        0x326c_0080, // mask the EEPROM busy bit
        0x1580_fffb, // repeat the status exchange if busy
        0,
    ];
    payload.extend([
        0x160e_0000 | (program.len() as u32 + wait_program.len() as u32 + 1),
        0,
    ]); // skip programming if not erased
    payload.extend(program);
    let busy = VirtualAddress(0xffff_ffff_8000_0000 + (SEGMENT + 4 * payload.len()) as u64);
    payload.extend(wait_program);
    let end = VirtualAddress(0xffff_ffff_8000_0000 + (SEGMENT + 4 * payload.len()) as u64);
    payload.push(0);
    payload.resize((EXCHANGE - SEGMENT) / 4, 0);
    payload.extend([
        0x3c08_a480, // t0 = SI registers
        0xad04_0000, // SI_DRAM_ADDR = a0
        0x3c0a_1fc0,
        0x354a_07c0, // t2 = physical PIF RAM
        0xad0a_0010, // SI_PIF_ADDR_WR64B
        0x8d09_0018, // poll SI busy bits
        0x3129_0003,
        0x1520_fffd,
        0,
        0xad00_0018,         // acknowledge SI completion
        0x3409_0000 | REPLY, // t1 = physical response buffer
        0xad09_0000,         // SI_DRAM_ADDR
        0xad0a_0004,         // SI_PIF_ADDR_RD64B exchanges the PIF packet
        0x8d09_0018,         // poll SI busy bits
        0x3129_0003,
        0x1520_fffd,
        0,
        0xad00_0018, // acknowledge SI completion
        0x03e0_0008, // jr ra
        0,
    ]);

    // Joybus rev. 5942. Four empty channels precede the EEPROM command.
    // Each frame ends with the PIF configure bit at byte 63.
    let [_, second_word] = RECORD.as_chunks::<4>().0.try_into().unwrap();
    let last_block = u32::try_from(capacity / RECORD.len() - 1).unwrap();
    let read_frame = [0, 0x0208_0400 | last_block, 0, 0, 0xfe00_0000];
    let write_frame = [
        0,
        0x0a01_0500 | last_block,
        0, // the guest copies the controller reply here
        u32::from_be_bytes(second_word),
        0xfffe_0000,
    ];
    let status_frame = [0, 0x0103_00ff, 0xffff_fe00];
    let poll_frame = [0x0104_0100, 0x0000_00fe];
    for (address, packet) in [
        (READ_FRAME, read_frame.as_slice()),
        (WRITE_FRAME, write_frame.as_slice()),
        (STATUS_FRAME, status_frame.as_slice()),
        (POLL_FRAME, poll_frame.as_slice()),
    ] {
        let start = (address as usize - SEGMENT) / 4;
        payload.resize(start, 0);
        payload.extend_from_slice(packet);
        payload.resize(start + 15, 0);
        payload.push(1);
    }
    let mut rom = production_ipl3_rom(&payload);
    rom[0x3c..0x40].copy_from_slice(&[b'E', b'D', b'E', save_code]);
    let request = RunRequest {
        stop_at: Some(end),
        instruction_budget: 2_000_000,
        event_at: None,
    };
    let cartridge = CartridgeImage::from_bytes(rom.clone()).unwrap();
    let mut first = Machine::start_cartridge_ipl3(cartridge).unwrap();
    assert!(!first.cartridge_save_busy());
    assert!(first.set_controller(ControllerState {
        buttons: 0x8129,
        x: -93,
        y: 70,
    }));
    let erased = first.snapshot();
    let before_commit = first.run(RunRequest {
        stop_at: Some(busy),
        ..request
    });
    assert_eq!(
        before_commit.exit,
        ExecutionExit::ReachedPc,
        "{before_commit:?}"
    );
    assert_eq!(first.observe_cpu().register(18), Some(0x80));
    assert!(first.cartridge_save_busy());
    assert!(first.last_controller_sample().is_some());
    assert!(
        first
            .cartridge_eeprom_bytes()
            .unwrap()
            .iter()
            .all(|&byte| byte == 0xff)
    );

    let mut replay = Machine::new(VirtualAddress(0));
    let programming = first.snapshot();
    assert_eq!(erased.cartridge_save_bytes(), first.cartridge_save_bytes());
    assert!(!erased.matches_cartridge_save(&first));
    replay.restore(&erased);
    assert!(!programming.matches_cartridge_save(&replay));
    replay.restore(&programming);
    assert!(programming.matches_cartridge_save(&replay));
    assert!(first.set_controller(ControllerState::default()));
    assert!(replay.set_controller(ControllerState::default()));
    let first_run = first.run(request);
    assert_eq!(first_run.exit, ExecutionExit::ReachedPc, "{first_run:?}");
    assert!(!first.cartridge_save_busy());
    assert_eq!(replay.run(request), first_run);
    assert_eq!(first.state_digest(), replay.state_digest());
    let cpu = first.observe_cpu();
    assert_eq!(cpu.register(16), Some(u64::MAX));
    assert_eq!(cpu.register(17), Some(0xffff_ffff));
    assert_eq!(cpu.register(18), Some(0x80));
    assert_eq!(cpu.register(19), Some(0));
    assert_eq!(cpu.register(20), Some(0));
    assert_eq!(cpu.register(21), Some(1));
    assert_eq!(cpu.register(22), Some(device_id));
    let committed = first.cartridge_eeprom_bytes().unwrap();
    let last_block_start = capacity - RECORD.len();
    assert_eq!(committed.len(), capacity);
    assert_eq!(committed[last_block_start..], RECORD);
    assert!(
        committed[..last_block_start]
            .iter()
            .all(|&byte| byte == 0xff)
    );

    let cartridge = CartridgeImage::from_bytes(rom).unwrap();
    let mut restarted =
        Machine::start_cartridge_ipl3_with_save(cartridge, committed.into()).unwrap();
    assert_eq!(restarted.observe_cpu().pc, IPL3_ENTRY);
    assert_eq!(restarted.observe_cpu().time.ticks(), 0);
    let restart = restarted.run(request);
    assert_eq!(restart.exit, ExecutionExit::ReachedPc, "{restart:?}");
    let cpu = restarted.observe_cpu();
    assert_eq!(cpu.register(16), Some(0xffff_ffff_8129_a346));
    assert_eq!(cpu.register(17), Some(0xace0_7b12));
    assert_eq!(cpu.register(21), Some(0));
    assert_eq!(restarted.last_controller_sample(), None);
    assert_eq!(
        restarted.observe_bytes(PhysicalAddress(REPLY + 8), 8),
        Some(RECORD.as_slice())
    );
    assert_eq!(restarted.cartridge_eeprom_bytes(), Some(committed));
    assert!(!restarted.cartridge_save_busy());
    assert!(restart.retired < before_commit.retired + first_run.retired);
}

#[test]
fn a_modified_ipl3_is_rejected_even_when_the_cartridge_header_is_valid() {
    let mut bytes = LIBDRAGON.to_vec();
    bytes[0x3c..0x40].copy_from_slice(&[b'E', b'D', 0, 0x10]);
    bytes[0x140] ^= 0x80;
    let cartridge = CartridgeImage::from_bytes(bytes.clone()).unwrap();
    assert_eq!(cartridge.header().entry_word, 0x8000_0400);
    let checksum = cartridge.ipl2_checksum(0x3f);
    assert_ne!(checksum, [0xa5, 0x36, 0xc0, 0xf1, 0xd8, 0x59]);
    assert!(matches!(
        Machine::start_ntsc_6102_ipl3(cartridge),
        Err(Ipl3BootError::ChecksumMismatch { actual }) if actual == checksum
    ));
    assert!(matches!(
        Machine::start_pal_7101_ipl3(CartridgeImage::from_bytes(bytes.clone()).unwrap()),
        Err(Ipl3BootError::ChecksumMismatch { actual }) if actual == checksum
    ));
    assert!(matches!(
        Machine::start_cartridge_ipl3(CartridgeImage::from_bytes(bytes.clone()).unwrap()),
        Err(Ipl3BootError::ChecksumMismatch { actual }) if actual == checksum
    ));

    // The entry for games with changed boot code gives it the 6102's seed.
    let any = Machine::start_shared_cartridge_with_any_ipl3(
        std::sync::Arc::new(CartridgeImage::from_bytes(bytes.clone()).unwrap()),
        None,
        None,
        EepromMode::Timed,
    )
    .unwrap();
    assert_eq!(any.observe_cpu().register(22), Some(0x3f));

    let direct = Machine::load_cartridge_test_program(
        CartridgeImage::from_bytes(bytes).unwrap(),
        VirtualAddress(0xffff_ffff_b000_0040),
    )
    .unwrap();
    assert_eq!(direct.observe_cpu().register(22), Some(0));
    assert_eq!(direct.observe_word(PhysicalAddress(0)), Some(0));
    assert_eq!(direct.cartridge_eeprom(), Some(&[0xff; 512]));
}

#[test]
fn pal_cic_7101_authenticates_the_shared_ipl3_and_hands_off_pal_television_type() {
    for unit in [1, 2, 4] {
        let mut bytes = LIBDRAGON.to_vec();
        bytes[0x3e] = b'P'; // Europe cartridge header, outside the IPL2 checksum.
        for chunk in bytes.chunks_exact_mut(unit) {
            chunk.reverse();
        }
        let mut pal =
            Machine::start_pal_7101_ipl3(CartridgeImage::from_bytes(bytes.clone()).unwrap())
                .unwrap();
        let mut ntsc =
            Machine::start_ntsc_6102_ipl3(CartridgeImage::from_bytes(bytes).unwrap()).unwrap();
        let cpu = pal.observe_cpu();
        assert_eq!(cpu.pc, IPL3_ENTRY);
        assert_eq!(cpu.time.ticks(), 0);
        assert_eq!(cpu.register(20), Some(0), "PAL television flag");
        assert_eq!(ntsc.observe_cpu().register(20), Some(1));
        for (register, expected) in [
            (19, 0),
            (21, 0),
            (22, 0x3f),
            (23, 1),
            (29, 0xffff_ffff_a400_1ff0),
        ] {
            assert_eq!(cpu.register(register), Some(expected), "r{register}");
        }
        let initial = pal.snapshot();
        let limit = RunRequest {
            stop_at: Some(SP_CLEAR_REQUESTED),
            instruction_budget: 4000,
            event_at: None,
        };
        let result = pal.run(limit);
        assert_eq!(result, ntsc.run(limit));
        assert_eq!(result.exit, ExecutionExit::ReachedPc);
        assert_eq!(result.retired, 2413);
        assert_eq!(pal.observe_cpu().pc, SP_CLEAR_REQUESTED);
        let terminal = pal.state_digest();
        pal.restore(&initial);
        assert_eq!(pal.run(limit), result);
        assert_eq!(pal.state_digest(), terminal);
    }
}

#[test]
fn mpal_snapshot_checks_the_console_even_with_identical_image_bytes() {
    let mut bytes = LIBDRAGON.to_vec();
    bytes[0x3e] = b'B';
    let image = || CartridgeImage::from_bytes(bytes.clone()).unwrap();
    let auto = Machine::start_cartridge_ipl3(image()).unwrap();
    let state = auto.snapshot_bytes();
    Snapshot::from_bytes(&state, &auto).unwrap();
    for forced in [
        Machine::start_ntsc_6102_ipl3(image()).unwrap(),
        Machine::start_pal_7101_ipl3(image()).unwrap(),
    ] {
        assert_eq!(
            Snapshot::from_bytes(&state, &forced).err(),
            Some(SnapshotError::Incompatible)
        );
        assert_eq!(
            Snapshot::from_any_build(&forced.snapshot_bytes(), &auto).err(),
            Some(SnapshotError::Incompatible)
        );
    }
}

#[test]
fn declared_destination_selects_the_qualified_ipl3_console_profile() {
    // ROM Header rev. 5943 identifies Brazil. Pinch64 chooses PAL-M for B
    // and follows the pinned ares list for PAL destinations. Ordinary
    // image revision bits do not act as homebrew region-free flags.
    use BootTelevision::{MpalDestination, NtscDefault, NtscRegionFree, PalDestination};
    let pal = b"DFHILPSUWXYZ"
        .iter()
        .map(|&destination| (*b"SM", destination, 2, PalDestination, 0));
    for (id, destination, flags, profile, television) in pal.chain([
        (*b"SM", b'B', 2, MpalDestination, 2),
        (*b"ED", b'B', 2, NtscRegionFree, 1),
        (*b"SM", b'E', 0, NtscDefault, 1),
        (*b"SM", b'J', 0, NtscDefault, 1),
        (*b"ED", b'P', 2, NtscRegionFree, 1),
        (*b"ED", b'P', 0, PalDestination, 0),
        (*b"ED", 0, 0, NtscDefault, 1),
        (*b"SM", 0xab, 0, NtscDefault, 1),
    ]) {
        for unit in [1, 2, 4] {
            let mut bytes = LIBDRAGON.to_vec();
            bytes[0x3c..0x3e].copy_from_slice(&id);
            bytes[0x3e] = destination;
            bytes[0x3f] = flags;
            for chunk in bytes.chunks_exact_mut(unit) {
                chunk.reverse();
            }
            let image = CartridgeImage::from_bytes(bytes).unwrap();
            assert_eq!(image.boot_television(), profile);
            let machine = Machine::start_cartridge_ipl3(image).unwrap();
            let cpu = machine.observe_cpu();
            assert_eq!(cpu.pc, IPL3_ENTRY);
            assert_eq!(cpu.time.ticks(), 0);
            assert_eq!(cpu.register(20), Some(television));
            assert_eq!(machine.uses_pal_video_clock(), television == 0);
            assert_eq!(cpu.register(23), Some(if television == 2 { 5 } else { 1 }));
            assert_eq!(cpu.register(22), Some(0x3f));
        }
    }
}

#[test]
fn production_ipl3_dispatches_the_cpu_clocked_rsp_interrupt_and_replays_eret() {
    const SEGMENT: u64 = 0xffff_ffff_8000_2400;
    const HANDLER_SOURCE: usize = 0x2700;
    const VECTOR: VirtualAddress = VirtualAddress(0xffff_ffff_8000_0180);
    const WAIT_WORDS: usize = 8;
    const CAUSE_INTERRUPT_FIELDS: u64 = 0x8000_ff7c; // BD, IP and ExcCode
    let handler = [
        0x4010_6800, // mfc0 s0, Cause
        0x4011_7000, // mfc0 s1, EPC
        0x4012_6000, // mfc0 s2, Status
        0x8d93_0008, // lw s3, MI_INTR(t4)
        0x8db4_0020, // lw s4, DMEM+$20(t5)
        0x340b_0008, // ori t3, zero, CLR_INTR
        0xad0b_0010, // sw t3, SP_STATUS(t0)
        0x4016_6800, // mfc0 s6, Cause after acknowledgment
        0x4200_0018, // eret
        0x0000_000d, // must never fall through
    ];
    let mut words = vec![0x0000_000d]; // trap before the ELF entry
    words.extend([0; 16]); // put the release on the RSP phase checked below
    words.extend([
        0x3c0e_a000, // t6 = uncached handler source
        0x35ce_0000 | HANDLER_SOURCE as u32,
        0x3c0a_a000, // t2 = uncached general vector
        0x354a_0180,
        0x2409_0000 | handler.len() as u32,
        0x8dcb_0000, // copy one handler word
        0xad4b_0000,
        0x25ce_0004,
        0x2529_ffff,
        0x1520_fffb,
        0x254a_0004, // advance destination in branch slot
        0x3c0f_8000, // invalidate the two vector I-cache lines
        0xbdf0_0180,
        0xbdf0_01a0,
        0x3c08_a404, // t0 = SP registers
        0x3c09_a408, // t1 = SP_PC
        0x3c0c_a430, // t4 = MI registers
        0x3c0d_a400, // t5 = DMEM and IMEM
        0xad20_0000, // SP_PC = 0
        0x3c0b_2401,
        0x356b_5a5a,
        0xadab_1000, // RSP addiu r1, zero, $5a5a
        0x3c0b_ac01,
        0x356b_0020,
        0xadab_1004, // RSP sw r1, $20(zero)
        0x340b_000d,
        0xadab_1008, // RSP break
        0x340b_0556, // set SP mask and clear the other MI masks
        0xad8b_000c,
        0x4080_5800, // clear pending timer via Compare
        0x4080_6800, // clear software interrupt requests
        0x3415_0000, // s5 = CPU wait count
        0x340b_0401, // enable only IP2 in Status, clear BEV
        0x408b_6000,
        0x340b_010d, // CLR_HALT | CLR_BROKE | CLR_INTR | SET_INTR_BREAK
        0xad0b_0010, // release SP
    ]);
    let wait = VirtualAddress(SEGMENT + 4 * words.len() as u64);
    words.extend([0x26b5_0001; WAIT_WORDS]); // addiu s5, s5, 1
    words.push(0x4017_6000); // mfc0 s7, Status after ERET
    let finished = VirtualAddress(SEGMENT + 4 * words.len() as u64);
    words.push(0x0000_000d);
    words.resize((HANDLER_SOURCE - 0x2400) / 4, 0);
    words.extend(handler);
    let mut rom = production_ipl3_rom(&words);
    rom[0x3e] = b'E';
    let mut live = Machine::start_cartridge_ipl3(CartridgeImage::from_bytes(rom).unwrap()).unwrap();
    assert_eq!(
        live.run(RunRequest {
            stop_at: Some(wait),
            instruction_budget: 2_000_000,
            event_at: None,
        })
        .exit,
        ExecutionExit::ReachedPc
    );
    let released = live.observe_cpu().time.ticks();
    // The posted release retires on an RSP tick. The ADDIU issues on
    // that tick, SW on the next and BREAK three CPU clocks after release
    // (RSP phases 2, 0, 2). Three ADDIUs fit in the CPU's warm line.
    assert_eq!(released % 3, 2);
    assert_eq!(wait.0 & 31, 20);
    let intervening = 3;
    let completed = GuestTime::from_ticks(released + 3);
    let restart = VirtualAddress(wait.0 + 4 * intervening);
    let to_completion = RunRequest {
        stop_at: None,
        instruction_budget: intervening + 1,
        event_at: Some(completed),
    };
    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&live.snapshot());
    for machine in [&mut live, &mut replay] {
        let report = machine.run(to_completion);
        assert_eq!(report.exit, ExecutionExit::EventDue { at: completed });
        assert_eq!(report.retired, intervening);
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.pc, restart);
        assert_eq!(cpu.register(21), Some(intervening));
    }
    assert_eq!(live.state_digest(), replay.state_digest());
    replay = Machine::new(VirtualAddress(0));
    replay.restore(&live.snapshot());
    for (machine, mixed) in [(&mut live, false), (&mut replay, true)] {
        let report = machine.run(RunRequest {
            stop_at: None,
            instruction_budget: 1,
            event_at: None,
        });
        assert_eq!(report.exit, ExecutionExit::InterruptDelivered);
        assert_eq!(report.retired, 0);
        assert_eq!(machine.observe_cpu().pc, VECTOR);
        assert_eq!(machine.observe_cpu().time, completed);
        let observe_cop0 = RunRequest {
            stop_at: None,
            instruction_budget: 3,
            event_at: None,
        };
        let before_ack = if mixed {
            let result = machine.run_integer_ir(observe_cop0);
            assert_eq!(result.ir_retired, 3); // Cause, EPC, and Status.
            result.run
        } else {
            machine.run(observe_cop0)
        };
        assert_eq!(before_ack.exit, ExecutionExit::BudgetExhausted);
        assert_eq!(before_ack.retired, 3);
        let continue_after_reads = RunRequest {
            stop_at: Some(finished),
            instruction_budget: (handler.len() + WAIT_WORDS) as u64,
            event_at: None,
        };
        let report = if mixed {
            machine.run_integer_ir(continue_after_reads).run
        } else {
            machine.run(continue_after_reads)
        };
        assert_eq!(report.exit, ExecutionExit::ReachedPc);
        assert_eq!(
            before_ack.retired + report.retired,
            (handler.len() + WAIT_WORDS) as u64 - intervening
        );
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(16).unwrap() & CAUSE_INTERRUPT_FIELDS, 0x400);
        assert_eq!(cpu.register(17), Some(restart.0));
        assert_eq!(cpu.register(18), Some(0x403)); // IM2 | EXL | IE
        assert_eq!(cpu.register(19).unwrap() & 1, 1); // SP was pending
        assert_eq!(cpu.register(20), Some(0x5a5a)); // task output published before IRQ
        assert_eq!(cpu.register(21), Some(WAIT_WORDS as u64)); // ERET resumes once
        assert_eq!(cpu.register(22).unwrap() & CAUSE_INTERRUPT_FIELDS, 0);
        assert_eq!(cpu.register(23), Some(0x401)); // ERET cleared EXL
    }
    assert_eq!(live.state_digest(), replay.state_digest());
}

#[test]
fn production_ipl3_finishes_a_held_store_tick_exactly_as_an_unheld_one() {
    // A CPU-clocked RSP logs SP_DRAM_ADDR (COP0 $1) into a DMEM ring while an SP
    // DMA advances it every second tick and the guest submits two RDP commands
    // that the host seeded at the payload's entry. The rendered list ends with
    // FILL_RECTANGLE, which waits for the host; the reference list ends with
    // No_Op, which does not. The program then clears the list, so after
    // completion the machines differ only if the rest of the store's tick
    // (timers, devices, DMA and then the RSP clock) ran differently. The RSP
    // loop spans nine CPU ticks and DMA beats two, so a host-seeded skip into a
    // NOP sled puts the END store at each of the eighteen relative phases. That
    // the tail waits for the renderer is pinned by `dp_registers`.
    const SEGMENT: u64 = 0xffff_ffff_8000_2400;
    const LIST: u32 = 0x0010_0000;
    const PHASES: u32 = 18;
    let mut words = vec![
        0x0000_000d, // trap before the ELF entry
        0x3c08_a404, // t0 = SP registers
        0x3c09_a408, // t1 = SP_PC
        0x3c0d_a400, // t5 = DMEM and IMEM
        0x240b_0040, // t3 = 64 IMEM words
        0xada0_1000, // sw zero, IMEM(t5)
        0x25ad_0004,
        0x256b_ffff,
        0x1560_fffc, // loop while t3 != 0
        0x0000_0000,
        0x3c0d_a400, // t5 = DMEM and IMEM again
    ];
    // RSP: r2 = 0; loop: mfc0 r1, SP_DRAM_ADDR; sw r1, 0(r2); r2 = r2 + 4 & 0x3fc.
    let rsp = [
        0x2402_0000,
        0x4001_0800,
        0xac41_0000,
        0x2442_0004,
        0x3042_03fc,
        0x0800_0001, // j 4
        0x0000_0000,
    ];
    for (index, word) in rsp.into_iter().enumerate() {
        words.extend([
            0x3c0b_0000 | word >> 16,         // lui t3
            0x356b_0000 | (word & 0xffff),    // ori t3
            0xadab_1000 | (4 * index as u32), // sw t3, IMEM(t5)
        ]);
    }
    words.extend([
        0xad20_0000, // SP_PC = 0
        0x340b_0800,
        0xad0b_0000, // SP_MEM_ADDR = DMEM $800, clear of the log
        0x3c0b_0020,
        0xad0b_0004, // SP_DRAM_ADDR = 0x200000
        0x340b_03ff,
        0xad0b_0008, // SP_RD_LEN: 1 KiB into DMEM
        0x3c0e_a010, // t6 = the list, uncached
        0x8dd8_0020, // t8 = the seeded skip, in bytes
        0x3c0f_a410, // t7 = DPC registers
        0x3c0b_0010,
        0xadeb_0000, // DPC_START = LIST
        0x356b_0010, // t3 = LIST + 16
        0x340a_0005, // CLR_HALT | CLR_BROKE
        0xad0a_0010, // release the RSP
    ]);
    let sled = SEGMENT as u32 + 4 * (words.len() as u32 + 5);
    words.extend([
        0x3c19_0000 | sled >> 16,      // lui t9
        0x3739_0000 | (sled & 0xffff), // ori t9
        0x0338_c821,                   // addu t9, t9, t8
        0x0320_0008,                   // jr t9
        0x0000_0000,
    ]);
    words.extend([0; PHASES as usize]);
    words.extend([
        0xadeb_0004, // DPC_END
        0xadc0_0000, // clear the list
        0xadc0_0004,
        0xadc0_0008,
        0xadc0_000c,
    ]);
    // A cache fill can still delay one list's work past the last store.
    words.extend([0; 8]);
    let finished = VirtualAddress(SEGMENT + 4 * words.len() as u64);
    words.push(0x0000_000d);
    let mut rom = production_ipl3_rom(&words);
    rom[0x3e] = b'E';
    let mut booted =
        Machine::start_cartridge_ipl3(CartridgeImage::from_bytes(rom).unwrap()).unwrap();
    assert!(booted.set_rdp_output(RdpOutput::Host));
    let entry = booted.run(RunRequest {
        stop_at: Some(VirtualAddress(SEGMENT + 4)),
        instruction_budget: 2_000_000,
        event_at: None,
    });
    assert_eq!(entry.exit, ExecutionExit::ReachedPc);
    let at_entry = booted.snapshot();
    let start = |last: u32, skip: u32| {
        let mut machine = Machine::new(VirtualAddress(0));
        machine.restore(&at_entry);
        let mut seed = [0u32; 9];
        seed[..4].copy_from_slice(&[0x3700_0000, 0x1234_5678, last, 0]);
        seed[8] = 4 * skip;
        for (index, byte) in seed.iter().flat_map(|word| word.to_be_bytes()).enumerate() {
            machine
                .record_test_write(PhysicalAddress(LIST + index as u32), byte)
                .unwrap();
        }
        machine
    };
    let run = |machine: &mut Machine| {
        machine.run(RunRequest {
            stop_at: Some(finished),
            instruction_budget: 2_000_000,
            event_at: None,
        })
    };
    for skip in 0..PHASES {
        let mut rendered = start(0x3605_0028, skip);
        let held = run(&mut rendered);
        assert_eq!(held.exit, ExecutionExit::RdpOutputPending, "skip {skip}");
        rendered.complete_rdp(&[]).unwrap();
        let rest = run(&mut rendered);
        assert_eq!(rest.exit, ExecutionExit::ReachedPc, "skip {skip}");

        let mut reference = start(NO_OP, skip);
        let straight = run(&mut reference);
        assert_eq!(straight.exit, ExecutionExit::ReachedPc, "skip {skip}");
        assert_eq!(held.retired + rest.retired, straight.retired, "skip {skip}");
        assert_eq!(
            rendered.state_digest(),
            reference.state_digest(),
            "skip {skip}"
        );
    }
}

#[test]
fn production_ipl3_holds_after_a_cpu_clocked_rsp_submission_without_a_tail() {
    // The CPU copies a host-seeded two-command list into DMEM and releases an
    // RSP that submits it over XBUS through COP0 $c8–$c11 and then counts in
    // a loop until the run stops. The rendered list ends with FILL_RECTANGLE
    // and waits for the host; the reference ends with No_Op. The RSP's
    // move is the last work of its tick, so after completion nothing is owed:
    // once the CPU clears the list, both machines must match exactly. The
    // counter and the loop's PC parity expose any RSP step lost or repeated
    // around the hold.
    const SEGMENT: u64 = 0xffff_ffff_8000_2400;
    const LIST: u32 = 0x0010_0000;
    let rsp = [
        0x3401_0002, // ori r1, zero, SET_XBUS
        0x4081_5800, // mtc0 r1, DPC_STATUS
        0x3401_0100, // ori r1, zero, $100
        0x4081_4000, // mtc0 r1, DPC_START
        0x3401_0110, // ori r1, zero, $110
        0x4081_4800, // mtc0 r1, DPC_END
        0x1000_ffff, // b . (to itself)
        0x2442_0001, // addiu r2, r2, 1 (delay slot)
    ];
    let mut words = vec![
        0x0000_000d, // trap before the ELF entry
        0x3c08_a404, // t0 = SP registers
        0x3c09_a408, // t1 = SP_PC
        0x3c0d_a400, // t5 = DMEM and IMEM
        0x3c0e_a010, // t6 = the seeded list, uncached
    ];
    for (index, word) in rsp.into_iter().enumerate() {
        words.extend([
            0x3c0b_0000 | word >> 16,         // lui t3
            0x356b_0000 | (word & 0xffff),    // ori t3
            0xadab_1000 | (4 * index as u32), // sw t3, IMEM(t5)
        ]);
    }
    for offset in (0..16).step_by(4) {
        words.extend([
            0x8dcb_0000 | offset, // lw t3, LIST(t6)
            0xadab_0100 | offset, // sw t3, DMEM $100(t5)
            0xadc0_0000 | offset, // clear the seed
        ]);
    }
    words.extend([
        0xad20_0000, // SP_PC = 0
        0x340a_0005, // CLR_HALT | CLR_BROKE
        0xad0a_0010, // release the RSP
    ]);
    words.extend([0; 24]); // the RSP submits while the CPU runs these
    words.extend([
        0x340a_0002, // SET_HALT
        0xad0a_0010, // stop the counting RSP before touching DMEM
    ]);
    for offset in (0..16).step_by(4) {
        words.push(0xada0_0100 | offset); // clear the DMEM list
    }
    let finished = VirtualAddress(SEGMENT + 4 * words.len() as u64);
    words.push(0x0000_000d);
    let mut rom = production_ipl3_rom(&words);
    rom[0x3e] = b'E';
    let mut booted =
        Machine::start_cartridge_ipl3(CartridgeImage::from_bytes(rom).unwrap()).unwrap();
    assert!(booted.set_rdp_output(RdpOutput::Host));
    let entry = booted.run(RunRequest {
        stop_at: Some(VirtualAddress(SEGMENT + 4)),
        instruction_budget: 2_000_000,
        event_at: None,
    });
    assert_eq!(entry.exit, ExecutionExit::ReachedPc);
    let at_entry = booted.snapshot();
    let start = |last: u32| {
        let mut machine = Machine::new(VirtualAddress(0));
        machine.restore(&at_entry);
        let list = [0x3700_0000, 0x1234_5678, last, 0];
        for (index, byte) in list.iter().flat_map(|word| word.to_be_bytes()).enumerate() {
            machine
                .record_test_write(PhysicalAddress(LIST + index as u32), byte)
                .unwrap();
        }
        machine
    };
    let run = |machine: &mut Machine| {
        machine.run(RunRequest {
            stop_at: Some(finished),
            instruction_budget: 2_000_000,
            event_at: None,
        })
    };

    let mut rendered = start(0x3605_0028);
    let held = run(&mut rendered);
    assert_eq!(held.exit, ExecutionExit::RdpOutputPending);
    assert_eq!(rendered.take_rdp_commands().unwrap().commands.len(), 2);
    let waiting = rendered.state_digest();
    assert_eq!(
        run(&mut rendered),
        RunReport {
            exit: ExecutionExit::RdpOutputPending,
            retired: 0,
        }
    );
    assert_eq!(rendered.state_digest(), waiting, "neither processor moved");
    rendered.complete_rdp(&[]).unwrap();
    let rest = run(&mut rendered);
    assert_eq!(rest.exit, ExecutionExit::ReachedPc);

    let mut reference = start(NO_OP);
    let straight = run(&mut reference);
    assert_eq!(straight.exit, ExecutionExit::ReachedPc);
    assert_eq!(reference.take_rdp_commands().unwrap().commands.len(), 2);
    assert_eq!(held.retired + rest.retired, straight.retired);
    assert_eq!(rendered.state_digest(), reference.state_digest());
}

/// An RSP move refused because it would read deferred RDP output runs again
/// before its tick reports a request boundary it has already reached, as the
/// move itself does when output is published at once.
#[test]
fn a_refused_rsp_move_precedes_a_reached_boundary() {
    let (deferred, refused) = refused_move_boundary(true, None);
    let (immediate, at) = refused_move_boundary(false, Some(refused));
    assert_eq!(at, refused);
    assert_eq!(deferred.observe_cpu().time, refused);
    assert_eq!(deferred.state_digest(), immediate.state_digest());
}

/// The first RSP list is on the same page just past the four 32-byte
/// rows. Its NoOp can join the draw. The second list reads the last
/// doubleword of the fourth row and must fetch it only after publication.
#[test]
fn rsp_command_fetch_waits_at_the_last_drawn_doubleword() {
    let rsp = [
        0x3c01_0010, // lui r1, 0x10
        0x2422_0080, // r2 = image + 128
        0x2423_0088, // r3 = image + 136
        0x2424_0078, // r4 = image + 120
        0x4082_4000, // mtc0 r2, DPC_START
        0x4083_4800, // mtc0 r3, DPC_END
        0x4084_4000, // mtc0 r4, DPC_START
        0x4082_4800, // mtc0 r2, DPC_END
        0x0000_000d, // break
    ];
    let request = |event_at| RunRequest {
        stop_at: None,
        instruction_budget: 20_000_000,
        event_at,
    };
    let mut deferred = draw_then_rsp(true, &rsp);
    let mut immediate = draw_then_rsp(false, &rsp);
    for machine in [&mut deferred, &mut immediate] {
        assert_eq!(
            machine.run(request(None)).exit,
            ExecutionExit::RdpOutputPending
        );
    }
    let cut = deferred.observe_cpu().time;
    let draw = deferred.take_rdp_commands().unwrap().commands;
    let (last, drawn) = (draw.len() - 1, draw.iter().take(draw.len() - 1));
    assert_eq!(draw[last], [0, 0]);
    assert_eq!(
        drawn.collect::<RdpCommands>(),
        immediate.take_rdp_commands().unwrap().commands
    );
    for machine in [&mut deferred, &mut immediate] {
        // The fill color repeated twice also encodes a Set Fog Color.
        machine
            .complete_rdp(&[pinch64_core::RdpWrite {
                address: 0x10_0078,
                bytes: &[0xf8, 1, 0xf8, 1, 0xf8, 1, 0xf8, 1],
            }])
            .unwrap();
        assert_eq!(
            machine.run(request(Some(cut))).exit,
            ExecutionExit::EventDue { at: cut }
        );
        let capture = machine.take_rdp_commands().unwrap();
        assert_eq!(capture.commands.iter().last().unwrap(), [0xf801_f801; 2]);
    }
    assert_eq!(deferred.state_digest(), immediate.state_digest());
}

/// Draw into 0x10_0000 and release the CPU-clocked RSP.
fn draw_then_rsp(deferral: bool, rsp: &[u32]) -> Machine {
    const T1: u32 = 9; // SP IMEM
    const T2: u32 = 10; // SP registers
    const T3: u32 = 11; // SP_PC
    const T4: u32 = 12; // scratch
    const T6: u32 = 14; // DPC registers
    const T8: u32 = 24; // RDRAM, uncached
    let mut payload = vec![
        0x0000_000d, // trap before the ELF entry
        0x3c00_0000 | T1 << 16 | 0xa400,
        0x3c00_0000 | T2 << 16 | 0xa404,
        0x3c00_0000 | T3 << 16 | 0xa408,
        0x3c00_0000 | T6 << 16 | 0xa410,
        0x3c00_0000 | T8 << 16 | 0xa000,
    ];
    let mut store = |base: u32, offset: u32, value: u32| {
        payload.extend([
            0x3c00_0000 | T4 << 16 | value >> 16,
            0x3400_0000 | T4 << 21 | T4 << 16 | (value & 0xffff),
            0xac00_0000 | base << 21 | T4 << 16 | offset,
        ]);
    };
    for (i, &word) in rsp.iter().enumerate() {
        store(T1, 0x1000 + 4 * i as u32, word);
    }
    store(T3, 0, 0); // SP_PC
    store(T2, 0, 0); // SP_MEM_ADDR
    store(T2, 4, 0x10_0000); // SP_DRAM_ADDR: the drawn pixels
    let commands = [
        0x3f10_000f,
        0x0010_0000, // 16-bit color image, 16 wide, at 1 MiB
        0x3e00_0000,
        0x0020_0000, // Z at 2 MiB
        0x2d00_0000,
        0x0004_0010, // scissor to (16, 4)
        0x2f30_0000,
        0x0000_0000, // fill mode
        0x3700_0000,
        0xf801_f801, // fill color
        0x3605_0028,
        0x0000_0000, // fill rectangle
    ];
    for (index, word) in commands.into_iter().enumerate() {
        store(T8, 0x1000 + 4 * index as u32, word);
    }
    store(T6, 0, 0x1000); // DPC_START
    store(T6, 4, 0x1000 + 4 * commands.len() as u32); // DPC_END
    store(T2, 0x10, 5); // CLR_HALT | CLR_BROKE
    payload.extend([
        0x1000_ffff, // idle: beq zero, zero, idle
        0,
    ]);
    let mut machine = Machine::start_cartridge_ipl3(
        CartridgeImage::from_bytes(production_ipl3_rom(&payload)).unwrap(),
    )
    .unwrap();
    assert!(machine.set_rdp_output(RdpOutput::Host));
    machine.set_rdp_deferral(deferral);
    machine
}

/// Start an SP DMA reading the drawn image. Without `boundary`, run until
/// the first publication stop and return its time. Then run to `boundary`
/// (or to that time), publishing at each stop, and expect the request to
/// end there.
fn refused_move_boundary(deferral: bool, boundary: Option<GuestTime>) -> (Machine, GuestTime) {
    let mut machine = draw_then_rsp(
        deferral,
        &[
            0x4080_1000, // mtc0 zero, SP_RD_LEN
            0x0000_000d, // break
        ],
    );
    let publish = |machine: &mut Machine| {
        assert!(!machine.take_rdp_commands().unwrap().incomplete);
        machine.complete_rdp(&[]).unwrap();
    };
    let request = |event_at| RunRequest {
        stop_at: None,
        instruction_budget: 20_000_000,
        event_at,
    };
    let boundary = boundary.unwrap_or_else(|| {
        let report = machine.run(request(None));
        assert_eq!(report.exit, ExecutionExit::RdpOutputPending);
        assert!(
            !machine.rdp_output_deferred(),
            "the move made deferred output pending"
        );
        publish(&mut machine);
        machine.observe_cpu().time
    });
    loop {
        match machine.run(request(Some(boundary))).exit {
            ExecutionExit::RdpOutputPending => publish(&mut machine),
            ExecutionExit::EventDue { at } => break (machine, at),
            exit => panic!("unexpected exit {exit:?}"),
        }
    }
}

#[test]
fn field_start_survives_a_same_tick_rsp_submission() {
    check_field_submission(Machine::run_to_field);
}

// Record the two stores at retirement, before paying their uncached stalls.
fn vi_store_ticks(machine: &mut Machine, after: [VirtualAddress; 2]) -> [u64; 2] {
    let mut remaining = 2_000_000;
    after.map(|pc| {
        let report = machine.run(RunRequest {
            stop_at: Some(pc),
            instruction_budget: remaining,
            event_at: None,
        });
        assert_eq!(report.exit, ExecutionExit::ReachedPc);
        remaining -= report.retired;
        machine.observe_cpu().time.ticks()
    })
}

fn first_active_line([_, activated]: [u64; 2], period: u64, ticks: impl Fn(u64) -> u64) -> u64 {
    // The CTRL store issues one tick before it retires and starts line zero
    // at the last video clock reached by then (Accu64 #1233).
    let store = (0..)
        .take_while(|&clocks| ticks(clocks) < activated)
        .last()
        .unwrap();
    store + period
}

fn boot_field_submission(horizontal: u32, countdown: u16) -> (Machine, [u64; 2]) {
    const SEGMENT: u64 = 0xffff_ffff_8000_2400;
    // The CPU-clocked RSP submits after the VI has advanced for that tick.
    let rsp = [
        0x3401_0002, // ori r1, zero, SET_XBUS
        0x4081_5800, // mtc0 r1, DPC_STATUS
        0x3401_0100, // ori r1, zero, $100
        0x4081_4000, // mtc0 r1, DPC_START
        0x3401_0110, // ori r1, zero, $110
        0x4081_4800, // mtc0 r1, DPC_END
        0x0000_000d, // break
    ];
    let mut payload = vec![
        0x0000_000d, // trap before the ELF entry
        0x3c08_a440, // t0 = VI registers
        0x3c09_a400, // t1 = SP DMEM and IMEM
        0x3c0a_a404, // t2 = SP registers
        0x3c0b_a408, // t3 = SP_PC
    ];
    for (offset, word) in rsp.into_iter().enumerate() {
        payload.extend([
            0x3c0c_0000 | word >> 16,
            0x358c_0000 | (word & 0xffff),
            0xad2c_1000 | (4 * offset as u32), // sw t4, IMEM(t1)
        ]);
    }
    payload.extend([
        0x3c0c_3700, // SET_FILL_COLOR
        0xad2c_0100,
        0xad20_0104,
        0x3c0c_3605, // FILL_RECTANGLE
        0x358c_0028,
        0xad2c_0108,
        0xad20_010c,
        0xad60_0000, // SP_PC = 0
        0x340c_020d,
        0xad0c_0018, // VI_V_SYNC
        0x340c_0000 | horizontal,
        0xad0c_001c, // VI_H_SYNC
    ]);
    let after_h_sync = VirtualAddress(SEGMENT + 4 * payload.len() as u64);
    payload.extend([
        0xad0c_0020, // VI_H_SYNC_LEAP, low selected lane
        0x3c0c_0025,
        0x358c_01ff,
        0xad0c_0028, // VI_V_VIDEO, active image starts at line 18
        0x340c_3002,
        0xad0c_0000, // VI_CTRL
    ]);
    let after_activation = VirtualAddress(SEGMENT + 4 * payload.len() as u64);
    payload.extend([
        0x340d_0000 | u32::from(countdown), // ori t5, zero, countdown
        0,                                  // one extra tick between two-tick countdown lengths
        0x15a0_ffff,                        // delay: bne t5, zero, delay
        0x25ad_ffff,                        // addiu t5, t5, -1 (delay slot)
        0x340c_0005,                        // CLR_HALT | CLR_BROKE
        0xad4c_0010,                        // release the RSP
        0x1000_ffff,                        // idle: beq zero, zero, idle
        0,
    ]);
    let mut rom = production_ipl3_rom(&payload);
    rom[0x3e] = b'E';
    let mut machine =
        Machine::start_cartridge_ipl3(CartridgeImage::from_bytes(rom).unwrap()).unwrap();
    assert!(machine.set_rdp_output(RdpOutput::Host));
    let stores = vi_store_ticks(&mut machine, [after_h_sync, after_activation]);
    (machine, stores)
}

fn check_field_submission(mut run: impl FnMut(&mut Machine, u64) -> Option<RunReport>) {
    const RUN_BUDGET: u64 = 2_000_000;
    // Sample only the boot phase. The payload length and instruction
    // addresses stay fixed, so changing two immediates must leave the
    // VI activation time unchanged. No RSP result enters the calculation.
    let (_, stores) = boot_field_submission(3093, 0);
    let activated = stores[1];
    let ticks = |clocks: u64| (clocks * 93_750_000).div_ceil(48_681_818);

    // VI_CTRL owes 38 clocks. Six instructions through CLR_HALT,
    // including the final branch and slot, and one 44-clock I-cache
    // fill put release at activation + 88 + twice the countdown.
    // Starting at phase 0, six RSP issues and two interlocks finish at
    // +11 (issue offsets 0, 2, 3, 5, 6, 8, 9, 11).
    let earliest_release = activated + 38 + 6 + 44;
    // Line 1 takes the leap value, other lines take H_SYNC + 1.
    let field = |h: u64| first_active_line(stores, h + 1, ticks) + h + 16 * (h + 1);
    let horizontal = (3060..=3120)
        .find(|&h| {
            let release = ticks(field(h)) - 11;
            release.is_multiple_of(3) && (release - earliest_release).is_multiple_of(2)
        })
        .expect("a line length aligning VI and RSP issue");
    let field_clocks = field(horizontal);
    let first_field = GuestTime::from_ticks(ticks(field_clocks));
    let countdown = (first_field.ticks() - 11 - earliest_release) / 2;
    let (mut machine, actual) =
        boot_field_submission(horizontal as u32, u16::try_from(countdown).unwrap());
    assert_eq!(actual, stores);
    assert_ne!(
        first_field.ticks() % 3,
        1,
        "RSP must issue at the field tick"
    );
    let second_field =
        GuestTime::from_ticks(ticks(field_clocks + horizontal + 262 * (horizontal + 1)));

    let held = run(&mut machine, RUN_BUDGET).unwrap();
    assert_eq!(held.exit, ExecutionExit::RdpOutputPending);
    assert_eq!(machine.observe_cpu().time, first_field);
    assert_eq!(machine.video_registers().unwrap()[4], 36);
    #[cfg(feature = "rdp-output-window")]
    assert!(!machine.can_extend_pending_draw());
    assert_eq!(
        run(&mut machine, 0).unwrap().exit,
        ExecutionExit::RdpOutputPending
    );
    let capture = machine.take_rdp_commands().unwrap();
    assert_eq!(capture.commands.len(), 2);
    assert!(!capture.incomplete);
    machine.complete_rdp(&[]).unwrap();

    assert_eq!(
        run(&mut machine, 0),
        Some(RunReport {
            exit: ExecutionExit::EventDue { at: first_field },
            retired: 0,
        })
    );
    assert_eq!(machine.observe_cpu().time, first_field);
    assert_eq!(
        run(&mut machine, RUN_BUDGET).unwrap().exit,
        ExecutionExit::EventDue { at: second_field }
    );
}

#[test]
fn production_ipl3_guest_video_fields_follow_the_destination_clock() {
    const SEGMENT: u64 = 0xffff_ffff_8000_2400;
    // Libdragon `vi_ntsc_p` and `vi_pal_p` (src/vi.h at e356bf3f): VI_BURST,
    // V_SYNC, H_SYNC, H_SYNC_LEAP, H_VIDEO, V_VIDEO and V_BURST.
    const NTSC: [u32; 7] = [
        0x03e5_2239,
        0x0000_020d,
        0x0000_0c15,
        0x0c15_0c15,
        0x006c_02ec,
        0x0025_01ff,
        0x000e_0204,
    ];
    const PAL: [u32; 7] = [
        0x0404_233a,
        0x0000_0271,
        0x0015_0c69,
        0x0c6f_0c6e,
        0x0080_0300,
        0x005f_0239,
        0x0009_026b,
    ];
    // Ceiling conversion from video clocks to nominal CPU ticks.
    let ticks = |clocks: u64, clock_hz: u64| (clocks * 93_750_000).div_ceil(clock_hz);
    // (destination, preset, video clock, active-image line, the clocks from
    // the first line to the first image line, and from there to the next).
    // NTSC: line 1 uses leap 0xc15, then 3094-clock lines; line 18 starts.
    // PAL: leap pattern 0b10101 selects 0xc6f on the first field's line 1
    // and 0xc6e on the second; other lines are 0xc69 + 1 = 3178 clocks.
    for (destination, preset, clock_hz, line, to_image, field) in [
        (
            b'E',
            NTSC,
            48_681_818,
            18,
            3093 + 16 * 3094,
            262 * 3094 + 3093,
        ),
        (
            b'P',
            PAL,
            49_656_530,
            47,
            3183 + 45 * 3178,
            312 * 3178 + 3182,
        ),
    ] {
        let mut payload = vec![
            0x0000_000du32, // trap if execution starts at the segment base
            0x3c08_a440,    // lui t0, $a440 (VI)
        ];
        for (value, offset) in preset
            .into_iter()
            .zip([0x14, 0x18, 0x1c, 0x20, 0x24, 0x28, 0x2c])
        {
            payload.extend([
                0x3c09_0000 | value >> 16,    // lui t1, upper
                0x3529_0000 | value & 0xffff, // ori t1, t1, lower
                0xad09_0000 | offset,         // sw t1, register
            ]);
        }
        payload.extend([
            0x3409_3002, // ori t1, zero, pixel advance 3 | 16-bit
            0xad09_0000, // sw t1, VI_CTRL
        ]);
        let h_sync = payload.iter().position(|&op| op == 0xad09_001c).unwrap();
        let after_h_sync = VirtualAddress(SEGMENT + 4 * (h_sync + 1) as u64);
        let idle = VirtualAddress(SEGMENT + 4 * payload.len() as u64);
        payload.extend([0x1000_ffff, 0]); // idle: beq zero, zero, idle
        let mut rom = production_ipl3_rom(&payload);
        rom[0x3e] = destination;
        let image = CartridgeImage::from_bytes(rom).unwrap();
        let mut machine = Machine::start_cartridge_ipl3(image).unwrap();
        let stores = vi_store_ticks(&mut machine, [after_h_sync, idle]);
        let period = u64::from(preset[2] & 0xfff) + 1;
        let first_line = first_active_line(stores, period, |clocks| ticks(clocks, clock_hz));
        let image_start = first_line + to_image;
        for start in [image_start, image_start + field] {
            let report = machine.run_to_field(u64::MAX).unwrap();
            assert_eq!(
                report.exit,
                ExecutionExit::EventDue {
                    at: GuestTime::from_ticks(ticks(start, clock_hz))
                },
                "destination {}",
                destination as char
            );
            assert_eq!(machine.video_registers().unwrap()[4], 2 * line);
        }
    }
}

#[test]
fn production_ipl3_reads_a_cold_controller_pak_and_cartridge_save_together() {
    const SEGMENT: u64 = 0xffff_ffff_8000_2400;
    const EXCHANGE: u32 = 0x2500;
    const IDENTIFY: u32 = 0x2600;
    const READ: u32 = 0x2640;
    const REPLY: u32 = 0x3000;
    const JAL_EXCHANGE: u32 = 0x0c00_0000 | (EXCHANGE >> 2);
    let mut payload = vec![
        0x0000_000d, // trap if entered before the ELF entry
        JAL_EXCHANGE,
        0x3404_0000 | IDENTIFY,
        JAL_EXCHANGE,
        0x3404_0000 | READ,
        0,
    ];
    let read_call = VirtualAddress(SEGMENT + 12);
    let end = VirtualAddress(SEGMENT + 20);
    payload.resize(((EXCHANGE - 0x2400) / 4) as usize, 0);
    payload.extend([
        0x3c08_a480, // t0 = uncached SI registers
        0xad04_0000, // SI_DRAM_ADDR selects the request
        0x3c0a_1fc0,
        0x354a_07c0, // t2 = physical PIF RAM
        0xad0a_0010, // SI_PIF_ADDR_WR64B
        0x8d09_0018, // poll SI_STATUS before changing the DRAM address
        0x3129_0003,
        0x1520_fffd,
        0,
        0xad00_0018, // acknowledge the write interrupt
        0x3409_0000 | REPLY,
        0xad09_0000, // SI_DRAM_ADDR selects the response buffer
        0xad0a_0004, // SI_PIF_ADDR_RD64B, exchange with both devices
        0,           // publish the pending reply
        0xad00_0018,
        0x03e0_0008, // jr ra
        0,
    ]);
    let reply_pending = VirtualAddress(0xffff_ffff_8000_0000 + u64::from(EXCHANGE + 52));
    let mut identify = [0; 64];
    identify[..3].copy_from_slice(&[1, 3, 0]); // port 1 Info
    identify[9..12].copy_from_slice(&[1, 3, 0]); // cartridge EEPROM Info
    identify[15] = 0xfe;
    identify[63] = 1;
    let mut read = [0; 64];
    read[..5].copy_from_slice(&[3, 33, 2, 0, 0]); // Pak block zero, address CRC zero
    read[41..45].copy_from_slice(&[2, 8, 4, 0]); // EEPROM block zero
    read[53] = 0xfe;
    read[63] = 1;
    for (address, frame) in [(IDENTIFY, identify), (READ, read)] {
        payload.resize(((address - 0x2400) / 4) as usize, 0);
        payload.extend(
            frame
                .as_chunks::<4>()
                .0
                .iter()
                .copied()
                .map(u32::from_be_bytes),
        );
    }
    let mut rom = production_ipl3_rom(&payload);
    rom[0x3c..0x40].copy_from_slice(&[b'E', b'D', b'E', 0x10]);
    let cartridge = CartridgeImage::from_bytes(rom).unwrap();
    let record = [0x81, 0x29, 0xa3, 0x46, 0xac, 0xe0, 0x7b, 0x12];
    let mut save = vec![0xff; 512];
    save[..8].copy_from_slice(&record);
    let block: [u8; 32] = std::array::from_fn(|index| index as u8);
    let mut pak = Box::new([0; 32 * 1024]);
    pak[..32].copy_from_slice(&block);
    let mut machine = Machine::start_cartridge_ipl3_with_controller_pak(
        cartridge,
        Some(save.into_boxed_slice()),
        pak,
    )
    .unwrap();
    let run = |machine: &mut Machine, pc, budget| {
        machine.run(RunRequest {
            stop_at: Some(pc),
            instruction_budget: budget,
            event_at: None,
        })
    };
    assert_eq!(
        run(&mut machine, read_call, 2_000_000).exit,
        ExecutionExit::ReachedPc
    );
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(REPLY + 3), 3),
        Some(&[5, 0, 3][..]) // Info reports a newly inserted Controller Pak
    );
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(REPLY + 12), 3),
        Some(&[0, 0x80, 0][..]) // 4 Kibit EEPROM
    );
    assert_eq!(
        run(&mut machine, reply_pending, 6_144).exit,
        ExecutionExit::ReachedPc
    );
    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&machine.snapshot());
    assert_eq!(run(&mut machine, end, 8).exit, ExecutionExit::ReachedPc);
    let replay_report = replay.run_integer_ir(RunRequest {
        stop_at: Some(end),
        instruction_budget: 8,
        event_at: None,
    });
    assert_eq!(replay_report.run.exit, ExecutionExit::ReachedPc);
    assert!(replay_report.ir_retired != 0);
    for candidate in [&machine, &replay] {
        // N64brew Joybus rev. 5942 and pinned libdragon CRC both give
        // 0x33 for the ascending bytes 0 through 31.
        assert_eq!(
            candidate.observe_bytes(PhysicalAddress(REPLY + 5), 32),
            Some(block.as_slice())
        );
        assert_eq!(
            candidate.observe_bytes(PhysicalAddress(REPLY + 37), 1),
            Some(&[0x33][..])
        );
        assert_eq!(
            candidate.observe_bytes(PhysicalAddress(REPLY + 45), 8),
            Some(record.as_slice())
        );
        assert_eq!(
            candidate.cartridge_controller_pak().map(|p| &p[..32]),
            Some(block.as_slice())
        );
        assert_eq!(
            candidate.cartridge_eeprom().map(|s| &s[..8]),
            Some(record.as_slice())
        );
    }
    assert_eq!(machine.state_digest(), replay.state_digest());
}

/// Reads the RDRAM size the production IPL3 leaves at DMEM 0 (the word the
/// pinned nemu64-test entry point reads), stores it at 7 MiB, then copies
/// the readback to 0x2000. Without a device at 7 MiB the readback is zero.
const RDRAM_SIZE_PROBE: [u32; 10] = [
    0x0000_000d, // BREAK if execution starts at the segment base
    0x3c08_a400, // lui t0, $a400 (DMEM)
    0x8d09_0000, // lw t1, 0(t0)
    0x3c0a_a070, // lui t2, $a070 (uncached 7 MiB)
    0xad49_0000, // sw t1, 0(t2)
    0x8d4b_0000, // lw t3, 0(t2)
    0x3c0c_a000, // lui t4, $a000
    0xad8b_2000, // sw t3, $2000(t4)
    0x1000_ffff, // b .
    0,
];

#[test]
fn production_ipl3_discovers_and_maps_the_expansion_pak() {
    let rom = production_ipl3_rom(&RDRAM_SIZE_PROBE);
    let mut machine =
        Machine::start_cartridge_ipl3(CartridgeImage::from_bytes(rom.clone()).unwrap()).unwrap();
    machine.install_expansion_pak().unwrap();
    let result = machine.run(RunRequest {
        stop_at: Some(VirtualAddress(0xffff_ffff_8000_2420)),
        instruction_budget: 3_000_000,
        event_at: None,
    });
    assert_eq!(result.exit, ExecutionExit::ReachedPc);
    assert_eq!(
        machine.observe_word(PhysicalAddress(0x0070_0000)),
        Some(0x0080_0000)
    );
    assert_eq!(
        machine.observe_word(PhysicalAddress(0x2000)),
        Some(0x0080_0000)
    );
    assert_eq!(
        machine.install_expansion_pak(),
        Err(pinch64_core::ExpansionPakError::NotCold)
    );

    // The same image on the base console sees 4 MiB. No device answers at
    // 7 MiB there, so the store is dropped and the readback is zero.
    let mut base = Machine::start_cartridge_ipl3(CartridgeImage::from_bytes(rom).unwrap()).unwrap();
    let result = base.run(RunRequest {
        stop_at: Some(VirtualAddress(0xffff_ffff_8000_2420)),
        instruction_budget: 3_000_000,
        event_at: None,
    });
    assert_eq!(result.exit, ExecutionExit::ReachedPc);
    assert_eq!(base.observe_word(PhysicalAddress(0x0070_0000)), None);
    assert_eq!(base.observe_word(PhysicalAddress(0x2000)), Some(0));
    assert_eq!(base.observe_cpu().register(9), Some(0x0040_0000));
    assert_ne!(machine.state_digest(), base.state_digest());
}

#[test]
fn observe_bytes_rejects_a_span_split_by_the_first_matching_chip() {
    let setup = [
        0x0000_000d, // BREAK if execution starts at the segment base
        0x3c08_a020, // uncached start of chip 1
        0x3c09_1234,
        0x3529_5678,
        0xad09_0000,
        0x3c08_a060, // uncached start of chip 3
        0x3c09_2345,
        0x3529_6789,
        0xad09_fffc, // last word of chip 2
        0x3c09_3456,
        0x3529_789a,
        0xad09_0000, // first word of chip 3
    ];
    let remap = [
        0x3c08_a3f0, // directed RDRAM registers
        0x3c09_1800, // DeviceId = 6 in bus byte order
        0xad09_0804, // chip 1 moves from ID 2 to ID 6
    ];
    let rom = production_ipl3_rom(&[setup.as_slice(), &remap].concat());
    let mut machine =
        Machine::start_cartridge_ipl3(CartridgeImage::from_bytes(rom).unwrap()).unwrap();
    machine.install_expansion_pak().unwrap();
    let report = machine.run(RunRequest {
        stop_at: Some(VirtualAddress(
            0xffff_ffff_8000_2400 + 4 * setup.len() as u64,
        )),
        instruction_budget: 3_000_000,
        event_at: None,
    });
    assert_eq!(report.exit, ExecutionExit::ReachedPc, "{report:?}");

    let last_word = PhysicalAddress(0x005f_fffc);
    let next_word = PhysicalAddress(0x0060_0000);
    assert_eq!(
        machine.observe_bytes(last_word, 8),
        Some([0x23, 0x45, 0x67, 0x89, 0x34, 0x56, 0x78, 0x9a].as_slice())
    );

    assert!(machine.read_rdram_for_rdp(last_word.0, &mut [0; 8]));
    assert!(machine.read_hidden_rdram_for_rdp(last_word.0, &mut [0; 4]));

    let retired = remap.len() as u64;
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

    // The tail still comes from chip 2, but chip 1 now answers ID 6
    // before chip 3. Those two words no longer share a backing slice.
    assert_eq!(machine.observe_word(last_word), Some(0x2345_6789));
    assert_eq!(machine.observe_word(next_word), Some(0x1234_5678));
    assert_eq!(machine.observe_bytes(last_word, 8), None);
    assert!(!machine.read_rdram_for_rdp(last_word.0, &mut [0; 8]));
    assert!(!machine.read_hidden_rdram_for_rdp(last_word.0, &mut [0; 4]));
}

#[test]
fn an_rdp_full_rdram_read_applies_low_current_to_an_interior_chip() {
    const LOW_ADDRESS: u32 = 0x0020_2000;
    const STABLE_ADDRESS: u32 = 0x0070_2000;
    const LOW_WORD: u32 = 0x1234_5678;
    const STABLE_WORD: u32 = 0x89ab_cdef;
    let payload = [
        0x0000_000d, // BREAK if execution starts at the segment base
        0x3c08_a020, // t0 = chip ID 2's uncached RAM
        0x3c09_1234,
        0x3529_5678,
        0xad09_2000, // store the word before lowering current
        0x3c08_a070, // t0 = uncached RAM on the last chip
        0x3c09_89ab,
        0x3529_cdef,
        0xad09_2000, // store a stable control word
        0x3c08_a3f0, // t0 = chip registers
        0x3c09_46c0,
        0x3529_c040, // enabled, manual CCI 8 (inverted pins, RDRAM rev. 5944)
        0xad09_080c, // write Mode for chip ID 2 only
    ];
    let end = VirtualAddress(0xffff_ffff_8000_2400 + 4 * payload.len() as u64);
    let rom = production_ipl3_rom(&payload);
    let mut machine =
        Machine::start_cartridge_ipl3(CartridgeImage::from_bytes(rom).unwrap()).unwrap();
    machine.install_expansion_pak().unwrap();
    let report = machine.run(RunRequest {
        stop_at: Some(end),
        instruction_budget: 3_000_000,
        event_at: None,
    });
    assert_eq!(report.exit, ExecutionExit::ReachedPc, "{report:?}");

    // Raw inspection still sees the stored word. At CCI 8, the RDP reads
    // zero from that chip whether it reads the word or refreshes its mirror.
    assert_eq!(
        machine.observe_word(PhysicalAddress(LOW_ADDRESS)),
        Some(LOW_WORD)
    );
    let mut narrow = [0xff; 4];
    assert!(machine.read_rdram_for_rdp(LOW_ADDRESS, &mut narrow));
    assert_eq!(narrow, [0; 4]);

    let mut full = vec![0; 8 * 1024 * 1024];
    assert!(machine.read_rdram_for_rdp(0, &mut full));
    assert_eq!(&full[LOW_ADDRESS as usize..][..4], &narrow);
    assert_eq!(
        &full[STABLE_ADDRESS as usize..][..4],
        &STABLE_WORD.to_be_bytes()
    );
}

#[test]
fn expansion_pak_needs_a_cold_cartridge_machine() {
    let mut machine = Machine::new(VirtualAddress(0xffff_ffff_a000_0000));
    assert_eq!(
        machine.install_expansion_pak(),
        Err(pinch64_core::ExpansionPakError::NoCartridge)
    );
}

#[test]
fn an_rdp_host_resyncs_everything_until_the_ipl3_maps_rdram_in_order() {
    // Until IPL3 has mapped RDRAM, the RDP's view of RAM is not RAM itself,
    // so an RDP host must take all of it. (Low current with chips in order is
    // covered by the `ri.rs` unit test.)
    let mut machine =
        Machine::start_ntsc_6102_ipl3(CartridgeImage::from_bytes(LIBDRAGON.to_vec()).unwrap())
            .unwrap();
    assert_eq!(machine.take_rdram_writes_for_rdp(), None, "new contents");
    for stop in [SP_CLEAR_REQUESTED, FIRST_CHIP_CURRENT_ENTRY] {
        assert_eq!(
            machine
                .run(RunRequest {
                    stop_at: Some(stop),
                    instruction_budget: 4000,
                    event_at: None,
                })
                .exit,
            ExecutionExit::ReachedPc
        );
        assert_eq!(machine.take_rdram_writes_for_rdp(), None, "{stop:?}");
    }
    let mut identity_after = None;
    for chunk in 0..200 {
        machine.run(RunRequest {
            stop_at: None,
            instruction_budget: 1000,
            event_at: None,
        });
        if machine.take_rdram_writes_for_rdp().is_some() {
            identity_after = Some(chunk);
            break;
        }
    }
    assert!(identity_after.is_some(), "IPL3 maps RDRAM in order");
    assert!(machine.take_rdram_writes_for_rdp().is_some());
}

#[test]
fn production_ipl3_reads_si_response_from_completed_upload_cursor() {
    // Accu64 #545 and #546 observe the last burst address after WR64B.
    let wait = [
        0x8d0b_0018, // lw t3, SI_STATUS
        0x316b_0001, // andi t3, t3, DMA_BUSY
        0x1560_fffd,
        0,
    ];
    let mut words = vec![
        0x0000_000d,
        0x3c08_a480, // SI
        0x3c09_1fc0,
        0x3529_07c0, // PIF RAM
        0x340a_2500, // packet
        0xad0a_0000,
        0xad09_0010, // WR64B
    ];
    words.extend(wait);
    words.extend([
        0x8d10_0000, // s0: completed upload cursor
        0xad00_0018, // ACK
        0x8d11_0018, // s1: status after ACK
        0x8d12_0000, // s2: cursor after ACK
        0xad09_0004, // RD64B without another SI_DRAM_ADDR
    ]);
    words.extend(wait);
    words.extend([
        0x8d13_0000, // s3: completed read cursor
        0x8d14_0018, // s4: completed read status
    ]);
    let end = VirtualAddress(0xffff_ffff_8000_2400 + 4 * words.len() as u64);
    let mut packet = [0x1234_5678u32; 16];
    packet[0] = 0xfe00_0000; // End-of-frame before any channel request.
    packet[15] = 1; // Configure Joybus.
    words.resize(0x100 / 4, 0);
    words.extend(packet);
    words.resize(0x180 / 4, 0xa5a5_a5a5);
    let image = CartridgeImage::from_bytes(production_ipl3_rom(&words)).unwrap();
    let mut machine = Machine::start_cartridge_ipl3(image).unwrap();
    let report = machine.run(RunRequest {
        stop_at: Some(end),
        event_at: None,
        instruction_budget: 2_000_000,
    });
    assert_eq!(report.exit, ExecutionExit::ReachedPc, "{report:?}");
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(16), Some(0x2538));
    assert_eq!(cpu.register(17), Some(0));
    assert_eq!(cpu.register(18), Some(0x2538));
    assert_eq!(cpu.register(19), Some(0x2570));
    assert_eq!(cpu.register(20), Some(0x1000));

    let packet = packet.map(u32::to_be_bytes).concat();
    let mut expected = [0xa5; 128];
    expected[..56].copy_from_slice(&packet[..56]);
    expected[56..120].copy_from_slice(&packet);
    expected[119] = 0; // PIF clears the configure flag.
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(0x2500), expected.len()),
        Some(expected.as_slice())
    );
}

#[test]
fn production_ipl3_keeps_the_first_si_read_on_busy_retarget_and_retrigger() {
    // Accu64 #503 and #506. A fresh no-wire packet, two rejected writes
    // and then another read using the retained last-burst address.
    let wait = [
        0x8d0b_0018, // lw t3, SI_STATUS
        0x316b_0001, // andi t3, t3, DMA_BUSY
        0x1560_fffd,
        0,
    ];
    let mut words = vec![
        0x0000_000d,
        0x3c08_a480, // SI
        0x3c09_1fc0,
        0x3529_07c0, // PIF RAM
        0x340a_2500, // packet
        0xad0a_0000,
        0xad09_0010, // WR64B
    ];
    words.extend(wait);
    words.extend([
        0xad00_0018, // ACK
        0x340a_2600, // destination A
        0xad0a_0000,
        0xad09_0004, // RD64B
        0x340a_2700, // destination B
        0xad0a_0000, // attempt retarget
        0xad09_0004, // attempt duplicate
        0x8d10_0018, // s0: busy and error
    ]);
    let pc = |n: usize| VirtualAddress(0xffff_ffff_8000_2400 + 4 * n as u64);
    let pending = pc(words.len());
    words.extend(wait);
    words.extend([
        0x8d11_0000, // s1: retained cursor
        0x8d12_0018, // s2: interrupt and error
        0xad00_0018,
        0x8d13_0018, // s3: error survives ACK
        0xad09_0004, // RD64B without another SI_DRAM_ADDR
    ]);
    words.extend(wait);
    words.extend([0x8d14_0000, 0x8d15_0018]);
    let end = pc(words.len());
    words.resize(0x100 / 4, 0);
    words.push(0xfe00_0000);
    words.extend([0x1234_5678; 14]);
    words.push(1);
    words.resize(0x340 / 4, 0xa5a5_a5a5);
    let image = CartridgeImage::from_bytes(production_ipl3_rom(&words)).unwrap();
    let mut machine = Machine::start_cartridge_ipl3(image).unwrap();
    let run_to = |machine: &mut Machine, pc| {
        let report = machine.run(RunRequest {
            stop_at: Some(pc),
            event_at: None,
            instruction_budget: 2_000_000,
        });
        assert_eq!(report.exit, ExecutionExit::ReachedPc, "{report:?}");
    };
    run_to(&mut machine, pending);
    assert_eq!(machine.observe_cpu().register(16), Some(9));
    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&machine.snapshot());
    for current in [&mut machine, &mut replay] {
        run_to(current, end);
        for (r, expected) in [
            (17, 0x2638),
            (18, 0x1008),
            (19, 8),
            (20, 0x2670),
            (21, 0x1008),
        ] {
            assert_eq!(current.observe_cpu().register(r), Some(expected));
        }
        let mut expected = [0xa5; 0x140];
        for start in [0, 56] {
            expected[start..start + 60]
                .copy_from_slice(current.observe_bytes(PhysicalAddress(0x2500), 60).unwrap());
            expected[start + 60..start + 64].fill(0);
        }
        assert_eq!(
            current.observe_bytes(PhysicalAddress(0x2600), expected.len()),
            Some(&expected[..])
        );
    }
    assert_eq!(machine.state_digest(), replay.state_digest());
}

#[test]
fn production_ipl3_rejects_wr64b_during_timed_si_read() {
    assert_busy_si_upload_is_rejected(0x04);
}

#[test]
fn production_ipl3_rejects_wr64b_during_timed_si_upload() {
    assert_busy_si_upload_is_rejected(0x10);
}

fn assert_busy_si_upload_is_rejected(active_strobe: u32) {
    // Configure a no-wire frame, then issue a supported WR64B while only the
    // first strobe owns SI. There is no busy address write to set DMA_ERROR.
    let wait = [
        0x8d0b_0018, // lw t3, SI_STATUS
        0x316b_0001, // andi t3, t3, DMA_BUSY
        0x1560_fffd,
        0,
    ];
    let mut words = vec![
        0x0000_000d,
        0x3c08_a480, // SI
        0x3c09_1fc0,
        0x3529_07c0, // PIF RAM
        0x3c0c_a000, // uncached RDRAM
        0x340a_2500, // initial frame
        0xad0a_0000,
        0xad09_0010, // WR64B
    ];
    words.extend(wait);
    words.extend([
        0xad00_0018, // ACK setup upload
        0x340a_2600, // active DMA's RDRAM frame
        0xad0a_0000,
        0xad09_0000 | active_strobe,
        0x8d10_0018, // s0: busy before contention
        0xad80_2604, // edit the RDRAM marker while the first DMA is busy
        0xad09_0010, // attempt WR64B
        0x8d11_0018, // s1: busy and error
        0x8d12_0000, // s2: active address
    ]);
    let pc = |n: usize| VirtualAddress(0xffff_ffff_8000_2400 + 4 * n as u64);
    let pending = pc(words.len());
    words.extend(wait);
    words.extend([
        0x8d13_0000, // s3: completed cursor
        0x8d14_0018, // s4: interrupt and error
        0xad00_0018, // ACK first transfer
        0x8d15_0018, // s5: error survives ACK
        0x340a_2700, // continuation readback destination
        0xad0a_0000,
        0xad09_0004, // RD64B
    ]);
    words.extend(wait);
    words.push(0x8d16_0018); // s6: continuation interrupt and error
    let end = pc(words.len());

    let mut original = [0x1234_5678u32; 16];
    original[0] = 0xfe00_0000; // End-of-frame before any channel request.
    original[15] = 1; // Configure Joybus.
    let mut upload = original;
    upload[1] = 0x8765_4321;
    words.resize(0x100 / 4, 0);
    words.extend(original);
    words.resize(0x200 / 4, 0xa5a5_a5a5);
    words.extend(upload);
    words.resize(0x340 / 4, 0xa5a5_a5a5);
    let image = CartridgeImage::from_bytes(production_ipl3_rom(&words)).unwrap();
    let mut machine = Machine::start_cartridge_ipl3(image).unwrap();
    let run_to = |machine: &mut Machine, pc| {
        let report = machine.run(RunRequest {
            stop_at: Some(pc),
            event_at: None,
            instruction_budget: 2_000_000,
        });
        assert_eq!(report.exit, ExecutionExit::ReachedPc, "{report:?}");
    };
    run_to(&mut machine, pending);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(16), Some(1));
    assert_eq!(cpu.register(17), Some(9));
    assert_eq!(cpu.register(18), Some(0x2600));
    assert_eq!(machine.observe_word(PhysicalAddress(0x2604)), Some(0));

    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&machine.snapshot());
    run_to(&mut replay, end);
    run_to(&mut machine, end);
    assert_eq!(machine.state_digest(), replay.state_digest());
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(19), Some(0x2638));
    assert_eq!(cpu.register(20), Some(0x1008));
    assert_eq!(cpu.register(21), Some(8));
    assert_eq!(cpu.register(22), Some(0x1008));

    let reading = active_strobe == 0x04;
    let mut reply = if reading { original } else { upload };
    reply[15] = 0; // The PIF clears the configure flag.
    let reply = reply.map(u32::to_be_bytes).concat();
    let mut edited = upload;
    edited[1] = 0;
    let edited = edited.map(u32::to_be_bytes).concat();
    let active_buffer = if reading { &reply } else { &edited };
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(0x2600), 64),
        Some(active_buffer.as_slice())
    );
    assert_eq!(
        machine.observe_bytes(PhysicalAddress(0x2700), 64),
        Some(reply.as_slice())
    );
}

#[test]
fn production_ipl3_keeps_the_first_eeprom_read_on_busy_retarget_and_retrigger() {
    const FRAME: u32 = 0x2500;
    const FIRST: u32 = 0x2600;
    const ALTERNATE: u32 = 0x2700;
    const RECORD: [u8; 8] = [0x81, 0x29, 0xa3, 0x46, 0xac, 0xe0, 0x7b, 0x12];

    // Exercise the Accu64 #503/#506 busy-read contract with an isolated
    // EEPROM READ (Joybus rev. 5942), using block 63 of the 4 Kibit save.
    let wait = [
        0x8d0b_0018, // lw t3, SI_STATUS
        0x316b_0001, // andi t3, t3, DMA_BUSY
        0x1560_fffd,
        0,
    ];
    let mut words = vec![
        0x0000_000d,
        0x3c08_a480, // SI
        0x3c09_1fc0,
        0x3529_07c0, // PIF RAM
        0x340a_0000 | FRAME,
        0xad0a_0000,
        0xad09_0010, // WR64B
    ];
    words.extend(wait);
    words.extend([
        0xad00_0018, // ACK upload
        0x340a_0000 | FIRST,
        0xad0a_0000,
        0xad09_0004, // RD64B
        0x8d10_0018, // s0: busy before contention
        0x340a_0000 | ALTERNATE,
        0xad0a_0000, // attempt retarget
        0xad09_0004, // attempt duplicate
        0x8d11_0018, // s1: busy and error
        0x8d12_0000, // s2: original destination still selected
    ]);
    let pc = |n: usize| VirtualAddress(0xffff_ffff_8000_2400 + 4 * n as u64);
    let pending = pc(words.len());
    words.extend(wait);
    words.extend([
        0x8d13_0018, // s3: interrupt and error
        0xad00_0018, // ACK reply
        0x8d14_0018, // s4: error survives ACK
    ]);
    let end = pc(words.len());

    let mut frame = [0; 64];
    frame[4..8].copy_from_slice(&[2, 8, 4, 63]);
    frame[8..16].fill(0x55);
    frame[16] = 0xfe;
    frame[63] = 1;
    words.resize(((FRAME - 0x2400) / 4) as usize, 0);
    let (packet_words, _) = frame.as_chunks::<4>();
    words.extend(packet_words.iter().copied().map(u32::from_be_bytes));
    words.resize(((ALTERNATE + 64 - 0x2400) / 4) as usize, 0xa5a5_a5a5);
    let mut rom = production_ipl3_rom(&words);
    rom[0x3c..0x40].copy_from_slice(&[b'E', b'D', b'E', 0x10]);
    let image = CartridgeImage::from_bytes(rom).unwrap();
    let mut save = vec![0xff; 512];
    save[504..].copy_from_slice(&RECORD);
    let mut machine =
        Machine::start_cartridge_ipl3_with_save(image, save.into_boxed_slice()).unwrap();

    let run_to = |machine: &mut Machine, pc| {
        let report = machine.run(RunRequest {
            stop_at: Some(pc),
            instruction_budget: 2_000_000,
            event_at: None,
        });
        assert_eq!(report.exit, ExecutionExit::ReachedPc, "{report:?}");
    };
    run_to(&mut machine, pending);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(16), Some(1));
    assert_eq!(cpu.register(17), Some(9));
    assert_eq!(cpu.register(18), Some(u64::from(FIRST)));
    let untouched = [0xa5; 64];
    for destination in [FIRST, ALTERNATE] {
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(destination), 64),
            Some(untouched.as_slice())
        );
    }

    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&machine.snapshot());
    frame[8..16].copy_from_slice(&RECORD);
    frame[63] = 0;
    for current in [&mut machine, &mut replay] {
        run_to(current, end);
        let cpu = current.observe_cpu();
        assert_eq!(cpu.register(19), Some(0x1008));
        assert_eq!(cpu.register(20), Some(8));
        assert_eq!(
            current.observe_bytes(PhysicalAddress(FIRST), 64),
            Some(frame.as_slice())
        );
        assert_eq!(
            current.observe_bytes(PhysicalAddress(ALTERNATE), 64),
            Some(untouched.as_slice())
        );
    }
    assert_eq!(machine.state_digest(), replay.state_digest());
}

#[test]
fn production_ipl3_keeps_a_posted_pif_store_busy_and_orders_the_load() {
    // Accu64 direct store controls: an adjacent store loses, immediate
    // STATUS observes both busy bits and an ordered LW sees the first tag.
    let words = [
        0x0000_000d,
        0x3c08_a480, // SI
        0x3c09_bfc0,
        0x3529_07c0, // PIF RAM
        0x340a_1357,
        0x340b_2468,
        0xad00_0018, // ACK
        0xad2a_0000, // post first tag
        0xad2b_0000, // adjacent write must not replace it
        0x8d10_0018, // s0 = SI_STATUS
        0x8d31_0000, // s1 = PIF word
        0x8d12_0018, // s2 = SI_STATUS after LW
        0xad00_0018, // ACK
        0xad2b_0000, // word now available
        0x8d33_0000, // s3 = PIF word
        0x8d14_0018, // s4 = SI_STATUS
        0x0000_000d,
    ];
    let image = CartridgeImage::from_bytes(production_ipl3_rom(&words)).unwrap();
    let mut machine = Machine::start_cartridge_ipl3(image).unwrap();
    let run_to = |machine: &mut Machine, index: u64| {
        let report = machine.run(RunRequest {
            stop_at: Some(VirtualAddress(0xffff_ffff_8000_2400 + 4 * index)),
            event_at: None,
            instruction_budget: 2_000_000,
        });
        assert_eq!(report.exit, ExecutionExit::ReachedPc, "{report:?}");
    };
    run_to(&mut machine, 10);
    let mut restored = Machine::new(VirtualAddress(0));
    restored.restore(&machine.snapshot());
    for current in [&mut machine, &mut restored] {
        run_to(current, 16);
        let cpu = current.observe_cpu();
        assert_eq!(cpu.register(17), Some(0x1357));
        assert_eq!(cpu.register(16), Some(3));
        assert_eq!(cpu.register(18), Some(0x1000));
        assert_eq!(cpu.register(19), Some(0x2468));
        assert_eq!(cpu.register(20), Some(0x1000));
    }
    assert_eq!(machine.state_digest(), restored.state_digest());
}

#[test]
fn production_ipl3_pif_load_waits_after_the_posted_store_goes_idle() {
    // Accu64's posted PIF data-read aperture puts the nominal read opening
    // at 2,048 Count after WR4B, with a settled 1,000 Count LW after it.
    const RETURN_TICKS: u64 = (2_048 + 1_000) * 2;
    const TAG: u32 = 0x1234_5678;
    let words = [
        0x0000_000d,
        0x3c08_a480, // SI
        0x3c0c_a430, // MI
        0xad00_0018, // ACK
        0x3c09_bfc0,
        0x3529_07c0, // PIF RAM
        0x3c0a_0000 | (TAG >> 16),
        0x354a_0000 | (TAG & 0xffff),
        0x340b_06de, // countdown of 1,759 branch and delay-slot pairs
        0,           // finish warming the WR4B and LW instruction line
        0xad2a_0000, // WR4B
        0x1560_ffff, // bnez t3, countdown
        0x256b_ffff, // addiu t3,t3,-1
        0x8d10_0018, // s0 = SI_STATUS before LW
        0x8d91_0008, // s1 = MI_INTR before LW
        0x8d32_0000, // s2 = PIF word
        0x8d13_0018, // s3 = SI_STATUS after LW
        0x0000_000d,
    ];
    let image = CartridgeImage::from_bytes(production_ipl3_rom(&words)).unwrap();
    let mut machine = Machine::start_cartridge_ipl3(image).unwrap();
    let run_to = |machine: &mut Machine, index: u64| {
        let report = machine.run(RunRequest {
            stop_at: Some(VirtualAddress(0xffff_ffff_8000_2400 + 4 * index)),
            event_at: None,
            instruction_budget: 2_000_000,
        });
        assert_eq!(report.exit, ExecutionExit::ReachedPc, "{report:?}");
    };

    run_to(&mut machine, 10);
    let store_issue = machine.observe_cpu().time.ticks();
    run_to(&mut machine, 15);
    let before_load = machine.observe_cpu();
    assert!((2_200..4_096).contains(&(before_load.time.ticks() - store_issue)));
    assert_eq!(before_load.register(16), Some(0x1000)); // both busy bits clear, SI IRQ set
    assert_eq!(before_load.register(17).unwrap() & 2, 2); // MI.SI asserted

    let checkpoint =
        pinch64_core::Snapshot::from_bytes(&machine.snapshot_bytes(), &machine).unwrap();
    let mut restored = Machine::new(VirtualAddress(0));
    restored.restore(&checkpoint);
    for current in [&mut machine, &mut restored] {
        run_to(current, 16);
        // LW issue is one tick before retirement, inside the observed
        // +1,795..1,797 Count opening (two CPU ticks per Count).
        // Boot DMA timing sets the CPU phase here, so allow the window.
        let issue = current.observe_cpu().time.ticks() - 1 - store_issue;
        assert!((3_590..3_596).contains(&issue), "{issue}");
        run_to(current, 17);
        let cpu = current.observe_cpu();
        assert_eq!(cpu.register(18), Some(u64::from(TAG)));
        assert_eq!(cpu.register(19), Some(0x1000));
        // The status instruction issues at the LW return and retires one tick later.
        assert_eq!(cpu.time.ticks(), store_issue + RETURN_TICKS + 1);
    }
    assert_eq!(machine.state_digest(), restored.state_digest());
}

#[test]
fn pif_ram_that_boot_never_uses_reads_zero() {
    // The PIF zeroes its RAM and boot uses it from the CIC seeds on.
    let words = [
        0x0000_000d,
        0x3c09_bfc0,
        0x3529_07c0, // uncached PIF RAM
        0x240a_ffff,
        0x8d2a_0000, // lw t2, 0(t1)
        0x240b_ffff,
        0x8d2b_0020, // lw t3, $20(t1)
        0x8d2c_0024, // lw t4, $24(t1), the seeds
    ];
    let image = CartridgeImage::from_bytes(production_ipl3_rom(&words)).unwrap();
    let mut machine = Machine::start_cartridge_ipl3(image).unwrap();
    let report = machine.run(RunRequest {
        stop_at: Some(VirtualAddress(0xffff_ffff_8000_2400 + 4 * 8)),
        event_at: None,
        instruction_budget: 2_000_000,
    });
    assert_eq!(
        report.exit,
        ExecutionExit::UnsupportedAddress {
            address: VirtualAddress(0xffff_ffff_bfc0_07e4),
            access: pinch64_core::Access::Load,
        }
    );
    let cpu = machine.observe_cpu();
    assert_eq!((cpu.register(10), cpu.register(11)), (Some(0), Some(0)));
}

#[test]
fn production_ipl3_charges_settled_pif_word_read_time() {
    // The settled LW controls in Accu64's PIF read history bracket about
    // 1,000 Count. Use 2,000 CPU ticks for the nominal warmed LW.
    const READ_TICKS: u64 = 2_000;
    const TAG: u32 = 0x1234_5678;
    let mut words = vec![
        0x0000_000d,
        0x3c08_a480, // SI
        0x3c09_bfc0,
        0x3529_07c0, // uncached PIF RAM
        0x340a_2500, // source frame
        0xad0a_0000,
        0xad09_0010, // WR64B
        0x8d0b_0018, // wait for the upload
        0x316b_0001,
        0x1560_fffd,
        0,
        0xad00_0018, // ACK
        0x340c_0bb8, // 3,000 iterations at three CPU ticks each
        0x258c_ffff, // addiu t4,t4,-1
        0x1580_fffe, // bnez t4, countdown
        0,
    ];
    let pc = |n: usize| VirtualAddress(0xffff_ffff_8000_2400 + 4 * n as u64);
    words.resize(words.len().next_multiple_of(8), 0);
    words.extend([
        0x8d10_0018, // lw s0, SI_STATUS also warms the instruction line
        0x4011_4800, // mfc0 s1, Count
        0,           // Count stamps include exactly two extra CPU ticks
    ]);
    let load = pc(words.len());
    words.push(0x8d32_0004); // lw s2, 4(t1)
    let loaded = pc(words.len());
    words.push(0x4013_4800); // mfc0 s3, Count
    let counted = pc(words.len());
    words.extend([
        0x0271_9823, // subu s3,s3,s1
        0x8d14_0018, // lw s4, SI_STATUS
    ]);
    let end = pc(words.len());
    words.resize(0x104 / 4, 0);
    words.push(TAG);
    words.resize(0x140 / 4, 0);

    let image = CartridgeImage::from_bytes(production_ipl3_rom(&words)).unwrap();
    let mut machine = Machine::start_cartridge_ipl3(image).unwrap();
    let run_to = |machine: &mut Machine, pc| {
        let report = machine.run(RunRequest {
            stop_at: Some(pc),
            event_at: None,
            instruction_budget: 2_000_000,
        });
        assert_eq!(report.exit, ExecutionExit::ReachedPc, "{report:?}");
        report.retired
    };
    run_to(&mut machine, load);
    let before = machine.observe_cpu();
    assert_eq!(before.register(16), Some(0)); // SI idle and IRQ clear
    let issued = before.time.ticks();
    assert_eq!(run_to(&mut machine, loaded), 1);
    assert_eq!(machine.observe_cpu().time.ticks(), issued + 1);
    assert_eq!(machine.observe_cpu().register(18), Some(u64::from(TAG)));

    let at = GuestTime::from_ticks(issued + READ_TICKS / 2);
    let stall = machine.run(RunRequest {
        stop_at: None,
        event_at: Some(at),
        instruction_budget: 1,
    });
    assert_eq!(stall.exit, ExecutionExit::EventDue { at });
    assert_eq!(stall.retired, 0);
    assert_eq!(machine.observe_cpu().pc, loaded);

    let mut restored = Machine::new(VirtualAddress(0));
    restored.restore(&machine.snapshot());
    for current in [&mut machine, &mut restored] {
        assert_eq!(run_to(current, counted), 1);
        assert_eq!(current.observe_cpu().time.ticks(), issued + READ_TICKS + 1);
        run_to(current, end);
        let cpu = current.observe_cpu();
        assert_eq!(cpu.register(19), Some(1_001)); // 1,000 Count for LW, 1 for the stamps' gap
        assert_eq!(cpu.register(20), before.register(16));
    }
    assert_eq!(machine.state_digest(), restored.state_digest());
}

#[test]
fn direct_pif_load_waits_for_the_controller_reply_without_publishing_dma_early() {
    use pinch64_core::ControllerState;

    let mut words = vec![
        0x0000_000d,
        0x3c08_a480, // SI
        0x3c09_bfc0,
        0x3529_07c0, // uncached PIF RAM
        0x340a_2500,
        0xad0a_0000,
        0xad09_0010, // WR64B
        0x8d0b_0018, // wait for the upload
        0x316b_0001,
        0x1560_fffd,
        0,
        0xad00_0018, // ACK
        0x340a_2600,
        0xad0a_0000,
        0xad09_0004, // RD64B
        0x9530_0004, // lhu s0,4(t1): buttons, without checking SI_STATUS
    ];
    let pc = |n: usize| VirtualAddress(0xffff_ffff_8000_2400 + 4 * n as u64);
    let loaded = pc(words.len());
    words.extend([
        0x8d11_0018, // SI_STATUS
        0x8132_0006, // lb s2,6(t1): signed X
        0x8133_0007, // lb s3,7(t1): signed Y
        0xad00_0018, // ACK
        0x8d14_0018,
    ]);
    let end = pc(words.len());
    words.resize(0x100 / 4, 0);
    words.extend([0xff01_0401, 0xdead_beef, 0xfe00_0000]);
    words.resize(0x13c / 4, 0);
    words.push(1);
    words.resize(0x240 / 4, 0xa5a5_a5a5);
    let image = CartridgeImage::from_bytes(production_ipl3_rom(&words)).unwrap();
    let mut machine = Machine::start_cartridge_ipl3(image).unwrap();
    assert!(machine.set_controller(ControllerState {
        buttons: 0x8511,
        x: -7,
        y: 34,
    }));
    let run_to = |machine: &mut Machine, pc| {
        let report = machine.run(RunRequest {
            stop_at: Some(pc),
            event_at: None,
            instruction_budget: 2_000_000,
        });
        assert_eq!(report.exit, ExecutionExit::ReachedPc, "{report:?}");
    };
    run_to(&mut machine, loaded);
    let sample = machine.last_controller_sample().unwrap();
    assert_eq!(machine.observe_cpu().register(16), Some(0x8511));
    let reply = PhysicalAddress(0x2604);
    assert_eq!(machine.observe_bytes(reply, 4), Some(&[0xa5; 4][..]));

    // An event inside the controller service must still be observable.
    let at = GuestTime::from_ticks(sample.ticks() + 1_000);
    let wait = machine.run(RunRequest {
        stop_at: None,
        event_at: Some(at),
        instruction_budget: 1,
    });
    assert_eq!(wait.exit, ExecutionExit::EventDue { at });
    assert_eq!(wait.retired, 0);
    assert_eq!(machine.observe_cpu().pc, loaded);
    assert_eq!(machine.observe_bytes(reply, 4), Some(&[0xa5; 4][..]));

    // The load has retired with a stall debt. The DMA and its interrupt
    // still advance at normal device deadlines, including after restore.
    let mut replay = Machine::new(VirtualAddress(0));
    replay.restore(&machine.snapshot());
    for current in [&mut machine, &mut replay] {
        assert!(current.set_controller(ControllerState::default()));
        run_to(current, end);
        let cpu = current.observe_cpu();
        assert_eq!(cpu.register(17), Some(0x1000));
        assert_eq!(cpu.register(18), Some((-7i64) as u64));
        assert_eq!(cpu.register(19), Some(34));
        assert_eq!(cpu.register(20), Some(0));
        assert_eq!(current.last_controller_sample(), Some(sample));
        assert_eq!(
            current.observe_bytes(reply, 4),
            Some(&[0x85, 0x11, 0xf9, 34][..])
        );
    }
    assert_eq!(machine.state_digest(), replay.state_digest());
}

fn eeprom_write_and_direct_load(save_code: u8) -> (CartridgeImage, VirtualAddress, VirtualAddress) {
    // Joybus WRITE block 0. Its response byte at PIF offset 16 is
    // initially 0xff. The first accepted write should return zero.
    let mut words = vec![
        0x0000_000d,
        0x3c08_a480, // SI
        0x3c09_bfc0,
        0x3529_07c0, // uncached PIF RAM
        0x340a_2500,
        0xad0a_0000,
        0xad09_0010, // WR64B
        0x8d0b_0018,
        0x316b_0001,
        0x1560_fffd, // wait for upload
        0,
        0xad00_0018, // ACK
        0x340a_2600,
        0xad0a_0000,
        0xad09_0004, // RD64B
        0x9130_0010, // lbu s0,16(t1) without polling SI_STATUS
    ];
    let pc = |n: usize| VirtualAddress(0xffff_ffff_8000_2400 + 4 * n as u64);
    let loaded = pc(words.len());
    words.extend([0x8d11_0018, 0xad00_0018, 0x8d12_0018]); // status, ACK, status
    let done = pc(words.len());
    words.extend([0x1000_ffff, 0]); // wait for programming
    words.resize(0x100 / 4, 0);
    words.extend([0, 0x0a01_0500, 0x1234_5678, 0x9abc_def0, 0xfffe_0000]);
    words.resize(0x13c / 4, 0);
    words.push(1);
    words.resize(0x240 / 4, 0xa5a5_a5a5);
    let mut rom = production_ipl3_rom(&words);
    rom[0x3c..0x40].copy_from_slice(&[b'E', b'D', b'E', save_code]);
    (CartridgeImage::from_bytes(rom).unwrap(), loaded, done)
}

#[test]
fn direct_pif_load_waits_for_eeprom_reply_but_not_for_programming() {
    let (image, loaded, done) = eeprom_write_and_direct_load(0x10);
    let mut machine = Machine::start_cartridge_ipl3(image).unwrap();
    let run = |machine: &mut Machine, stop_at, event_at| {
        machine.run(RunRequest {
            stop_at,
            event_at,
            instruction_budget: 2_000_000,
        })
    };
    let report = run(&mut machine, Some(loaded), None);
    assert_eq!(report.exit, ExecutionExit::ReachedPc, "{report:?}");
    assert_eq!(machine.observe_cpu().register(16), Some(0));
    let start = machine.observe_cpu().time.ticks();
    let at = GuestTime::from_ticks(start + 1_000);
    let stalled = run(&mut machine, None, Some(at));
    assert_eq!(stalled.exit, ExecutionExit::EventDue { at });
    assert_eq!(stalled.retired, 0);
    let reply = PhysicalAddress(0x2610);
    assert_eq!(machine.observe_bytes(reply, 4), Some(&[0xa5; 4][..]));

    let mut restored = Machine::new(VirtualAddress(0));
    restored.restore(&machine.snapshot());
    for current in [&mut machine, &mut restored] {
        assert_eq!(
            run(current, Some(done), None).exit,
            ExecutionExit::ReachedPc
        );
        assert_eq!(current.observe_cpu().register(17), Some(0x1000));
        assert_eq!(current.observe_cpu().register(18), Some(0));
        assert_eq!(current.observe_bytes(reply, 4), Some(&[0, 0xfe, 0, 0][..]));
        assert!(current.cartridge_save_busy());
        assert_eq!(current.cartridge_eeprom().unwrap()[..8], [0xff; 8]);
        let at = GuestTime::from_ticks(start + 600_000);
        assert_eq!(
            run(current, None, Some(at)).exit,
            ExecutionExit::EventDue { at }
        );
        assert!(!current.cartridge_save_busy());
        assert_eq!(
            current.cartridge_eeprom().unwrap()[..8],
            0x1234_5678_9abc_def0u64.to_be_bytes()
        );
    }
    assert_eq!(machine.state_digest(), restored.state_digest());
}

#[test]
fn a_buffered_write_survives_a_checkpoint_before_the_si_reply() {
    let (image, loaded, done) = eeprom_write_and_direct_load(0x20);
    let image = std::sync::Arc::new(image);
    let boot =
        |mode| Machine::start_shared_cartridge_ipl3(image.clone(), None, None, mode).unwrap();
    let timed = boot(EepromMode::Timed);
    let mut buffered = boot(EepromMode::Buffered);
    assert_ne!(timed.state_digest(), buffered.state_digest());
    let run_to = |machine: &mut Machine, pc| {
        let report = machine.run(RunRequest {
            stop_at: Some(pc),
            event_at: None,
            instruction_budget: 2_000_000,
        });
        assert_eq!(report.exit, ExecutionExit::ReachedPc, "{report:?}");
    };
    run_to(&mut buffered, loaded);
    assert_eq!(buffered.observe_cpu().register(16), Some(0));
    assert!(buffered.cartridge_save_busy());
    assert_eq!(
        buffered.observe_bytes(PhysicalAddress(0x2610), 4),
        Some(&[0xa5; 4][..])
    );
    assert_eq!(buffered.cartridge_eeprom_bytes().unwrap(), &[0xff; 2048]);
    let bytes = buffered.snapshot().to_bytes();
    assert_eq!(
        Snapshot::from_bytes(&bytes, &timed).err(),
        Some(SnapshotError::Incompatible)
    );
    let mut restored = boot(EepromMode::Buffered);
    restored.restore_owned(Snapshot::from_bytes(&bytes, &restored).unwrap());
    assert_eq!(restored.state_digest(), buffered.state_digest());
    let mut expected = [0xff; 2048];
    expected[..8].copy_from_slice(&0x1234_5678_9abc_def0u64.to_be_bytes());
    for current in [&mut buffered, &mut restored] {
        run_to(current, done);
        assert_eq!(current.observe_cpu().register(17), Some(0x1000));
        assert_eq!(
            current.observe_bytes(PhysicalAddress(0x2610), 4),
            Some(&[0, 0xfe, 0, 0][..])
        );
        assert!(!current.cartridge_save_busy());
        assert_eq!(current.cartridge_eeprom_bytes().unwrap(), &expected);
    }
    assert_eq!(restored.state_digest(), buffered.state_digest());
}
