// SPDX-License-Identifier: GPL-3.0-or-later

//! `--cartridge` through SDL's offscreen video and disk audio drivers. The
//! image is libdragon's compatibility IPL3 (`pinch64-core/tests/fixtures`)
//! followed by a hand-assembled guest that adds one to the first SRAM word
//! through PI DMA or not, enables the VI, optionally fills its framebuffer
//! through the RDP, and idles. Erased SRAM reads all ones.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const COMPAT_IPL3: &[u8; 4096] =
    include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64");
const SRAM_BYTES: usize = 32 * 1024;
/// RDRAM buffer for the SRAM word, after the guest code at 0x400.
const BUFFER: u32 = 0xc00;

/// `lui`/`ori` of `value` into t1, then `sw t1, offset(t0)`.
fn store(offset: u32, value: u32) -> [u32; 3] {
    [
        0x3c09_0000 | value >> 16,
        0x3529_0000 | value & 0xffff,
        0xad09_0000 | offset,
    ]
}

fn pi_wait() -> [u32; 6] {
    [
        0x8d0c_0010, // poll PI_STATUS.DMA_BUSY
        0x318c_0001,
        0x1580_fffd,
        0,
        0x340c_0002,
        0xad0c_0010, // clear the PI interrupt
    ]
}

/// Guest parts after boot, in order.
#[derive(Clone, Copy)]
struct Parts {
    /// Add one to the first SRAM word.
    count: bool,
    /// Fill a 640-pixel 16-bit framebuffer at `FB` with red through the RDP.
    fill: bool,
}

const FB: u32 = 0x0010_0000;
const RDP_LIST: u32 = 0xd00;

fn image() -> Vec<u8> {
    build(Parts {
        count: true,
        fill: false,
    })
}

fn build(parts: Parts) -> Vec<u8> {
    let mut code = Vec::new();
    if parts.count {
        code.extend(count_sram());
    }
    // libdragon `vi_ntsc_p` (src/vi.h at e356bf3f), 16-bit output.
    code.push(0x3c08_a440); // lui t0, VI
    for (offset, value) in [
        (0x04, FB),
        (0x08, 640),
        (0x14, 0x03e5_2239),
        (0x18, 0x0000_020d),
        (0x1c, 0x0000_0c15),
        (0x20, 0x0c15_0c15),
        (0x24, 0x006c_02ec),
        (0x28, 0x0025_01ff),
        (0x2c, 0x000e_0204),
        (0x30, 0x400),
        (0x34, 0x400),
        (0x00, 0x3302),
    ] {
        code.extend(store(offset, value));
    }
    // N64brew "Reality Display Processor/Commands" rev. 5947 encodings.
    let list = [
        0x3f10_027f, // SET_COLOR_IMAGE RGBA 16-bit, width 640
        FB,
        0x2d00_0000, // SET_SCISSOR (0, 0) to (639.0, 240.0)
        0x009f_c3c0,
        0x2f30_0000, // SET_OTHER_MODES, FILL cycle
        0,
        0x3700_0000, // SET_FILL_COLOR, RGBA 5/5/5/1 red twice
        0xf801_f801,
        0x369f_c3bc, // FILL_RECTANGLE (0, 0) to (639, 239)
        0,
        0x2900_0000, // SYNC_FULL
        0,
    ];
    if parts.fill {
        code.push(0x3c08_a410); // lui t0, DPC
        code.extend(store(0x00, RDP_LIST));
        code.extend(store(0x04, RDP_LIST + 4 * list.len() as u32));
    }
    code.extend([0x1000_ffff, 0]); // idle
    assert!(0x400 + 4 * code.len() as u32 <= BUFFER);
    code.resize(((RDP_LIST - 0x400) / 4) as usize, 0);
    code.extend(list);
    let mut rom = COMPAT_IPL3.to_vec();
    rom[0x10..0x14].copy_from_slice(&(4 * code.len() as u32).to_be_bytes());
    // Libdragon's header extension: 32 KiB SRAM.
    rom[0x3c..0x40].copy_from_slice(b"EDE\x30");
    rom.extend(code.into_iter().flat_map(u32::to_be_bytes));
    rom
}

fn count_sram() -> Vec<u32> {
    let mut code = vec![
        0x3c08_a460,          // lui t0, PI
        0x3c09_0800,          // t1 = SRAM, PI address 0x0800_0000
        0x340a_0000 | BUFFER, // t2 = RDRAM buffer
        0x340b_0003,          // t3 = four bytes minus one
        0xad0a_0000,          // PI_DRAM_ADDR
        0xad09_0004,          // PI_CART_ADDR
        0xad0b_000c,          // PI_WR_LEN copies SRAM to RDRAM
    ];
    code.extend(pi_wait());
    code.extend([
        0x3c0d_a000,          // t5 = uncached RDRAM
        0x8dae_0000 | BUFFER, // lw t6, buffer
        0x25ce_0001,          // addiu t6, t6, 1
        0xadae_0000 | BUFFER, // sw t6, buffer
        0xad0a_0000,          // PI_DRAM_ADDR
        0xad09_0004,          // PI_CART_ADDR
        0xad0b_0008,          // PI_RD_LEN copies RDRAM to SRAM
    ]);
    code.extend(pi_wait());
    code
}

fn out_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn desktop(dir: &Path, args: &[&std::ffi::OsStr]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_pinch64-desktop"))
        .env("SDL_VIDEO_DRIVER", "offscreen")
        .env("SDL_AUDIO_DRIVER", "disk")
        .env("SDL_AUDIO_DISK_OUTPUT_FILE", dir.join("disk.raw"))
        .args(["--scale", "1", "--frames", "3", "--no-pacing"])
        .args(args)
        .output()
        .unwrap()
}

fn first_word(path: &Path) -> (u32, Vec<u8>) {
    let bytes = std::fs::read(path).unwrap();
    assert_eq!(bytes.len(), SRAM_BYTES);
    (u32::from_be_bytes(bytes[..4].try_into().unwrap()), bytes)
}

#[test]
fn the_save_file_carries_the_guest_save_across_boots() {
    let dir = out_dir("desktop-cartridge-save");
    let rom = dir.join("counter.z64");
    std::fs::write(&rom, image()).unwrap();
    let save = dir.join("counter.sav");
    let run = || {
        let output = desktop(
            &dir,
            &[
                "--cartridge".as_ref(),
                "--save".as_ref(),
                save.as_os_str(),
                rom.as_os_str(),
            ],
        );
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    // A blank board: 0xffffffff + 1.
    run();
    let (word, bytes) = first_word(&save);
    assert_eq!(word, 0);
    assert!(bytes[4..].iter().all(|&byte| byte == 0xff));
    // The next boot reads the file and the guest counts on from it.
    run();
    assert_eq!(first_word(&save).0, 1);
    run();
    assert_eq!(first_word(&save).0, 2);
    assert!(!dir.join("counter.sav.partial").exists());
}

#[test]
fn a_save_the_guest_never_changes_is_not_written() {
    let dir = out_dir("desktop-cartridge-untouched");
    let rom = dir.join("idle.z64");
    std::fs::write(
        &rom,
        build(Parts {
            count: false,
            fill: false,
        }),
    )
    .unwrap();
    let save = dir.join("idle.sav");
    let output = desktop(
        &dir,
        &[
            "--cartridge".as_ref(),
            "--save".as_ref(),
            save.as_os_str(),
            rom.as_os_str(),
        ],
    );
    assert!(output.status.success());
    assert!(!save.exists());
}

/// A screenshot pixel, from a top-down or bottom-up 24/32-bit BMP.
fn bmp_pixel(bytes: &[u8], x: usize, y: usize) -> (usize, usize, [u8; 3]) {
    let u32_at = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    let i32_at = |at: usize| i32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    assert_eq!(&bytes[..2], b"BM");
    let (offset, width, height) = (u32_at(10) as usize, i32_at(18) as usize, i32_at(22));
    let step = usize::from(u16::from_le_bytes([bytes[28], bytes[29]]) / 8);
    let rows = height.unsigned_abs() as usize;
    let row = if height > 0 { rows - 1 - y } else { y };
    let at = offset + row * (width * step).div_ceil(4) * 4 + x * step;
    (width, rows, [bytes[at + 2], bytes[at + 1], bytes[at]])
}

#[test]
fn a_drawing_guest_is_rendered_or_stops_with_a_report() {
    let dir = out_dir("desktop-cartridge-no-renderer");
    let rom = dir.join("fill.z64");
    std::fs::write(
        &rom,
        build(Parts {
            count: false,
            fill: true,
        }),
    )
    .unwrap();
    let shot = dir.join("shot.bmp");
    let output = desktop(
        &dir,
        &[
            "--cartridge".as_ref(),
            "--screenshot".as_ref(),
            shot.as_os_str(),
            rom.as_os_str(),
        ],
    );
    assert!(output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    if cfg!(feature = "rdp") {
        // The renderer draws: the centre of the letterboxed 320x240 view is
        // red in the five bits the 5/5/5/1 source specifies.
        assert!(!stderr.contains("guest stopped"), "{stderr}");
        let (width, height, [r, g, b]) = bmp_pixel(&std::fs::read(&shot).unwrap(), 160, 120);
        assert_eq!((width, height), (320, 240));
        assert_eq!([r >> 3, g >> 3, b >> 3], [31, 0, 0]);
    } else {
        assert_eq!(stderr.matches("guest stopped").count(), 1, "{stderr}");
        assert!(stderr.contains("UnsupportedAddress"), "{stderr}");
        let (_, _, pixel) = bmp_pixel(&std::fs::read(&shot).unwrap(), 160, 120);
        assert_eq!(pixel, [0, 0, 0]);
    }
}

#[test]
fn a_save_of_another_size_is_refused_and_kept() {
    let dir = out_dir("desktop-cartridge-size");
    let rom = dir.join("counter.z64");
    std::fs::write(&rom, image()).unwrap();
    let save = dir.join("counter.sav");
    std::fs::write(&save, [0x5a; 512]).unwrap();
    let output = desktop(
        &dir,
        &[
            "--cartridge".as_ref(),
            "--save".as_ref(),
            save.as_os_str(),
            rom.as_os_str(),
        ],
    );
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("cannot boot"), "{stderr}");
    assert_eq!(std::fs::read(&save).unwrap(), [0x5a; 512]);
}

#[test]
fn without_a_save_file_a_changed_save_is_reported_once() {
    let dir = out_dir("desktop-cartridge-unsaved");
    let rom = dir.join("counter.z64");
    std::fs::write(&rom, image()).unwrap();
    let output = desktop(&dir, &["--cartridge".as_ref(), rom.as_os_str()]);
    assert!(output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        stderr.matches("without --save it is not kept").count(),
        1,
        "{stderr}"
    );
    let written: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .filter(|name| name != "counter.z64" && name != "disk.raw")
        .collect();
    assert!(written.is_empty(), "{written:?}");
}

#[test]
fn cartridge_options_are_refused_where_they_do_not_apply() {
    let dir = out_dir("desktop-cartridge-options");
    let rom = dir.join("counter.z64");
    std::fs::write(&rom, image()).unwrap();
    for args in [
        &[
            "--save".as_ref(),
            dir.join("x.sav").as_os_str(),
            rom.as_os_str(),
        ][..],
        &[
            "--cartridge".as_ref(),
            "--state".as_ref(),
            dir.join("s").as_os_str(),
            rom.as_os_str(),
        ],
        &[
            "--cartridge".as_ref(),
            "--restore".as_ref(),
            dir.join("s").as_os_str(),
            rom.as_os_str(),
        ],
    ] {
        let output = desktop(&dir, args);
        assert_eq!(output.status.code(), Some(2), "clap usage error");
    }
}

/// Run with `args` and return stderr, asserting success or failure.
fn expect(dir: &Path, args: &[&std::ffi::OsStr], success: bool) -> String {
    let output = desktop(dir, args);
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert_eq!(output.status.success(), success, "{stderr}");
    stderr
}

/// The same image in `.v64` order: each 16-bit halfword byte-swapped.
fn byteswapped(z64: &[u8]) -> Vec<u8> {
    let (pairs, rest) = z64.as_chunks::<2>();
    assert!(rest.is_empty());
    pairs.iter().flat_map(|&[a, b]| [b, a]).collect()
}

#[test]
fn a_recording_replays_from_its_save_on_any_dump_order() {
    let dir = out_dir("desktop-cartridge-replay");
    let z64 = image();
    let rom = dir.join("counter.z64");
    std::fs::write(&rom, &z64).unwrap();
    let v64 = dir.join("counter.v64");
    std::fs::write(&v64, byteswapped(&z64)).unwrap();
    let input = dir.join("input.script");
    std::fs::write(&input, "0 0x8800 32 -16\n2 0x4021 0 127\n").unwrap();
    let save = dir.join("counter.sav");
    let path = |name: &str| dir.join(name);
    let run = |image: &Path, script: &Path, record: Option<&Path>, trace: &Path, ok: bool| {
        let mut args: Vec<&std::ffi::OsStr> = vec![
            "--cartridge".as_ref(),
            "--save".as_ref(),
            save.as_os_str(),
            "--input".as_ref(),
            script.as_os_str(),
            "--trace".as_ref(),
            trace.as_os_str(),
        ];
        if let Some(record) = record {
            args.extend(["--record".as_ref(), record.as_os_str()]);
        }
        args.push(image.as_os_str());
        expect(&dir, &args, ok)
    };
    let program = pinch64_host::sha256_hex(&z64);

    // A fresh board: the recording names the image and no save file, holds
    // the two changes, and ends after --frames 3.
    run(
        &rom,
        &input,
        Some(&path("fresh.script")),
        &path("fresh.trace"),
        true,
    );
    assert_eq!(
        std::fs::read_to_string(path("fresh.script")).unwrap(),
        format!("program {program}\nstart boot\n0 0x8800 32 -16\n2 0x4021 0 127\nend 3\n")
    );
    let fresh = std::fs::read_to_string(path("fresh.trace")).unwrap();
    let fields: Vec<&str> = fresh
        .lines()
        .map(|line| line.split(' ').next().unwrap())
        .collect();
    assert_eq!(fields, ["0", "1", "2"]);
    // Every request reaches a field start: with the renderer each has a new
    // 640-pixel scanout of the guest's VI setup, and without it none.
    for line in fresh.lines() {
        let video = line.split(' ').nth(2).unwrap();
        if cfg!(feature = "rdp") {
            assert!(video.starts_with("640x240:"), "{line}");
        } else {
            assert_eq!(video, "-", "{line}");
        }
    }
    // The diagnostic refuses the recording for the same file: a direct load
    // is another timeline.
    let stderr = expect(
        &dir,
        &[
            "--input".as_ref(),
            path("fresh.script").as_os_str(),
            rom.as_os_str(),
        ],
        false,
    );
    assert!(stderr.contains("but this run is `start fresh`"), "{stderr}");
    let started = std::fs::read(&save).unwrap();
    assert_eq!(first_word(&save).0, 0);

    // The guest's save now exists, so the fresh recording no longer applies.
    let stderr = run(
        &v64,
        &path("fresh.script"),
        None,
        &path("refused.trace"),
        false,
    );
    assert!(stderr.contains("declares `start boot`"), "{stderr}");
    assert_eq!(
        std::fs::read(&save).unwrap(),
        started,
        "a refused run keeps the save"
    );

    // Without it, the recording replays field by field from the other dump order.
    std::fs::remove_file(&save).unwrap();
    run(
        &v64,
        &path("fresh.script"),
        None,
        &path("again.trace"),
        true,
    );
    assert_eq!(std::fs::read_to_string(path("again.trace")).unwrap(), fresh);

    // From a save file: the recording names its SHA-256, and a replay needs
    // those bytes back.
    std::fs::write(&save, &started).unwrap();
    run(
        &rom,
        &input,
        Some(&path("saved.script")),
        &path("saved.trace"),
        true,
    );
    let recording = std::fs::read_to_string(path("saved.script")).unwrap();
    assert_eq!(
        recording.lines().nth(1),
        Some(format!("start boot save {}", pinch64_host::sha256_hex(&started)).as_str())
    );
    let saved = std::fs::read_to_string(path("saved.trace")).unwrap();
    assert_ne!(saved, fresh, "the save board is part of the state digest");
    assert_eq!(first_word(&save).0, 1);
    let stderr = run(
        &rom,
        &path("saved.script"),
        None,
        &path("refused.trace"),
        false,
    );
    assert!(stderr.contains("declares `start boot save"), "{stderr}");
    std::fs::write(&save, &started).unwrap();
    run(
        &v64,
        &path("saved.script"),
        None,
        &path("replayed.trace"),
        true,
    );
    assert_eq!(
        std::fs::read_to_string(path("replayed.trace")).unwrap(),
        saved
    );
    assert_eq!(first_word(&save).0, 1);
}

#[test]
fn a_replay_stops_where_its_recording_ends() {
    let dir = out_dir("desktop-cartridge-replay-end");
    let rom = dir.join("counter.z64");
    std::fs::write(&rom, image()).unwrap();
    let script = dir.join("short.script");
    std::fs::write(&script, "0 0x0010 0 0\nend 2\n").unwrap();
    let trace = dir.join("short.trace");
    // --frames 3, but the recording covers two fields.
    let stderr = expect(
        &dir,
        &[
            "--cartridge".as_ref(),
            "--input".as_ref(),
            script.as_os_str(),
            "--trace".as_ref(),
            trace.as_os_str(),
            rom.as_os_str(),
        ],
        true,
    );
    assert!(
        stderr.contains("the input script ends before field 2"),
        "{stderr}"
    );
    assert_eq!(std::fs::read_to_string(&trace).unwrap().lines().count(), 2);
    // A recording for another image is refused before anything runs.
    std::fs::write(&script, format!("program {}\n0 0x0 0 0\n", "00".repeat(32))).unwrap();
    let stderr = expect(
        &dir,
        &[
            "--cartridge".as_ref(),
            "--input".as_ref(),
            script.as_os_str(),
            rom.as_os_str(),
        ],
        false,
    );
    assert!(stderr.contains("is for program"), "{stderr}");
}

#[cfg(not(feature = "rdp"))]
#[test]
fn a_halted_session_is_traced_and_recorded_per_request() {
    let dir = out_dir("desktop-cartridge-replay-halt");
    let rom = dir.join("fill.z64");
    std::fs::write(
        &rom,
        build(Parts {
            count: false,
            fill: true,
        }),
    )
    .unwrap();
    let (trace, record) = (dir.join("halt.trace"), dir.join("halt.script"));
    let stderr = expect(
        &dir,
        &[
            "--cartridge".as_ref(),
            "--trace".as_ref(),
            trace.as_os_str(),
            "--record".as_ref(),
            record.as_os_str(),
            rom.as_os_str(),
        ],
        true,
    );
    // Without a renderer the RDP submission stops the guest in the first
    // request; the later requests retire nothing and change nothing.
    assert_eq!(stderr.matches("guest stopped").count(), 1, "{stderr}");
    let trace = std::fs::read_to_string(&trace).unwrap();
    let lines: Vec<Vec<&str>> = trace.lines().map(|l| l.split(' ').collect()).collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[1][1], lines[2][1], "{trace}");
    assert!(lines.iter().all(|line| line[2] == "-"), "{trace}");
    let recording = std::fs::read_to_string(&record).unwrap();
    assert!(
        recording.ends_with("\n0 0x0000 0 0\nend 3\n"),
        "{recording}"
    );
}
