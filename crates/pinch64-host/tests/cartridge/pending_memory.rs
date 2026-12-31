// SPDX-License-Identifier: GPL-3.0-or-later

//! Publication, host mapping and scale must preserve what each guest sees.
//! Exact and Fast have different clocks. Only compare pixels at like scales.
//! Commands follow N64brew rev. 5947 and the rdp triangle and texture fixtures.

use super::*;
use pinch64_core::Engine;
use pinch64_host::Renderer;
use pinch64_rdp::{RdpDevice, RenderScale};
use std::process::Command;

const Z: u32 = FB + 0x2000;
const WIDE: u32 = FB + 0x4000;
const COPY: u32 = FB + 0x6000;
const TAIL: u32 = 0x20_03f0;
const LOG: u32 = 0x7000;
const LIST: u32 = 0x3000;
const FIELDS: u32 = 3;

// 32x32. Clear Z through the color port. Depth is always 16 bits, even
// with a 32-bit color image. The two sloping edges meet at (x, 0).
fn draw(color: u32, fill: u32, x: u32) -> Vec<u32> {
    let image = if color == FB {
        0x3f10_001f
    } else {
        0x3f18_001f
    };
    #[rustfmt::skip]
    let commands = vec![
        0x2700_0000, 0,
        0x2d00_0000, 0x0008_0080,
        0x2f30_0000, 0,
        0x3f10_001f, Z,
        0x3700_0000, 0xfffc_fffc,
        0x3607_c07c, 0,
        0x2700_0000, 0,
        image, color,
        0x3700_0000, fill,
        0x3607_c07c, 0,
        0x2700_0000, 0,
        0x3e00_0000, Z,
        0x3cff_ffff, 0xfffd_f6fb, // primitive color
        0x2f00_00f0, 0x000f_0034, // compare and update primitive Z
        0x2e00_0000, 0x4000_0001,
        0x3a00_0000, !fill | 0xff,
        0x0800_0060, 0x0060_0000, // flat bottom at y=24
        x - 0xc_0000, 0,
        x, 0x8000,
        x, 0xffff_8000,
    ];
    commands
}

fn submit(code: &mut Vec<u32>, address: u32, words: usize) {
    code.extend([0x3c08_a410, 0x8d09_000c, 0x3129_0400, 0x1520_fffd, 0]); // wait START_VALID
    code.extend(store(0, address));
    code.extend(store(4, address + 4 * words as u32));
}

// The RSP issues two 16-byte transfers with a new draw between them.
// Preserve the read in DMEM for the CPU to log before the next field.
fn rsp(source: u32, dest: u32, list: u32, words: usize) -> Vec<u32> {
    let mut program = Vec::new();
    let write = |program: &mut Vec<u32>, reg: u32, value: u32| {
        program.extend([
            0x3c01_0000 | value >> 16,
            0x3421_0000 | value & 0xffff,
            0x4081_0000 | reg << 11,
        ]);
    };
    for (address, reg) in [(source, 2), (dest, 3)] {
        write(&mut program, 8, list);
        write(&mut program, 9, list + 4 * words as u32);
        write(&mut program, 0, 0);
        write(&mut program, 1, address);
        write(&mut program, reg, 15);
        program.extend([0x4006_3000, 0x14c0_fffe, 0]); // wait SP_DMA_BUSY
    }
    program.push(0x0000_000d);
    program
}

fn guest(mut seed: u32) -> Vec<u8> {
    let mut next = || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        seed
    };
    let mut code = Guest::default().video().code;
    code.extend(store(8, 32));
    code.extend(store(0x30, 0x33));
    code.extend(store(0x34, 0x88));
    code.extend(store(0x1c, 0xff)); // short synthetic lines to bound test cost
    code.extend([0x3c0a_a010, 0x3c0b_a000]); // t2 = FB, t3 = uncached RAM
    let mut lists = Vec::new();
    let mut add = |words: &[u32]| {
        let start = LIST + 4 * lists.len() as u32;
        lists.extend_from_slice(words);
        start
    };
    for field in 0..FIELDS {
        let log = LOG + field * 0x80;
        let fill = next() | 0x0001_0001;
        let x = (13 + next() % 7) << 16;
        let narrow = draw(FB, fill, x);
        let wide = draw(WIDE, next(), x);
        let a = add(&narrow);
        let b = add(&wide);
        // With output handed over at the preceding wrap, this store
        // needs the previous pixels published first, even on a full overwrite.
        let offset = (next() >> 16 & 15) * 4;
        code.extend([0x3c08_a010]);
        code.extend(store(offset, fill));
        code.extend([0x8d42_0000 | offset, 0xad62_0000 | log]);
        submit(&mut code, a, narrow.len());
        code.push(0x3c08_a010);
        // Straddle the start with consecutive words. Log both sides,
        // the last word and its neighbour, and the triangle's depth.
        code.extend(store(0xfffc, next()));
        code.extend(store(0, !fill));
        for (i, off) in [0xfffc, 0, 0x7fc, 0x800, 0x2420].into_iter().enumerate() {
            code.extend([0x8d42_0000 | off, 0xad62_0000 | (log + 4 + i as u32 * 4)]);
        }
        // A load must also force publication on its own. Until this
        // redraw publishes, the first word still holds !fill.
        submit(&mut code, a, narrow.len());
        code.extend([0x8d42_0000, 0xad62_0000 | (log + 56)]);

        // Force an uneven two-row load ending two bytes into a new
        // mirror page (#2622). Keep it at TMEM word 128 across copies.
        code.push(0x3c08_a020);
        for i in 0..5 {
            code.extend(store(0x3f0 + i * 4, next()));
        }
        let tail = [
            0x2700_0000,
            0,
            0x3d10_0004,
            TAIL,
            0x3510_0280,
            0,
            0x3400_0000,
            0x0000_8004,
            0x2600_0000,
            0,
        ];
        submit(&mut code, add(&tail), tail.len());
        code.push(0x3c08_a020);
        code.extend(store(0x3f0, next())); // overwrite a pending texture source

        let inside = (next() >> 16 & 31) * 8;
        let source = [WIDE - 16, WIDE - 8, WIDE + inside][field as usize];
        let dest = [Z + 2048, Z + 2040, Z + inside][field as usize];
        // Save both the RSP read and the CPU view of its destination.
        code.push(0x3c08_a400);
        for (i, word) in rsp(source, dest, b, wide.len()).into_iter().enumerate() {
            code.extend(store(0x1000 + 4 * i as u32, word));
        }
        code.extend([0x3c08_a408, 0xad00_0000, 0x3c08_a404]);
        code.extend(store(0x10, 5)); // clear halt and broke
        code.extend([0x8d09_0010, 0x3129_0001, 0x1120_fffd, 0, 0x3c08_a400]);
        for i in 0..4 {
            code.extend([
                0x8d02_0000 | (i * 4),
                0xad62_0000 | (log + 24 + i * 4),
                0x8d42_0000 | (dest - FB + i * 4),
                0xad62_0000 | (log + 40 + i * 4),
            ]);
        }
        // Load 16x16 from the just-drawn FB and copy into another image.
        submit(&mut code, a, narrow.len());
        #[rustfmt::skip]
        let copy = [
            0x2700_0000, 0, 0x3d10_001f, FB,
            0x3510_0800, 0, 0x3400_0000, 0x0003_c03c,
            0x2600_0000, 0, 0x3f10_001f, COPY,
            0x2f20_0000, 0, 0x2403_c03c, 0, 0, 0x1000_0400,
        ];
        submit(&mut code, add(&copy), copy.len());
        // Leave the copy pending through field start. Wait for the second
        // half of the field, then the first half of the next.
        code.push(0x3c08_a440);
        for branch in [0x1520_fffd, 0x1120_fffd] {
            code.extend([0x8d09_0010, 0x2d29_0100, branch, 0]);
        }
    }
    code.extend([0x1000_ffff, 0]);
    assert!(code.len() <= ((LIST - SEGMENT) / 4) as usize);
    code.resize(((LIST - SEGMENT) / 4) as usize, 0);
    code.extend(lists);
    let mut rom = COMPAT_IPL3.to_vec();
    rom[0x10..0x14].copy_from_slice(&(4 * code.len() as u32).to_be_bytes());
    rom.extend(code.into_iter().flat_map(u32::to_be_bytes));
    rom
}

fn run(
    seed: u32,
    engine: Engine,
    scale: RenderScale,
    imported: Option<bool>,
    defer: bool,
) -> String {
    let mut session = CartridgeSession::boot(guest(seed), None).unwrap();
    session.set_engine(engine);
    session.set_pending_pictures(defer);
    let renderer = Renderer::scaled(RdpDevice::Own, false, scale).unwrap();
    let device = renderer.rdp().device();
    if let Some(expected) = imported {
        assert_eq!(device.rdram_imported, expected);
    } else {
        // The ordinary check also runs on mirror-only and import-only
        // hardware. Report the automatic choice to CI's host-import gate.
        println!("automatic {device}");
        if device.profile.mirror_unavailable.is_some() {
            println!("import only");
        }
    }
    assert!(session.attach_renderer(renderer));
    let mut times = Vec::new();
    let mut pixels = Vec::new();
    for _ in 0..FIELDS {
        assert_eq!(
            session.run_field(ControllerState::default()),
            CartridgeField::Field
        );
        assert_eq!(session.engine(), engine);
        let machine = session.machine();
        times.push(machine.observe_cpu().time.ticks());
        assert_eq!(machine.rdp_output_sent(), defer);
        let frame = session.take_frame().unwrap();
        pixels.push((
            frame.width,
            frame.height,
            crc32fast::hash(frame.rgba.as_flattened()),
        ));
    }
    session.finish_drawing();
    assert!(session.halted().is_none());
    assert_ne!(pixels[1], pixels[2]);
    let machine = session.machine();
    let ram = machine.observe_bytes(PhysicalAddress(0), 4 << 20).unwrap();
    let mut hidden = vec![0; 2 << 20];
    assert!(machine.read_hidden_rdram_for_rdp(0, &mut hidden));
    let tmem = machine.rdp_state().unwrap().tmem;
    let loads = &ram[LOG as usize..(LOG + FIELDS * 0x80) as usize];
    for row in loads.as_chunks::<0x80>().0 {
        let word = |i| u32::from_be_bytes(row[i..i + 4].try_into().unwrap());
        assert_eq!(word(8), !word(0), "store at the start of the fill");
        assert_eq!(word(56), word(0), "load before any overlapping store");
        assert_eq!(word(12), word(0), "last word of the fill");
        assert_eq!(word(20), 0x2000_2000, "primitive depth inside the triangle");
        assert_eq!(&row[24..40], &row[40..56], "SP DMA round trip");
    }
    // Odd TMEM lines swap 32-bit halves. Bytes 16 and 17 of the
    // source therefore land at offsets 10 and 11 of this tile.
    assert_eq!(&tmem[0x40a..0x40c], &ram[0x200400..0x200402]);
    let first = |base| machine.observe_word(PhysicalAddress(base)).unwrap();
    assert_ne!(first(FB), 0);
    assert_eq!(first(COPY), first(FB));
    assert_eq!(&tmem[..4], &first(FB).to_be_bytes());
    println!("pixels {seed:x} {engine:?} {scale:?} {pixels:?}");
    format!(
        "{seed:x} {engine:?} {times:?} ram {:x} hidden {:x} tmem {:x} loads {:x}",
        crc32fast::hash(ram),
        crc32fast::hash(&hidden),
        crc32fast::hash(tmem),
        crc32fast::hash(loads)
    )
}

// Both switches are process-wide. Re-enter just this test with each pair,
// keeping other tests' settings intact even under parallel libtest.
fn compare(name: &str, count: u32) {
    let sweep = count > 1;
    const CHILD: &str = "PINCH64_PENDING_MEMORY_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let imported = match std::env::var("PARALLEL_RDP_ALLOW_EXTERNAL_HOST").as_deref() {
            Ok("0") => Some(false),
            Ok("1") if sweep => Some(true),
            _ => None,
        };
        let defer = std::env::var("PINCH64_RDP_DEFER").unwrap() == "1";
        for i in 0..count {
            let seed = 0x2622_2640 ^ i.wrapping_mul(0x9e37_79b9);
            for engine in [Engine::Fast, Engine::Exact] {
                if !sweep && engine == Engine::Exact {
                    break;
                }
                eprintln!("seed={seed:#x} engine={engine:?}");
                let check = |scale| run(seed, engine, scale, imported, defer);
                let native = check(RenderScale::Native);
                if sweep {
                    assert_eq!(native, check(RenderScale::Double));
                }
                println!("guest {native}");
            }
        }
        return;
    }
    let mut oracle = None;
    let modes: &[_] = if sweep {
        &[("1", "0"), ("1", "1"), ("0", "0"), ("0", "1")]
    } else {
        &[("auto", "0"), ("0", "1")]
    };
    let mut import_only = false;
    for &(mapping, publication) in modes {
        let mut child = Command::new(std::env::current_exe().unwrap());
        if mapping != "auto" && !import_only {
            child.env("PARALLEL_RDP_ALLOW_EXTERNAL_HOST", mapping);
        }
        let output = child
            .args([
                "--exact",
                name,
                "--include-ignored",
                "--nocapture",
                "--quiet",
            ])
            .env(CHILD, "1")
            .env("PINCH64_RDP_DEFER", publication)
            .output()
            .unwrap();
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(
            output.status.success(),
            "import={mapping} defer={publication}\n{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        for line in stdout.lines() {
            if line.starts_with("automatic ") {
                eprintln!("{line}");
            }
            import_only |= line == "import only";
        }
        let records: Vec<_> = stdout
            .lines()
            .filter(|line| line.starts_with("guest ") || line.starts_with("pixels "))
            .map(str::to_owned)
            .collect();
        assert_eq!(
            records.len(),
            if sweep { count as usize * 6 } else { 2 },
            "{stdout}"
        );
        let expected = oracle.get_or_insert_with(|| records.clone());
        for (actual, expected) in records.iter().zip(expected) {
            assert_eq!(actual, expected, "import={mapping} defer={publication}");
        }
    }
}

#[test]
fn seeded() {
    // Fast at 1x, immediate/auto against deferred/mirrored when possible. The
    // sweep changes one switch at a time and covers both engines and scales.
    compare("pending_memory::seeded", 1);
}

#[test]
#[ignore = "larger seeded drawing and DMA sweep"]
fn sweep() {
    compare("pending_memory::sweep", 12);
}
