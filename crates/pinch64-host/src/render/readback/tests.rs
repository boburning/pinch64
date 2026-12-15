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
    for (reg, value) in VI_REGISTERS.into_iter().zip(regs) {
        rdp.set_vi_register(reg, value).unwrap();
    }
    readback.scan(rdp, regs, memory).unwrap()
}

#[test]
fn compare_both_neighbors_and_decline_uncertain_sources() {
    let mut regs = registers();
    // Include column 320 of row 2 even when stride carries it to the next row.
    assert_eq!(source_bytes(regs), Some(FB..FB + 1922));
    for control in [0x200, 0x201, 2, 0x103, 0x206, 0x213, 0x342, 0x1_0303] {
        regs[0] = control;
        assert_eq!(source_bytes(regs), None, "control {control:#x}");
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
        assert_eq!(source_bytes(invalid), None);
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
    assert_eq!(source_bytes(regs), Some(FB..FB + 4 * (16 * 400 + 641)));
    regs[1] += 2;
    assert_eq!(source_bytes(regs), None);
    regs[1] = FB as u32;
    regs[2] = 4095;
    regs[10] = 44 << 16 | 1023;
    assert_eq!(source_bytes(regs), None);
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
    memory[offset..offset + 2].copy_from_slice(&red);
    let mut mapping = rdp.rdram().unwrap();
    mapping.write(offset, &red).unwrap();
    mapping.finish().unwrap();
    let changed = field(&mut rdp, &mut readback, regs, &memory);
    assert_eq!(changed.pixel(631, 6)[0], 62);
    assert_eq!(changed.pixel(630, 6)[0], 0);
    assert_eq!(readback.repeats, 2);
    assert!(changed == field(&mut rdp, &mut readback, regs, &memory));
    assert_eq!(readback.repeats, 3);
    // Shift by 1/8 texel. Both the compared range and its bytes are
    // unchanged, but the lower right weight is now 1/2 * 5/8.
    let before = source_bytes(regs);
    regs[12] |= 128 << 16;
    assert_eq!(source_bytes(regs), before);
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

#[test]
fn changed_settings_draws_and_rebuild_break_the_chain() {
    use super::super::Renderer;
    use pinch64_core::RdpCapture;

    let mut renderer = Renderer::new().unwrap();
    let memory = vec![0; RDRAM_BASE_BYTES];
    let mut regs = registers();
    let show = |renderer: &mut Renderer, regs| {
        field(&mut renderer.rdp, &mut renderer.readback, regs, &memory)
    };
    let first = show(&mut renderer, regs);
    // The hidden plane cannot affect a scanout with full coverage forced.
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

    renderer
        .enqueue_capture(&RdpCapture {
            commands: vec![Box::from([0x3700_0000, 0xf801_f801])],
            submission_boundaries: vec![],
            incomplete: false,
        })
        .unwrap();
    // Neither the command field nor the first clean field can repeat.
    for repeats in [2, 2, 3] {
        assert!(show(&mut renderer, regs) == pal);
        assert_eq!(renderer.readback.repeats, repeats);
    }
    regs[1] = RDRAM_BASE_BYTES as u32 - 4;
    for _ in 0..2 {
        show(&mut renderer, regs);
    }
    assert_eq!(renderer.readback.repeats, 3);
    renderer.rdp = renderer.rdp.rebuild().unwrap();
    assert_eq!(
        renderer.rdp.repeat_scanout(),
        Err(RdpError::InvalidArgument)
    );
}
