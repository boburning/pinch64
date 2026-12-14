// SPDX-License-Identifier: GPL-3.0-or-later

//! The desktop adapter on the M1 diagnostic, through SDL's own offscreen video
//! and disk audio drivers. Expected values come from
//! cases/m1-input-video-audio/README.md, not from runs.

use std::path::{Path, PathBuf};
use std::process::Command;

const FIXTURE_INPUT: &str = "0 0x8800 32 -16\n1 0x4021 0 127\n";
const FIXTURE_RECORDING: &str = "program 7666cb24626b25b80eff4ce7c6c172fe33a4c1d123d295f0fa9076ddb6f53040\n\
     start fresh\n0 0x8800 32 -16\n1 0x4021 0 127\nend 6\n";

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Pixels of a bottom-up or top-down 24/32-bit uncompressed BMP, top row first.
fn bmp_pixels(bytes: &[u8]) -> (usize, usize, Vec<(u8, u8, u8)>) {
    let u32_at = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    let i32_at = |at: usize| i32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    assert_eq!(&bytes[..2], b"BM");
    assert_eq!(u32_at(2) as usize, bytes.len());
    let offset = u32_at(10) as usize;
    let width = i32_at(18).unsigned_abs() as usize;
    let height = i32_at(22);
    let bits = u16::from_le_bytes([bytes[28], bytes[29]]);
    let compression = u32_at(30);
    assert!(bits == 24 || (bits == 32 && (compression == 0 || compression == 3)));
    let step = usize::from(bits / 8);
    let stride = (width * step).div_ceil(4) * 4;
    let rows = height.unsigned_abs() as usize;
    let mut pixels = Vec::with_capacity(width * rows);
    for y in 0..rows {
        let row = if height > 0 { rows - 1 - y } else { y };
        for x in 0..width {
            let at = offset + row * stride + x * step;
            // BMP stores blue, green, red (and, for 32 bits, a fourth byte).
            pixels.push((bytes[at + 2], bytes[at + 1], bytes[at]));
        }
    }
    (width, rows, pixels)
}

#[test]
fn fixture_inputs_reach_the_window_and_the_audio_stream() {
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("desktop-headless");
    std::fs::create_dir_all(&out).unwrap();
    // Samples 1 and 2 of the fixture, held from fields 0 and 1.
    let script = out.join("fixture.script");
    std::fs::write(&script, FIXTURE_INPUT).unwrap();
    let (shot, pcm, disk, record) = (
        out.join("shot.bmp"),
        out.join("pcm.raw"),
        out.join("disk.raw"),
        out.join("record.script"),
    );
    let status = Command::new(env!("CARGO_BIN_EXE_pinch64-desktop"))
        .env("SDL_VIDEO_DRIVER", "offscreen")
        // A host's own gamepads stay out of the run.
        .env("SDL_GAMECONTROLLER_IGNORE_DEVICES_EXCEPT", "0x0000/0x0000")
        .env("SDL_AUDIO_DRIVER", "disk")
        .env("SDL_AUDIO_DISK_OUTPUT_FILE", &disk)
        .args(["--scale", "1", "--frames", "6", "--no-pacing", "--input"])
        .arg(&script)
        .arg("--record")
        .arg(&record)
        .arg("--screenshot")
        .arg(&shot)
        .arg("--audio-dump")
        .arg(&pcm)
        .arg(repo().join("cases/m1-input-video-audio/program.bin"))
        .status()
        .unwrap();
    assert!(status.success());

    // The window shows the sample-2 framebuffer: README "Framebuffer" regions
    // after 5-to-8-bit expansion.
    let (width, height, pixels) = bmp_pixels(&std::fs::read(&shot).unwrap());
    assert_eq!((width, height), (320, 240));
    for (index, pixel) in pixels.iter().enumerate() {
        let (x, y) = (index % width, index / width);
        let expected = match (y < 120, x < 160) {
            (true, true) => (66, 0, 132),
            (true, false) => (255, 0, 0),
            (false, true) => (0, 255, 0),
            (false, false) => (0, 0, 255),
        };
        assert_eq!(*pixel, expected, "pixel ({x}, {y})");
    }

    // The dump is the guest PCM before host resampling: the README's
    // square-wave buffer, repeated in order, whole samples, first halfword first.
    let pcm = std::fs::read(&pcm).unwrap();
    assert!(
        pcm.len() >= 1024 * 4,
        "at least the two DMAs before completion"
    );
    let (frames, partial) = pcm.as_chunks::<4>();
    assert!(partial.is_empty(), "whole stereo frames only");
    for (index, frame) in frames.iter().enumerate() {
        let first = i16::from_le_bytes([frame[0], frame[1]]);
        let second = i16::from_le_bytes([frame[2], frame[3]]);
        let expected = if (index % 512) / 32 % 2 == 0 {
            (4096, 2048)
        } else {
            (-4096, -2048)
        };
        assert_eq!((first, second), expected, "frame {index}");
    }
    // SDL's disk driver wrote its (resampled) device output.
    assert!(std::fs::metadata(&disk).unwrap().len() > 0);
    // The recording names the program (the README's SHA-256 of program.bin)
    // and a fresh start, then reproduces the script and ends after the six fields run.
    assert_eq!(std::fs::read_to_string(&record).unwrap(), FIXTURE_RECORDING);
}

#[test]
fn a_recording_stage_collision_keeps_the_previous_script() {
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("desktop-program-blocked-recording");
    let record = out.join("recorded.script");
    let partial = record.with_added_extension("partial");
    std::fs::create_dir_all(&partial).unwrap();
    let previous = b"0 0x1000 0 0\nend 1\n";
    std::fs::write(&record, previous).unwrap();
    let input = out.join("input.script");
    std::fs::write(&input, FIXTURE_INPUT).unwrap();
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_pinch64-desktop"))
            .env("SDL_VIDEO_DRIVER", "offscreen")
            .env("SDL_AUDIO_DRIVER", "dummy")
            .env("SDL_GAMECONTROLLER_IGNORE_DEVICES_EXCEPT", "0x0000/0x0000")
            .args(["--scale", "1", "--frames", "6", "--no-pacing", "--input"])
            .arg(&input)
            .arg("--record")
            .arg(&record)
            .arg(repo().join("cases/m1-input-video-audio/program.bin"))
            .output()
            .unwrap()
    };

    let failed = run();
    let stderr = String::from_utf8_lossy(&failed.stderr);
    assert_eq!(failed.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains(&format!("cannot write {}:", record.display())),
        "{stderr}"
    );
    assert_eq!(std::fs::read(&record).unwrap(), previous);

    std::fs::remove_dir(&partial).unwrap();
    let retried = run();
    assert!(
        retried.status.success(),
        "{}",
        String::from_utf8_lossy(&retried.stderr)
    );
    assert_eq!(
        std::fs::read(&record).unwrap(),
        FIXTURE_RECORDING.as_bytes()
    );
    assert!(!partial.exists());
}

#[test]
fn the_diagnostic_runs_without_an_audio_output() {
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("desktop-silent");
    std::fs::create_dir_all(&out).unwrap();
    let pcm = out.join("pcm.raw");
    // An audio driver SDL does not have: no output can be opened.
    let output = Command::new(env!("CARGO_BIN_EXE_pinch64-desktop"))
        .env("SDL_VIDEO_DRIVER", "offscreen")
        // A host's own gamepads stay out of the run.
        .env("SDL_GAMECONTROLLER_IGNORE_DEVICES_EXCEPT", "0x0000/0x0000")
        .env("SDL_AUDIO_DRIVER", "pinch64-no-such-driver")
        .args([
            "--scale",
            "1",
            "--frames",
            "4",
            "--no-pacing",
            "--audio-dump",
        ])
        .arg(&pcm)
        .arg(repo().join("cases/m1-input-video-audio/program.bin"))
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert_eq!(
        stderr.matches("continuing without sound").count(),
        1,
        "{stderr}"
    );
    // The guest PCM is still captured: whole stereo frames of the README's
    // square wave, starting high.
    let pcm = std::fs::read(&pcm).unwrap();
    assert!(pcm.len() >= 1024 * 4);
    assert_eq!(
        &pcm[..4],
        [4096_i16.to_le_bytes(), 2048_i16.to_le_bytes()].concat()
    );
}

#[test]
fn a_zero_field_limit_is_rejected_before_any_field_runs() {
    // `--frames` is the number of fields to run; zero would still run one.
    let output = Command::new(env!("CARGO_BIN_EXE_pinch64-desktop"))
        .env("SDL_VIDEO_DRIVER", "offscreen")
        // A host's own gamepads stay out of the run.
        .env("SDL_GAMECONTROLLER_IGNORE_DEVICES_EXCEPT", "0x0000/0x0000")
        .env("SDL_AUDIO_DRIVER", "dummy")
        .arg(repo().join("cases/m1-input-video-audio/program.bin"))
        .args(["--frames", "0", "--no-pacing"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("--frames"), "{stderr}");
}
