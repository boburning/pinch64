// SPDX-License-Identifier: GPL-3.0-or-later

use super::super::VI_REGISTERS;
use super::*;
use pinch64_rdp::{Continuation, RDRAM_BASE_BYTES};

const FB: usize = 0x10_0000;
const OTHER: usize = 0x20_0000;

// Four active NTSC rows starting at output row 3, two samples per
// source texel in each direction. No coverage AA, divot or gamma noise.
fn registers() -> [u32; 14] {
    [
        0x3202,
        FB as u32,
        320,
        2,
        36,
        0x03e5_2239,
        525,
        3093,
        0x0c15_0c15,
        108 << 16 | 748,
        40 << 16 | 48,
        0x000e_0204,
        512,
        512,
    ]
}

fn field(rdp: &mut Rdp, readback: &mut Readback, regs: [u32; 14], memory: &[u8]) -> Scanout {
    field_after_writes(rdp, readback, regs, memory, memory)
}

fn field_after_writes(
    rdp: &mut Rdp,
    readback: &mut Readback,
    regs: [u32; 14],
    before: &[u8],
    after: &[u8],
) -> Scanout {
    let repeat = readback.matches(regs, rdp.scale().factor(), before, after);
    for (reg, value) in VI_REGISTERS.into_iter().zip(regs) {
        rdp.set_vi_register(reg, value).unwrap();
    }
    readback.scan(rdp, regs, repeat).unwrap()
}

#[test]
fn compare_both_neighbors_and_decline_uncertain_sources() {
    let mut regs = registers();
    // Include column 320 of row 2 even when stride carries it to the next row.
    assert_eq!(source_bytes(regs, 1), Some(FB..FB + 1922));
    for control in [0x200, 0x201, 2, 0x103, 0x206, 0x213, 0x342, 0x1_0303] {
        regs[0] = control;
        assert_eq!(source_bytes(regs, 1), None, "control {control:#x}");
    }
    for (index, value) in [
        (1, 0),
        (1, 1),
        (2, 0),
        (6, 551), // PAL offsets now clip both starts
        (9, 107 << 16 | 748),
        (9, 108 << 16 | 108),
        (10, 32 << 16 | 48),
        (10, 40 << 16 | 41),
        (10, 40 << 16 | 38),
    ] {
        let mut invalid = registers();
        invalid[index] = value;
        assert_eq!(source_bytes(invalid, 1), None);
    }

    // PAL, RGBA8888 with gamma, nonzero initial fractions and a distinct pitch.
    regs[0] = 0x30b;
    regs[2] = 400;
    regs[6] = 625;
    regs[9] = 128 << 16 | 768;
    regs[10] = 44 << 16 | 52;
    regs[12] = 1023 << 16 | 1024;
    regs[13] = 4095 << 16 | 4095;
    // X up to 639 + 1023/1024, Y up to 15 + 1020/1024, plus neighbors.
    assert_eq!(source_bytes(regs, 1), Some(FB..FB + 4 * (16 * 400 + 641)));
    regs[1] += 2;
    assert_eq!(source_bytes(regs, 1), None);
    regs[1] = FB as u32;
    regs[2] = 4095;
    regs[10] = 44 << 16 | 1023;
    assert_eq!(source_bytes(regs, 1), None);
}

#[test]
fn alternating_buffers_compare_the_previous_view_with_the_next() {
    let mut regs = registers();
    regs[1] = 64;
    let readback = Readback {
        previous: Some(regs),
        ..Readback::default()
    };
    let mut before = vec![0; 8192];
    before[80] = 0xf8;
    let mut after = vec![0; 8192];
    regs[1] = 4096;
    // Both buffers now hold zero. The previous *picture* was red.
    assert!(!readback.matches(regs, 1, &before, &after));
    // The guest could overwrite the original source and put the same
    // picture in the next buffer in one interval.
    after[4112] = 0xf8;
    assert!(readback.matches(regs, 1, &before, &after));
    assert!(!readback.matches(regs, 1, &before, &after[..6000]));
    // Above native scale each address keeps its own scaled samples, so the
    // same native bytes at another origin do not prove the same picture.
    assert!(!readback.matches(regs, 2, &before, &after));
    regs[1] = 64;
    assert!(readback.matches(regs, 2, &before, &before));
}

/// At 2x the scanout can sample native rows past the native footprint.
/// With a Y step near 4, the last active row at 2x reads native rows 13
/// and 14, past the end of the native comparison.
#[test]
fn double_scale_compares_the_rows_the_scaled_fetch_reaches() {
    let mut regs = registers();
    regs[13] = 4095;
    let native = source_bytes(regs, 1).unwrap();
    let double = source_bytes(regs, 2).unwrap();
    let pixel = |row: usize, column: usize| FB + 2 * (320 * row + column);
    assert!(native.end <= pixel(14, 10));
    assert!(double.start == FB && double.end > pixel(15, 320));
    let readback = Readback {
        previous: Some(regs),
        ..Readback::default()
    };
    let before = vec![0; RDRAM_BASE_BYTES];
    let mut after = before.clone();
    after[pixel(14, 10)] = 0xf8;
    assert!(readback.matches(regs, 1, &before, &after));
    assert!(!readback.matches(regs, 2, &before, &after));

    // The renderer confirms it: that write changes the picture at 2x only.
    use pinch64_rdp::{RdpDevice, RenderScale};
    for (scale, changes) in [(RenderScale::Native, false), (RenderScale::Double, true)] {
        let mut rdp = Rdp::scaled(RDRAM_BASE_BYTES, &RdpDevice::Own, scale).unwrap();
        let first = field(&mut rdp, &mut Readback::default(), regs, &before);
        let mut map = rdp.rdram().unwrap();
        map.write(pixel(14, 10), &0xf801u16.to_be_bytes()).unwrap();
        map.finish().unwrap();
        assert_eq!(rdp.scanout().unwrap() != first, changes, "{scale:?}");
    }
}

#[test]
fn changed_interpolation_neighbor_requires_fresh_pixels() {
    let mut rdp = Rdp::new(RDRAM_BASE_BYTES).unwrap();
    eprintln!("Readback device: {:?}", rdp.device());
    assert_eq!(rdp.repeat_scanout(), Err(RdpError::InvalidArgument));
    let mut readback = Readback::default();
    let mut memory = vec![0; RDRAM_BASE_BYTES];
    let mut regs = registers();
    let first = field(&mut rdp, &mut readback, regs, &memory);
    assert_eq!((first.width, first.height), (640, 240));
    assert_eq!(first.pixel(631, 6)[0], 0);
    // A different origin can present identical source bytes. The old
    // owned image can be moved or modified immediately after delivery.
    regs[1] = OTHER as u32;
    let mut duplicate = field(&mut rdp, &mut readback, regs, &memory);
    assert!(first == duplicate);
    duplicate.rgba.fill([0xff; 4]);
    assert!(first == field(&mut rdp, &mut readback, regs, &memory));
    // (631, 3) within the window maps to (315.5, 1.5). The lower
    // right neighbor alone supplies a quarter of full five-bit red.
    let offset = OTHER + (2 * 320 + 316) * 2;
    let red = 0xf801u16.to_be_bytes();
    let before = memory.clone();
    memory[offset..offset + 2].copy_from_slice(&red);
    let mut mapping = rdp.rdram().unwrap();
    mapping.write(offset, &red).unwrap();
    mapping.finish().unwrap();
    let changed = field_after_writes(&mut rdp, &mut readback, regs, &before, &memory);
    assert_eq!(changed.pixel(631, 6)[0], 62);
    assert_eq!(changed.pixel(630, 6)[0], 0);
    assert_eq!(readback.repeats, 2);
    assert!(changed == field(&mut rdp, &mut readback, regs, &memory));
    assert_eq!(readback.repeats, 3);
    // Shift by 1/8 texel. Both the compared range and its bytes are
    // unchanged, but the lower right weight is now 1/2 * 5/8.
    let before = source_bytes(regs, 1);
    regs[12] |= 128 << 16;
    assert_eq!(source_bytes(regs, 1), before);
    let shifted = field(&mut rdp, &mut readback, regs, &memory);
    assert_eq!(shifted.pixel(631, 6)[0], 78);
    assert_eq!(readback.repeats, 3);
}

#[test]
fn repeated_fields_preserve_noise_phase_and_blank_transitions() {
    fn sequence(force_fresh: bool) -> (Vec<Scanout>, u32) {
        let mut rdp = Rdp::new(RDRAM_BASE_BYTES).unwrap();
        let mut readback = Readback::default();
        let memory = vec![0; RDRAM_BASE_BYTES];
        let mut regs = registers();
        let mut frames = Vec::new();
        let mut clock = u32::MAX - 1;
        rdp.set_continuation(Continuation::from_words([37, clock, 0]))
            .unwrap();
        for mode in [
            0x3202, 0x3202, 0x3202, 0x3206, 0x3206, 0x3200, 0x3200, 0x3202, 0x3202,
        ] {
            if force_fresh {
                readback = Readback::default();
            }
            regs[0] = mode;
            frames.push(field(&mut rdp, &mut readback, regs, &memory));
            clock = clock.wrapping_add(1);
            assert_eq!(
                rdp.continuation().unwrap().to_words(),
                [37, clock, u32::from(mode == 0x3200)]
            );
        }
        (frames, readback.repeats)
    }

    let (expected, _) = sequence(true);
    assert!(expected[3].rgba != expected[4].rgba);
    let (actual, repeats) = sequence(false);
    assert!(actual == expected);
    assert_eq!(repeats, 3);
}

/// At 2x, repeated fields after a draw must show the same scaled image as
/// fresh scanouts.
#[test]
fn double_scale_repeats_match_fresh_scanouts_after_a_draw() {
    use pinch64_rdp::{RdpDevice, RenderScale};

    fn sequence(force_fresh: bool) -> (Vec<Scanout>, u32) {
        let mut rdp = Rdp::scaled(RDRAM_BASE_BYTES, &RdpDevice::Own, RenderScale::Double).unwrap();
        let mut readback = Readback::default();
        // A 1-cycle red primitive rectangle over rows 0-7 and columns 11-19.
        for words in [
            [0x2700_0000, 0],           // SyncPipe
            [0x3f10_013f, FB as u32],   // 16-bit color image, 320 wide
            [0x2d00_0000, 0x0050_03c0], // scissor 320x240
            [0x3cff_ffff, 0xfffd_f6fb], // primitive color and alpha
            [0x2f00_0000, 0],           // 1-cycle
            [0x3a00_0000, 0xff00_00ff], // red
            [0x3605_0020, 0x0002_a000], // (10.5, 0) to (20, 8)
            [0x2900_0000, 0],           // SyncFull
        ] {
            rdp.command(&words).unwrap();
        }
        readback.submitted();
        let memory = vec![0; RDRAM_BASE_BYTES];
        let mut frames = Vec::new();
        for _ in 0..4 {
            if force_fresh {
                readback = Readback::default();
            }
            frames.push(field(&mut rdp, &mut readback, registers(), &memory));
        }
        (frames, readback.repeats)
    }

    let (expected, _) = sequence(true);
    let frame = &expected[0];
    assert_eq!((frame.width, frame.height), (1280, 480));
    // Four output pixels per source column. The red drawing reaches the
    // scaled scanout from column 11.
    assert_eq!(frame.pixel(4 * 10, 8)[0], 0);
    assert_eq!(frame.pixel(4 * 11 + 1, 8)[0], 248);
    let (actual, repeats) = sequence(false);
    assert!(actual == expected);
    // The field after the draw and the next one scan out fresh.
    assert_eq!(repeats, 2);
}

#[test]
fn coverage_mode_wrap_and_rebuild() {
    use super::super::Renderer;

    let mut renderer = Renderer::new().unwrap();
    let mut memory = vec![0; RDRAM_BASE_BYTES];
    let mut regs = registers();
    // A red pixel (coverage high bit set) next to black. Changing the
    // low two coverage bits from 0 to 3 must not affect this contrast.
    memory[FB + 8..FB + 10].copy_from_slice(&0xf801u16.to_be_bytes());
    let mut map = renderer.rdp.rdram().unwrap();
    map.write(FB, &memory[FB..FB + 16]).unwrap();
    map.finish().unwrap();
    renderer.rdp.write_hidden_rdram(FB / 2, &[0; 320]).unwrap();
    let show = |renderer: &mut Renderer, regs| {
        field(&mut renderer.rdp, &mut renderer.readback, regs, &memory)
    };
    let first = show(&mut renderer, regs);
    assert_eq!(first.pixel(8, 3)[0], 248);
    assert_eq!(first.pixel(9, 3)[0], 124);
    renderer.rdp.write_hidden_rdram(FB / 2, &[3; 320]).unwrap();
    assert!(show(&mut renderer, regs) == first);
    assert_eq!(renderer.readback.repeats, 1);
    assert!(renderer.rdp.scanout().unwrap() == first);

    regs[0] = 0x303;
    regs[6] = 625;
    regs[9] = 128 << 16 | 768;
    regs[10] = 44 << 16 | 52;
    let pal = show(&mut renderer, regs);
    assert_eq!((pal.width, pal.height), (640, 288));
    assert_eq!(renderer.readback.repeats, 1);
    assert!(show(&mut renderer, regs) == pal);
    assert_eq!(renderer.readback.repeats, 2);

    regs[1] = RDRAM_BASE_BYTES as u32 - 4;
    for _ in 0..2 {
        show(&mut renderer, regs);
    }
    assert_eq!(renderer.readback.repeats, 2);
    renderer.rdp = renderer.rdp.rebuild().unwrap();
    assert_eq!(
        renderer.rdp.repeat_scanout(),
        Err(RdpError::InvalidArgument)
    );
}

#[test]
fn cpu_writes_and_rdp_submissions_break_the_chain() {
    cpu_writes_and_rdp_submissions_break_the_chain_at(pinch64_rdp::RenderScale::Native);
}

#[test]
fn cpu_writes_and_rdp_submissions_break_the_chain_at_double_scale() {
    cpu_writes_and_rdp_submissions_break_the_chain_at(pinch64_rdp::RenderScale::Double);
}

fn cpu_writes_and_rdp_submissions_break_the_chain_at(scale: pinch64_rdp::RenderScale) {
    use super::super::Renderer;
    use pinch64_core::{
        CartridgeImage, ExecutionExit, Machine, PhysicalAddress, RdpOutput, RunRequest,
        VirtualAddress,
    };

    // Set up a progressive display, then change one visible pixel via KSEG1.
    let mut words = vec![0x3c08_a440u32]; // VI
    for (index, value) in registers().into_iter().enumerate() {
        words.extend([
            0x3c09_0000 | (value >> 16),
            0x3529_0000 | (value & 0xffff),
            0xad09_0000 | (4 * index as u32),
        ]);
    }
    words.extend([0x3c08_a010, 0xa500_0008, 0x3409_f801]); // black
    let change = 0xffff_ffff_8000_0400 + 4 * words.len() as u64;
    words.push(0xa509_0008); // red
    // Draw green to another buffer without changing the displayed source.
    words.extend([
        0x3c08_a410,
        0x3409_0600,
        0xad09_0000,
        0x3409_0628,
        0xad09_0004,
    ]);
    words.resize((0x600 - 0x400) / 4, 0);
    words.extend([
        0x3f10_001f,
        OTHER as u32,
        0x2d00_0000,
        0x0008_0080,
        0x2f30_0000,
        0,
        0x3700_0000,
        0x07c1_07c1,
        0x3607_c07c,
        0,
    ]);
    let mut rom =
        include_bytes!("../../../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64")
            .to_vec();
    rom[0x10..0x14].copy_from_slice(&(4 * words.len() as u32).to_be_bytes());
    rom.extend(words.into_iter().flat_map(u32::to_be_bytes));
    let mut machine =
        Machine::start_cartridge_ipl3(CartridgeImage::from_bytes(rom).unwrap()).unwrap();
    assert!(machine.set_rdp_output(RdpOutput::Host));
    let mut renderer = Renderer::scaled(pinch64_rdp::RdpDevice::Own, false, scale).unwrap();
    let run = |machine: &mut Machine, stop_at| {
        machine
            .run(RunRequest {
                stop_at,
                event_at: None,
                instruction_budget: 2_000_000,
            })
            .exit
    };
    let show = |renderer: &mut Renderer, machine: &mut Machine, red: u8, repeats| {
        renderer.scan_out(machine, true).unwrap();
        let factor = scale.factor();
        let frame = renderer.take_frame().unwrap();
        // Every output pixel the red source pixel covers at this scale.
        for (dx, dy) in [(0, 0), (factor - 1, factor - 1)] {
            assert_eq!(frame.pixel(8 * factor + dx, 3 * factor + dy)[0], red);
        }
        assert_eq!(renderer.readback.repeats, repeats);
    };

    for (pc, red, hits) in [(change, 0, 0), (change + 4, 248, 1)] {
        assert_eq!(
            run(&mut machine, Some(VirtualAddress(pc))),
            ExecutionExit::ReachedPc
        );
        show(&mut renderer, &mut machine, red, hits);
        show(&mut renderer, &mut machine, red, hits + 1);
    }
    assert_eq!(run(&mut machine, None), ExecutionExit::RdpOutputPending);
    let progress = renderer.complete(&mut machine, None).unwrap();
    assert_eq!(progress.retired, 0);
    assert_eq!(
        machine.observe_word(PhysicalAddress(OTHER as u32)),
        Some(0x07c1_07c1)
    );
    // Neither the command field nor the first clean field can repeat.
    for hits in [2, 2, 3] {
        show(&mut renderer, &mut machine, 248, hits);
    }
}

#[test]
fn repeated_scanout_preserves_the_native_dump() {
    use std::{env, fs, process};

    const CHILD: &str = "PINCH64_TEST_REPEAT_DUMP";
    const DUMP: &str = "fields.rdp";
    if env::var_os(CHILD).is_some() {
        assert_eq!(env::var("PARALLEL_RDP_DUMP_PATH").as_deref(), Ok(DUMP));
        const FIRST: u32 = 0x1234_5678;
        const FINAL: u32 = 0xcdef_9876;
        let record = |reuse: bool| {
            let mut rdp = Rdp::new(RDRAM_BASE_BYTES).unwrap();
            let mut memory = vec![0; RDRAM_BASE_BYTES];
            let mut readback = Readback::default();
            let regs = registers();
            // Neither write is in the displayed region. The command-list
            // flush and the final scanout must still record them.
            let write = |rdp: &mut Rdp, bytes: &mut [u8], word: u32| {
                bytes[OTHER..OTHER + 4].copy_from_slice(&word.to_be_bytes());
                let mut map = rdp.rdram().unwrap();
                map.write(OTHER, &word.to_be_bytes()).unwrap();
                map.finish().unwrap();
            };
            write(&mut rdp, &mut memory, FIRST);
            readback.submitted();
            rdp.command(&[0x3700_0000, 0xf801_f801]).unwrap();
            field(&mut rdp, &mut readback, regs, &memory);
            field(&mut rdp, &mut readback, regs, &memory);
            let before = memory.clone();
            write(&mut rdp, &mut memory, FINAL);
            if !reuse {
                readback = Readback::default();
            }
            field_after_writes(&mut rdp, &mut readback, regs, &before, &memory);
            assert_eq!(readback.repeats, u32::from(reuse));
            drop(rdp);
            fs::read(DUMP).unwrap()
        };
        let full = record(false);
        assert!(full.starts_with(b"RDPDUMP2"));
        // Pinned writer stores 4 KiB updates in native word order.
        let update = |word| [1u32, OTHER as u32, 4096, word].map(u32::to_ne_bytes);
        assert!(full[16..].starts_with(update(FIRST).as_flattened()));
        // DRAM flush, hidden flush, end frame and EOF follow the last page.
        let tail = &full[full.len() - (12 + 4096 + 16)..];
        assert!(tail.starts_with(update(FINAL).as_flattened()));
        assert!(tail.ends_with([7u32, 9, 4, 6].map(u32::to_ne_bytes).as_flattened()));
        // The repeat run must create its own recording, even if opening
        // the dump fails and the renderer continues without a writer.
        fs::remove_file(DUMP).unwrap();
        assert!(record(true) == full);
        return;
    }

    // The dump setting is process-wide. Keep it and the output isolated.
    let dir = env::temp_dir().join(format!("pinch64-dump-{}", process::id()));
    fs::create_dir(&dir).unwrap();
    let output = process::Command::new(env::current_exe().unwrap())
        .current_dir(&dir)
        .env(CHILD, "1")
        .env("PARALLEL_RDP_DUMP_PATH", DUMP)
        .args([
            "--exact",
            "render::readback::tests::repeated_scanout_preserves_the_native_dump",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    fs::remove_file(dir.join(DUMP)).unwrap();
    fs::remove_dir(dir).unwrap();
}
