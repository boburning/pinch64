// SPDX-License-Identifier: GPL-3.0-or-later

//! `--cartridge` through SDL's offscreen video and disk audio drivers. The
//! image is libdragon's compatibility IPL3 (`pinch64-core/tests/fixtures`)
//! followed by a hand-assembled guest that adds one to the first SRAM word
//! through PI DMA or not, enables the VI, optionally fills its framebuffer
//! through the RDP, and idles. Erased SRAM reads all ones.

mod support;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use support::{
    bmp_pixel, count_pak, count_sram, fill_list, pak_counter_frames, pif_exchange, pif_frame, rom,
    store, vi_ntsc,
};

const SRAM_BYTES: usize = 32 * 1024;
/// RDRAM buffer for the SRAM word, after the guest code at 0x400.
const BUFFER: u32 = 0xc00;

/// Guest parts after boot, in order.
#[derive(Clone, Copy)]
struct Parts {
    /// Add one to the first SRAM word.
    count: bool,
    /// Fill a 640-pixel 16-bit framebuffer at `FB` with red through the RDP.
    fill: bool,
    /// Add one to the first byte of the Controller Pak's last block.
    pak: bool,
    /// Start a Rumble Pak's motor.
    rumble: bool,
    /// Branch back to the start instead of idling, so the guest keeps
    /// counting.
    repeat: bool,
    /// The controller the Pak and motor frames address, from 0 for
    /// controller 1.
    channel: usize,
}

const FB: u32 = 0x0010_0000;
const RDP_LIST: u32 = 0xd00;
/// Controller Pak status, read and write frames, then the PIF reply.
const PAK_FRAMES: u32 = 0xe00;
const PIF_REPLY: u32 = 0xf00;
/// A Rumble Pak motor write: ones to address 0xc000, CRC5 0x1b (libultra
/// `osMotorStart`).
const MOTOR_FRAME: u32 = PAK_FRAMES + 0xc0;
/// The Pak byte the guest counts in: the first of its last 32-byte block,
/// address 0x7fe0 with CRC5 0x0c (N64brew Joybus rev. 5942).
const PAK_COUNTER: usize = 0x7fe0;
const PAK_BYTES: usize = 32 * 1024;

fn image() -> Vec<u8> {
    build(Parts {
        count: true,
        fill: false,
        pak: false,
        rumble: false,
        repeat: false,
        channel: 0,
    })
}

fn build(parts: Parts) -> Vec<u8> {
    let mut code = Vec::new();
    if parts.count {
        code.extend(count_sram(BUFFER));
    }
    if parts.pak {
        code.extend(count_pak(parts.channel as u32, PAK_FRAMES, PIF_REPLY));
    }
    if parts.rumble {
        code.extend(pif_exchange(PAK_FRAMES, PIF_REPLY)); // status
        code.extend(pif_exchange(MOTOR_FRAME, PIF_REPLY));
    }
    code.extend(vi_ntsc(FB));
    let list = fill_list(FB);
    if parts.fill {
        code.push(0x3c08_a410); // lui t0, DPC
        code.extend(store(0x00, RDP_LIST));
        code.extend(store(0x04, RDP_LIST + 4 * list.len() as u32));
    }
    if parts.repeat {
        // b to the first instruction: the offset counts from the delay slot.
        let back = -(code.len() as i32 + 1);
        code.extend([0x1000_0000 | (back as u32 & 0xffff), 0]);
    } else {
        code.extend([0x1000_ffff, 0]); // idle
    }
    assert!(0x400 + 4 * code.len() as u32 <= BUFFER);
    code.resize(((RDP_LIST - 0x400) / 4) as usize, 0);
    code.extend(list);
    if parts.pak || parts.rumble {
        code.resize(((PAK_FRAMES - 0x400) / 4) as usize, 0);
        let channel = parts.channel;
        code.extend(pak_counter_frames(channel));
        let mut motor = [1; 37];
        motor[..5].copy_from_slice(&[35, 1, 3, 0xc0, 0x1b]);
        code.extend(pif_frame(channel, &motor, 1)); // run the Rumble Pak motor
        code.resize(((PIF_REPLY + 0x40 - 0x400) / 4) as usize, 0);
    }
    rom(code)
}

fn out_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn desktop(dir: &Path, args: &[&std::ffi::OsStr]) -> Output {
    desktop_in(
        Command::new(env!("CARGO_BIN_EXE_pinch64-desktop")),
        dir,
        args,
    )
}

/// Runs the adapter as `command`, which starts it, possibly through a
/// wrapper.
fn desktop_in(mut command: Command, dir: &Path, args: &[&std::ffi::OsStr]) -> Output {
    command
        .env("SDL_VIDEO_DRIVER", "offscreen")
        // A host's own gamepads stay out of the run.
        .env("SDL_GAMECONTROLLER_IGNORE_DEVICES_EXCEPT", "0x0000/0x0000")
        .env("SDL_AUDIO_DRIVER", "disk")
        .env("SDL_AUDIO_DISK_OUTPUT_FILE", dir.join("disk.raw"))
        // A relative path that a regression accepts lands here, not in the
        // source tree.
        .current_dir(dir)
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
    // A replaced file keeps the permissions the user gave it.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&save, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    run();
    assert_eq!(first_word(&save).0, 2);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&save).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    assert!(!dir.join("counter.sav.partial").exists());
    // Reopen the ordinary save with a stage left by an interrupted run.
    let orphan = save.with_added_extension("partial");
    std::fs::write(&orphan, b"unconfirmed stage").unwrap();
    run();
    assert_eq!(first_word(&save).0, 3);
    assert_eq!(std::fs::read(&orphan).unwrap(), b"unconfirmed stage");
}

/// A session that is killed when dropped, so a failed assertion leaves no
/// writer behind.
struct Killed(std::process::Child);

impl Drop for Killed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// #36's process-interruption boundary: the adapter is killed at several
/// delays after it was seen to commit a field's save, so some kills land
/// during later writes; where is a matter of chance, so this guards against a
/// writer that replaces the file in place; it does not prove every kill
/// point. Each
/// time the file holds a whole committed save, and the next boot continues
/// from it. Qualified on Linux (SIGKILL) only. Power loss and OS crashes,
/// which also depend on the storage stack, are not covered.
#[test]
fn a_killed_session_leaves_a_whole_save_that_the_next_boot_continues() {
    let dir = out_dir("desktop-cartridge-killed");
    let rom = dir.join("loop.z64");
    std::fs::write(
        &rom,
        build(Parts {
            count: true,
            fill: false,
            pak: false,
            rumble: false,
            repeat: true,
            channel: 0,
        }),
    )
    .unwrap();
    let save = dir.join("loop.sav");
    let log = dir.join("stderr.txt");
    let mut committed: Option<u32> = None;
    for delay in [0, 10, 20, 40, 80, 160, 320, 640] {
        let child = Command::new(env!("CARGO_BIN_EXE_pinch64-desktop"))
            .env("SDL_VIDEO_DRIVER", "offscreen")
            .env("SDL_GAMECONTROLLER_IGNORE_DEVICES_EXCEPT", "0x0000/0x0000")
            .env("SDL_AUDIO_DRIVER", "disk")
            .env("SDL_AUDIO_DISK_OUTPUT_FILE", dir.join("disk.raw"))
            // Far more fields than a round needs, but bounded so that a
            // session outliving a killed test run ends on its own.
            .args(["--scale", "1", "--frames", "10000", "--no-pacing"])
            .args(["--cartridge".as_ref(), "--save".as_ref(), save.as_os_str()])
            .arg(&rom)
            .stdout(std::process::Stdio::null())
            .stderr(std::fs::File::create(&log).unwrap())
            .spawn()
            .unwrap();
        let mut child = Killed(child);
        let child = &mut child.0;
        // The final path only ever receives whole files by rename, so a read
        // here sees one committed save or the one before it.
        let start = std::time::Instant::now();
        let word = loop {
            if let Ok(bytes) = std::fs::read(&save) {
                assert_eq!(bytes.len(), SRAM_BYTES, "a partial save at its path");
                let word = u32::from_be_bytes(bytes[..4].try_into().unwrap());
                if committed != Some(word) {
                    break word;
                }
            }
            assert!(
                child.try_wait().unwrap().is_none(),
                "the session ended before it was killed: {}",
                std::fs::read_to_string(&log).unwrap_or_default()
            );
            assert!(
                start.elapsed() < std::time::Duration::from_secs(120),
                "no field committed a save: {}",
                std::fs::read_to_string(&log).unwrap_or_default()
            );
            std::thread::sleep(std::time::Duration::from_millis(2));
        };
        std::thread::sleep(std::time::Duration::from_millis(delay));
        child.kill().unwrap();
        child.wait().unwrap();
        let (after, bytes) = first_word(&save);
        assert!(
            bytes[4..].iter().all(|&b| b == 0xff),
            "only the counter changes"
        );
        // The counter only grows: from a blank board 0xffff_ffff + 1 = 0,
        // then from each committed save.
        assert!(after >= word, "{after} after {word}: progress lost");
        if let Some(previous) = committed {
            assert!(word > previous, "the boot did not continue from {previous}");
        }
        committed = Some(after);
    }
    let committed = committed.unwrap();
    // A normal run boots from the last committed save. Any stage left by the
    // killed writer remains untouched.
    let partial = save.with_added_extension("partial");
    let interrupted_stage = std::fs::read(&partial).ok();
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
    assert!(first_word(&save).0 > committed);
    assert_eq!(std::fs::read(&partial).ok(), interrupted_stage);
}

/// A save whose temporary file cannot be created: a directory stands at its
/// `.partial` path, which fails even for a privileged user.
fn blocked_save(dir: &Path, name: &str, word: u32) -> PathBuf {
    let save = dir.join(name);
    let mut bytes = vec![0xff; SRAM_BYTES];
    bytes[..4].copy_from_slice(&word.to_be_bytes());
    std::fs::write(&save, bytes).unwrap();
    std::fs::create_dir(save.with_added_extension("partial")).unwrap();
    save
}

#[test]
fn a_failed_save_write_is_reported_once_and_keeps_the_previous_save() {
    let dir = out_dir("desktop-cartridge-blocked");
    let rom = dir.join("counter.z64");
    std::fs::write(&rom, image()).unwrap();
    let save = blocked_save(&dir, "counter.sav", 5);
    let trace = dir.join("counter.trace");
    let record = dir.join("counter.rec");
    let output = desktop(
        &dir,
        &[
            "--cartridge".as_ref(),
            "--save".as_ref(),
            save.as_os_str(),
            "--trace".as_ref(),
            trace.as_os_str(),
            "--record".as_ref(),
            record.as_os_str(),
            rom.as_os_str(),
        ],
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    // Every field's write fails, the first is reported, the session runs
    // its fields, and the write at exit fails the session. The recording of
    // the fields that ran is still written (the trace check only guards
    // against a regression: its buffer is flushed when dropped anyway).
    let read =
        |path: &Path| std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{e}\n{stderr}"));
    assert_eq!(read(&trace).lines().count(), 3, "{stderr}");
    let recording = read(&record);
    assert!(
        recording.contains("\nstart boot save ") && recording.ends_with("end 3\n"),
        "{recording}\n{stderr}"
    );
    assert!(!output.status.success(), "{stderr}");
    assert_eq!(
        stderr.matches("retries at each field").count(),
        1,
        "{stderr}"
    );
    assert_eq!(
        stderr.matches("cannot write the save").count(),
        2,
        "{stderr}"
    );
    assert_eq!(first_word(&save).0, 5);
}

/// A write that fails partway through its data, as on a full disk: the
/// shell ignores SIGXFSZ and caps the files the adapter writes at 512
/// bytes, so the 32 KiB replacement fails with EFBIG after its first 512.
#[cfg(target_os = "linux")]
#[test]
fn a_save_write_that_fails_partway_keeps_the_previous_save_and_no_partial_file() {
    let dir = out_dir("desktop-cartridge-file-limit");
    let rom = dir.join("counter.z64");
    std::fs::write(&rom, image()).unwrap();
    let save = dir.join("counter.sav");
    let mut bytes = vec![0xff; SRAM_BYTES];
    bytes[..4].copy_from_slice(&5u32.to_be_bytes());
    std::fs::write(&save, &bytes).unwrap();
    let mut limited = Command::new("/bin/sh");
    limited
        .args(["-c", "trap '' XFSZ; ulimit -f 1; exec \"$0\" \"$@\""])
        .arg(env!("CARGO_BIN_EXE_pinch64-desktop"))
        // The limit also caps memfds, so lavapipe's device memory would
        // fault (SIGBUS) under `--features rdp`: no Vulkan driver is found.
        .env("VK_DRIVER_FILES", "/nonexistent.json")
        .env("VK_ICD_FILENAMES", "/nonexistent.json");
    let output = desktop_in(
        limited,
        &dir,
        &[
            "--cartridge".as_ref(),
            "--save".as_ref(),
            save.as_os_str(),
            rom.as_os_str(),
        ],
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    // The guest changes its save at the first field. Each field's write
    // fails, the first is reported, and the write at exit fails the session.
    // The adapter's own error exit, not a signal.
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert_eq!(
        stderr.matches("retries at each field").count(),
        1,
        "{stderr}"
    );
    assert_eq!(
        stderr.matches("cannot write the save").count(),
        2,
        "{stderr}"
    );
    // EFBIG: the write itself failed, not the temporary file's creation.
    assert!(stderr.contains("(os error 27)"), "{stderr}");
    // The committed save is untouched and the cut-short temporary file is
    // gone.
    assert_eq!(first_word(&save).1, bytes);
    let partial = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .filter(|name| name.to_string_lossy().ends_with(".partial"))
        .count();
    assert_eq!(partial, 0, "{stderr}");
}

#[test]
fn both_files_are_tried_at_exit_when_both_writes_fail() {
    // A guest that counts in its save and its Controller Pak, with both
    // temporary paths blocked: each file's failure is reported once during
    // the fields and again at exit, and neither file changes.
    let dir = out_dir("desktop-cartridge-blocked-both");
    let rom = dir.join("both.z64");
    std::fs::write(
        &rom,
        build(Parts {
            count: true,
            fill: false,
            pak: true,
            rumble: false,
            repeat: false,
            channel: 0,
        }),
    )
    .unwrap();
    let save = blocked_save(&dir, "both.sav", 5);
    let pak = dir.join("both.mpk");
    std::fs::write(&pak, vec![0; PAK_BYTES]).unwrap();
    std::fs::create_dir(pak.with_added_extension("partial")).unwrap();
    let output = desktop(
        &dir,
        &[
            "--cartridge".as_ref(),
            "--save".as_ref(),
            save.as_os_str(),
            "--controller-pak".as_ref(),
            pak.as_os_str(),
            rom.as_os_str(),
        ],
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert_eq!(
        stderr.matches("cannot write the save").count(),
        2,
        "{stderr}"
    );
    assert_eq!(
        stderr.matches("cannot write the Controller Pak").count(),
        2,
        "{stderr}"
    );
    assert_eq!(first_word(&save).0, 5);
    assert_eq!(std::fs::read(&pak).unwrap(), vec![0; PAK_BYTES]);
}

#[test]
fn an_error_exit_still_tries_the_save() {
    // The save's writes fail, then a screenshot into a missing directory
    // ends the fields with an error: the save is tried again at exit, and
    // the screenshot error is the one the session fails with.
    let dir = out_dir("desktop-cartridge-error-exit");
    let rom = dir.join("counter.z64");
    std::fs::write(&rom, image()).unwrap();
    let save = blocked_save(&dir, "counter.sav", 5);
    let shot = dir.join("missing").join("shot.bmp");
    let output = desktop(
        &dir,
        &[
            "--cartridge".as_ref(),
            "--save".as_ref(),
            save.as_os_str(),
            "--screenshot".as_ref(),
            shot.as_os_str(),
            rom.as_os_str(),
        ],
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert_eq!(
        stderr.matches("cannot write the save").count(),
        2,
        "{stderr}"
    );
    let last = stderr.lines().last().unwrap_or_default();
    assert!(
        last.starts_with("pinch64-desktop: cannot save") && last.contains("shot.bmp"),
        "{stderr}"
    );
    assert_eq!(first_word(&save).0, 5);
}

#[test]
fn a_save_write_that_fails_then_recovers_keeps_the_guest_progress() {
    let dir = out_dir("desktop-cartridge-recovers");
    let rom = dir.join("loop.z64");
    std::fs::write(
        &rom,
        build(Parts {
            count: true,
            fill: false,
            pak: false,
            rumble: false,
            repeat: true,
            channel: 0,
        }),
    )
    .unwrap();
    let save = blocked_save(&dir, "loop.sav", 5);
    let log = dir.join("stderr.txt");
    let child = Command::new(env!("CARGO_BIN_EXE_pinch64-desktop"))
        .env("SDL_VIDEO_DRIVER", "offscreen")
        .env("SDL_GAMECONTROLLER_IGNORE_DEVICES_EXCEPT", "0x0000/0x0000")
        .env("SDL_AUDIO_DRIVER", "disk")
        .env("SDL_AUDIO_DISK_OUTPUT_FILE", dir.join("disk.raw"))
        .args(["--scale", "1", "--frames", "10000", "--no-pacing"])
        .args(["--cartridge".as_ref(), "--save".as_ref(), save.as_os_str()])
        .arg(&rom)
        .stdout(std::process::Stdio::null())
        .stderr(std::fs::File::create(&log).unwrap())
        .spawn()
        .unwrap();
    let mut child = Killed(child);
    let wait_for = |done: &dyn Fn() -> bool, what: &str, child: &mut Killed| {
        let start = std::time::Instant::now();
        while !done() {
            let stderr = std::fs::read_to_string(&log).unwrap_or_default();
            assert!(
                child.0.try_wait().unwrap().is_none(),
                "the session ended: {stderr}"
            );
            assert!(
                start.elapsed() < std::time::Duration::from_secs(120),
                "{what}: {stderr}"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    let reported =
        || std::fs::read_to_string(&log).is_ok_and(|log| log.contains("retries at each field"));
    wait_for(&reported, "no failed write was reported", &mut child);
    assert_eq!(first_word(&save).0, 5, "a failed write changed the save");
    std::fs::remove_dir(save.with_added_extension("partial")).unwrap();
    // The next field's write carries everything the guest counted meanwhile.
    let written = || first_word(&save).0 > 6;
    wait_for(&written, "the save was not written again", &mut child);
    // The recovery is reported just after the rename.
    let recovered = || {
        std::fs::read_to_string(&log).is_ok_and(|log| log.contains("the save is up to date again"))
    };
    wait_for(&recovered, "the recovery was not reported", &mut child);
    let stderr = std::fs::read_to_string(&log).unwrap();
    assert_eq!(
        stderr.matches("retries at each field").count(),
        1,
        "{stderr}"
    );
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
            pak: false,
            rumble: false,
            repeat: false,
            channel: 0,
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

#[test]
fn a_drawing_guest_is_rendered_or_stops_with_a_report() {
    let dir = out_dir("desktop-cartridge-no-renderer");
    let rom = dir.join("fill.z64");
    std::fs::write(
        &rom,
        build(Parts {
            count: false,
            fill: true,
            pak: false,
            rumble: false,
            repeat: false,
            channel: 0,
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
            "--controller-pak".as_ref(),
            dir.join("x.pak").as_os_str(),
            rom.as_os_str(),
        ],
        &["--expansion-pak".as_ref(), rom.as_os_str()],
        &["--rumble-pak".as_ref(), rom.as_os_str()],
        &[
            "--port-controller-pak".as_ref(),
            "2=x.pak".as_ref(),
            rom.as_os_str(),
        ],
        &["--port-rumble-pak".as_ref(), "2".as_ref(), rom.as_os_str()],
        &[
            "--cartridge".as_ref(),
            "--rumble-pak".as_ref(),
            "--controller-pak".as_ref(),
            dir.join("x.pak").as_os_str(),
            rom.as_os_str(),
        ],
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
fn a_recording_stage_collision_keeps_the_previous_script() {
    let dir = out_dir("desktop-cartridge-blocked-recording");
    let z64 = image();
    let rom = dir.join("counter.z64");
    std::fs::write(&rom, &z64).unwrap();
    let input = dir.join("input.script");
    std::fs::write(&input, "0 0x8800 32 -16\n2 0x4021 0 127\n").unwrap();
    let record = dir.join("recorded.script");
    let previous = b"0 0x1000 0 0\nend 1\n";
    std::fs::write(&record, previous).unwrap();
    let partial = record.with_added_extension("partial");
    std::fs::create_dir(&partial).unwrap();
    let args = [
        "--cartridge".as_ref(),
        "--input".as_ref(),
        input.as_os_str(),
        "--record".as_ref(),
        record.as_os_str(),
        rom.as_os_str(),
    ];

    let stderr = expect(&dir, &args, false);
    assert!(
        stderr.contains(&format!("cannot write {}:", record.display())),
        "{stderr}"
    );
    assert_eq!(std::fs::read(&record).unwrap(), previous);

    std::fs::remove_dir(&partial).unwrap();
    expect(&dir, &args, true);
    let program = pinch64_host::sha256_hex(&z64);
    assert_eq!(
        std::fs::read_to_string(&record).unwrap(),
        format!("program {program}\nstart boot\n0 0x8800 32 -16\n2 0x4021 0 127\nend 3\n")
    );
    assert!(!partial.exists());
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
            pak: false,
            rumble: false,
            repeat: false,
            channel: 0,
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
    assert!(lines.iter().all(|line| line[1] == lines[0][1]), "{trace}");
    assert!(lines.iter().all(|line| line[2] == "-"), "{trace}");
    let recording = std::fs::read_to_string(&record).unwrap();
    assert!(
        recording.ends_with("\n0 0x0000 0 0\nend 3\n"),
        "{recording}"
    );
}

#[test]
fn the_controller_pak_file_carries_the_pak_across_boots() {
    let dir = out_dir("desktop-cartridge-pak");
    let rom = dir.join("pak.z64");
    std::fs::write(
        &rom,
        build(Parts {
            count: false,
            fill: false,
            pak: true,
            rumble: false,
            repeat: false,
            channel: 0,
        }),
    )
    .unwrap();
    let pak = dir.join("controller.pak");
    let record = dir.join("pak.script");
    let base = [
        "--cartridge".as_ref(),
        "--controller-pak".as_ref(),
        pak.as_os_str(),
        rom.as_os_str(),
    ];
    let recorded = [
        &base[..3],
        &["--record".as_ref(), record.as_os_str()],
        &base[3..],
    ]
    .concat();
    let counter = || {
        let bytes = std::fs::read(&pak).unwrap();
        assert_eq!(bytes.len(), PAK_BYTES);
        let rest_zero = bytes[..PAK_COUNTER]
            .iter()
            .chain(&bytes[PAK_COUNTER + 1..])
            .all(|&byte| byte == 0);
        assert!(rest_zero);
        bytes[PAK_COUNTER]
    };
    // A missing file is a new all-zero Pak, and the guest's write creates it.
    expect(&dir, &recorded, true);
    assert_eq!(counter(), 1);
    let blank = pinch64_host::sha256_hex(&[0; PAK_BYTES]);
    let recording = std::fs::read_to_string(&record).unwrap();
    assert_eq!(
        recording.lines().nth(1),
        Some(format!("start boot pak {blank}").as_str())
    );
    // The next boots read the file and count on.
    expect(&dir, &base, true);
    assert_eq!(counter(), 2);
    let started = std::fs::read(&pak).unwrap();
    expect(&dir, &recorded, true);
    assert_eq!(counter(), 3);
    let recording = std::fs::read_to_string(&record).unwrap();
    assert_eq!(
        recording.lines().nth(1),
        Some(format!("start boot pak {}", pinch64_host::sha256_hex(&started)).as_str())
    );
    assert!(!dir.join("controller.pak.partial").exists());

    // With a save file too, the start names both, save first.
    let save = dir.join("pak.sav");
    let both = [
        &recorded[..3],
        &["--save".as_ref(), save.as_os_str()],
        &recorded[3..],
    ]
    .concat();
    let before = std::fs::read(&pak).unwrap();
    expect(&dir, &both, true);
    assert_eq!(counter(), 4);
    let recording = std::fs::read_to_string(&record).unwrap();
    assert_eq!(
        recording.lines().nth(1),
        Some(format!("start boot pak {}", pinch64_host::sha256_hex(&before)).as_str()),
        "no save file existed yet"
    );
    std::fs::write(&save, [0xff; 32 * 1024]).unwrap();
    let before = std::fs::read(&pak).unwrap();
    expect(&dir, &both, true);
    assert_eq!(counter(), 5);
    let recording = std::fs::read_to_string(&record).unwrap();
    assert_eq!(
        recording.lines().nth(1),
        Some(
            format!(
                "start boot save {} pak {}",
                pinch64_host::sha256_hex(&[0xff; 32 * 1024]),
                pinch64_host::sha256_hex(&before)
            )
            .as_str()
        )
    );
    // A Pak recording does not replay without that Pak.
    let stderr = expect(
        &dir,
        &[
            "--cartridge".as_ref(),
            "--save".as_ref(),
            save.as_os_str(),
            "--input".as_ref(),
            record.as_os_str(),
            rom.as_os_str(),
        ],
        false,
    );
    assert!(stderr.contains("declares `start boot save"), "{stderr}");
    // The save and the Pak never share a file.
    let stderr = expect(
        &dir,
        &[
            "--cartridge".as_ref(),
            "--save".as_ref(),
            pak.as_os_str(),
            "--controller-pak".as_ref(),
            dir.join(".").join("controller.pak").as_os_str(),
            rom.as_os_str(),
        ],
        false,
    );
    assert!(stderr.contains("each needs its own file"), "{stderr}");
    assert_eq!(counter(), 5);

    // Without --controller-pak the guest finds no Pak, and nothing is written.
    expect(&dir, &["--cartridge".as_ref(), rom.as_os_str()], true);
    assert_eq!(counter(), 5);

    // A file of another size is refused and kept.
    std::fs::write(&pak, [0x5a; 512]).unwrap();
    let stderr = expect(&dir, &base, false);
    assert!(stderr.contains("a Controller Pak holds 32768"), "{stderr}");
    assert_eq!(std::fs::read(&pak).unwrap(), [0x5a; 512]);
}

#[test]
fn a_rumble_pak_runs_its_motor_and_is_named_in_recordings() {
    let dir = out_dir("desktop-cartridge-rumble");
    let rom = dir.join("rumble.z64");
    std::fs::write(
        &rom,
        build(Parts {
            count: false,
            fill: false,
            pak: false,
            rumble: true,
            repeat: false,
            channel: 0,
        }),
    )
    .unwrap();
    let record = dir.join("rumble.script");
    let no_pad = "the Rumble Pak motor runs, but controller 1 has no gamepad to vibrate";
    let with = |extra: &[&std::ffi::OsStr]| -> Vec<std::ffi::OsString> {
        [
            &["--cartridge".as_ref(), "--rumble-pak".as_ref()][..],
            extra,
            &[rom.as_os_str()],
        ]
        .concat()
        .into_iter()
        .map(ToOwned::to_owned)
        .collect()
    };
    // The guest's motor write reaches the adapter, which has no pad here.
    let stderr = expect(
        &dir,
        &refs(&with(&["--record".as_ref(), record.as_os_str()])),
        true,
    );
    assert_eq!(stderr.matches(no_pad).count(), 1, "{stderr}");
    let recording = std::fs::read_to_string(&record).unwrap();
    assert_eq!(recording.lines().nth(1), Some("start boot rumble"));
    expect(
        &dir,
        &refs(&with(&["--input".as_ref(), record.as_os_str()])),
        true,
    );
    // Without a Rumble Pak the motor write goes nowhere, and the recording
    // does not replay; nor does it with a Controller Pak.
    let stderr = expect(&dir, &["--cartridge".as_ref(), rom.as_os_str()], true);
    assert!(!stderr.contains(no_pad), "{stderr}");
    // A Rumble Pak whose motor the guest never starts stays still.
    let still = dir.join("still.z64");
    std::fs::write(&still, image()).unwrap();
    let stderr = expect(
        &dir,
        &[
            "--cartridge".as_ref(),
            "--rumble-pak".as_ref(),
            still.as_os_str(),
        ],
        true,
    );
    assert!(!stderr.contains(no_pad), "{stderr}");
    for extra in [
        &[][..],
        &[
            "--controller-pak".as_ref(),
            dir.join("controller.pak").as_os_str(),
        ],
    ] {
        let args = [
            &[
                "--cartridge".as_ref(),
                "--input".as_ref(),
                record.as_os_str(),
            ][..],
            extra,
            &[rom.as_os_str()],
        ]
        .concat();
        let stderr = expect(&dir, &args, false);
        assert!(stderr.contains("declares `start boot rumble`"), "{stderr}");
    }
}

fn refs(args: &[std::ffi::OsString]) -> Vec<&std::ffi::OsStr> {
    args.iter().map(AsRef::as_ref).collect()
}

#[test]
fn a_recording_replays_controller_connections() {
    let dir = out_dir("desktop-cartridge-ports");
    let z64 = image();
    let rom = dir.join("counter.z64");
    std::fs::write(&rom, &z64).unwrap();
    let path = |name: &str| dir.join(name);
    std::fs::write(
        path("ports.script"),
        "0 0x0000 0 0\n1 port 3 0x8000 10 -10\n2 port 3 none\n",
    )
    .unwrap();
    std::fs::write(path("alone.script"), "0 0x0000 0 0\n").unwrap();
    let run = |script: &str, record: Option<&str>, trace: &str| {
        let mut args: Vec<&std::ffi::OsStr> = vec!["--cartridge".as_ref()];
        let (script, trace) = (path(script), path(trace));
        let record = record.map(path);
        args.extend(["--input".as_ref(), script.as_os_str()]);
        args.extend(["--trace".as_ref(), trace.as_os_str()]);
        if let Some(record) = &record {
            args.extend(["--record".as_ref(), record.as_os_str()]);
        }
        args.push(rom.as_os_str());
        expect(&dir, &args, true);
        std::fs::read_to_string(trace).unwrap()
    };
    let digests = |trace: &str| -> Vec<String> {
        trace
            .lines()
            .map(|line| line.split(' ').nth(1).unwrap().to_owned())
            .collect()
    };
    let ports = run("ports.script", Some("ports.record"), "ports.trace");
    let program = pinch64_host::sha256_hex(&z64);
    assert_eq!(
        std::fs::read_to_string(path("ports.record")).unwrap(),
        format!(
            "program {program}\nstart boot\n0 0x0000 0 0\n1 port 3 0x8000 10 -10\n2 port 3 none\nend 3\n"
        )
    );
    // Controller 3 is in the machine only during field 1.
    let alone = run("alone.script", None, "alone.trace");
    let (ports_digests, alone_digests) = (digests(&ports), digests(&alone));
    assert_eq!(ports_digests[0], alone_digests[0]);
    assert_ne!(ports_digests[1], alone_digests[1]);
    // The recording replays to the same trace.
    assert_eq!(run("ports.record", None, "replay.trace"), ports);

    let reconnect = "0 none\n1 0x0000 0 0\n";
    std::fs::write(path("empty.script"), reconnect).unwrap();
    let empty = run("empty.script", Some("empty.record"), "empty.trace");
    assert_ne!(digests(&empty)[0], alone_digests[0]);
    assert_eq!(
        std::fs::read_to_string(path("empty.record")).unwrap(),
        format!("program {program}\nstart boot\n{reconnect}end 3\n")
    );
    assert_eq!(run("empty.record", None, "empty-replay.trace"), empty);
}

/// Hold controller 1 and connect controller `port`, both at rest, from the
/// first field.
fn connect(dir: &Path, port: usize) -> PathBuf {
    let script = dir.join(format!("port{port}.script"));
    std::fs::write(&script, format!("0 0x0000 0 0\n0 port {port} 0x0000 0 0\n")).unwrap();
    script
}

#[test]
fn controller_2_keeps_its_own_controller_pak_file() {
    let dir = out_dir("desktop-cartridge-port-pak");
    let rom = dir.join("pak2.z64");
    std::fs::write(
        &rom,
        build(Parts {
            count: false,
            fill: false,
            pak: true,
            rumble: false,
            repeat: false,
            channel: 1,
        }),
    )
    .unwrap();
    let script = connect(&dir, 2);
    let (pak, other) = (dir.join("player2.pak"), dir.join("player1.pak"));
    let record = dir.join("pak2.record");
    let mut named = std::ffi::OsString::from("2=");
    named.push(&pak);
    let with = |extra: &[&std::ffi::OsStr]| -> Vec<std::ffi::OsString> {
        [
            &[
                "--cartridge".as_ref(),
                "--input".as_ref(),
                script.as_os_str(),
            ][..],
            extra,
            &[rom.as_os_str()],
        ]
        .concat()
        .into_iter()
        .map(ToOwned::to_owned)
        .collect()
    };
    let counter = || std::fs::read(&pak).unwrap()[PAK_COUNTER];
    // A missing file is a new Pak, which the guest counts in through
    // controller 2; the recording names it.
    let first = with(&[
        "--port-controller-pak".as_ref(),
        named.as_os_str(),
        "--record".as_ref(),
        record.as_os_str(),
    ]);
    expect(&dir, &refs(&first), true);
    assert_eq!(counter(), 1);
    let blank = pinch64_host::sha256_hex(&[0; PAK_BYTES]);
    let recording = std::fs::read_to_string(&record).unwrap();
    assert_eq!(
        recording.lines().nth(1),
        Some(format!("start boot port 2 pak {blank}").as_str())
    );
    expect(
        &dir,
        &refs(&with(&[
            "--port-controller-pak".as_ref(),
            named.as_os_str(),
        ])),
        true,
    );
    assert_eq!(counter(), 2);
    // Controller 1's Pak is another file, which this guest never writes.
    expect(
        &dir,
        &refs(&with(&[
            "--controller-pak".as_ref(),
            other.as_os_str(),
            "--port-controller-pak".as_ref(),
            named.as_os_str(),
        ])),
        true,
    );
    assert_eq!(counter(), 3);
    assert!(!other.exists());
    // Without the option controller 2 has no Pak, and nothing is written.
    expect(&dir, &refs(&with(&[])), true);
    assert_eq!(counter(), 3);
    // A Pak the guest never writes is never written, though it is new.
    let unused = dir.join("player3.pak");
    let mut third = std::ffi::OsString::from("3=");
    third.push(&unused);
    expect(
        &dir,
        &refs(&with(&[
            "--port-controller-pak".as_ref(),
            named.as_os_str(),
            "--port-controller-pak".as_ref(),
            third.as_os_str(),
        ])),
        true,
    );
    assert_eq!(counter(), 4);
    assert!(!unused.exists());
    // The recording does not replay without that Pak.
    let stderr = expect(
        &dir,
        &[
            "--cartridge".as_ref(),
            "--input".as_ref(),
            record.as_os_str(),
            rom.as_os_str(),
        ],
        false,
    );
    assert!(
        stderr.contains("declares `start boot port 2 pak"),
        "{stderr}"
    );
    // No two options share a file, and no controller holds two Paks.
    let mut same = std::ffi::OsString::from("3=");
    same.push(dir.join(".").join("player2.pak"));
    for (extra, error) in [
        (
            vec![
                "--port-controller-pak".as_ref(),
                named.as_os_str(),
                "--port-controller-pak".as_ref(),
                same.as_os_str(),
            ],
            "each needs its own file",
        ),
        (
            vec![
                "--save".as_ref(),
                pak.as_os_str(),
                "--port-controller-pak".as_ref(),
                named.as_os_str(),
            ],
            "--save and --port-controller-pak 2 both name",
        ),
        (
            vec![
                "--port-controller-pak".as_ref(),
                named.as_os_str(),
                "--port-rumble-pak".as_ref(),
                "2".as_ref(),
            ],
            "controller 2 is given more than one Pak",
        ),
        (
            vec!["--port-controller-pak".as_ref(), "1=x.pak".as_ref()],
            "1 is not a controller port from 2 to 4",
        ),
        (
            vec!["--port-controller-pak".as_ref(), "02=x.pak".as_ref()],
            "02 is not a controller port from 2 to 4",
        ),
        (
            vec!["--port-controller-pak".as_ref(), "2=".as_ref()],
            "expected a file after PORT=",
        ),
        (
            vec!["--port-controller-pak".as_ref(), "x.pak".as_ref()],
            "expected PORT=FILE",
        ),
        (
            vec!["--port-rumble-pak".as_ref(), "5".as_ref()],
            "invalid value '5'",
        ),
    ] {
        let stderr = expect(&dir, &refs(&with(&extra)), false);
        assert!(stderr.contains(error), "{stderr}");
    }
    assert_eq!(counter(), 4);
}

#[test]
fn a_rumble_pak_in_controller_3_names_that_controller() {
    let dir = out_dir("desktop-cartridge-port-rumble");
    let rom = dir.join("rumble3.z64");
    std::fs::write(
        &rom,
        build(Parts {
            count: false,
            fill: false,
            pak: false,
            rumble: true,
            repeat: false,
            channel: 2,
        }),
    )
    .unwrap();
    let script = connect(&dir, 3);
    let record = dir.join("rumble3.record");
    let no_pad = "the Rumble Pak motor runs, but controller 3 has no gamepad to vibrate";
    let stderr = expect(
        &dir,
        &[
            "--cartridge".as_ref(),
            "--port-rumble-pak".as_ref(),
            "3".as_ref(),
            "--input".as_ref(),
            script.as_os_str(),
            "--record".as_ref(),
            record.as_os_str(),
            rom.as_os_str(),
        ],
        true,
    );
    assert_eq!(stderr.matches(no_pad).count(), 1, "{stderr}");
    assert!(!stderr.contains("controller 1 has no gamepad"), "{stderr}");
    let recording = std::fs::read_to_string(&record).unwrap();
    assert_eq!(recording.lines().nth(1), Some("start boot port 3 rumble"));
    // Controller 1's Rumble Pak does not answer for controller 3, and a
    // Pak in an empty port does not answer at all.
    for args in [
        vec![
            "--cartridge".as_ref(),
            "--rumble-pak".as_ref(),
            "--input".as_ref(),
            script.as_os_str(),
            rom.as_os_str(),
        ],
        vec![
            "--cartridge".as_ref(),
            "--port-rumble-pak".as_ref(),
            "3".as_ref(),
            rom.as_os_str(),
        ],
    ] {
        let stderr = expect(&dir, &args, true);
        assert!(!stderr.contains("has no gamepad to vibrate"), "{stderr}");
    }
}

#[test]
fn a_port_pak_file_that_cannot_be_written_fails_the_session() {
    // Controller 2's Pak file with its temporary path blocked: the failure is
    // reported once during the fields and again at exit, the file is kept,
    // and the session fails.
    let dir = out_dir("desktop-cartridge-port-pak-blocked");
    let rom = dir.join("pak2.z64");
    std::fs::write(
        &rom,
        build(Parts {
            count: false,
            fill: false,
            pak: true,
            rumble: false,
            repeat: false,
            channel: 1,
        }),
    )
    .unwrap();
    let script = connect(&dir, 2);
    let pak = dir.join("player2.pak");
    std::fs::write(&pak, vec![0; PAK_BYTES]).unwrap();
    std::fs::create_dir(pak.with_added_extension("partial")).unwrap();
    let mut named = std::ffi::OsString::from("2=");
    named.push(&pak);
    let output = desktop(
        &dir,
        &[
            "--cartridge".as_ref(),
            "--input".as_ref(),
            script.as_os_str(),
            "--port-controller-pak".as_ref(),
            named.as_os_str(),
            rom.as_os_str(),
        ],
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert_eq!(
        stderr
            .matches("cannot write the Controller Pak of controller 2")
            .count(),
        2,
        "{stderr}"
    );
    assert_eq!(std::fs::read(&pak).unwrap(), vec![0; PAK_BYTES]);
}

#[test]
fn trace_cannot_truncate_a_cartridge_through_an_alias() {
    let dir = out_dir("desktop-trace-alias");
    let rom = dir.join("counter.z64");
    let bytes = image();
    std::fs::write(&rom, &bytes).unwrap();
    let trace = dir.join("trace.jsonl");
    std::fs::hard_link(&rom, &trace).unwrap();
    let output = desktop(
        &dir,
        &[
            "--cartridge".as_ref(),
            "--trace".as_ref(),
            trace.as_os_str(),
            rom.as_os_str(),
        ],
    );
    assert!(
        std::fs::read(&rom).unwrap() == bytes,
        "trace changed the cartridge"
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("--trace"));
}

/// Transfer Pak frames for controller 1, after a status request: power on,
/// bank 0, access mode, the MBC's RAM enable, bank 2 (Game Boy 0x8000), then
/// a read and a write of the block at window 0xE000 (Game Boy 0xA000, the
/// first bytes of cartridge RAM).
const GB_FRAMES: u32 = 0x1000;
const GB_REPLY: u32 = 0x1400;
const GB_RAM_BYTES: usize = 0x2000;
const GB_CLOCK_BYTES: usize = 48;

// libdragon `joybus_accessory_calculate_addr_checksum`.
fn checksummed(address: u16) -> [u8; 2] {
    const XOR: [u16; 16] = [
        0x00, 0x00, 0x00, 0x00, 0x00, 0x15, 0x1f, 0x0b, 0x16, 0x19, 0x07, 0x0e, 0x1c, 0x0d, 0x1a,
        0x01,
    ];
    let checksum = (5..16)
        .filter(|bit| address >> bit & 1 != 0)
        .fold(0, |checksum, bit| checksum ^ XOR[bit]);
    (address | checksum & 0x1f).to_be_bytes()
}

fn tpak_write(address: u16, fill: u8) -> Vec<u32> {
    let mut packet = [fill; 37];
    let [high, low] = checksummed(address);
    packet[..5].copy_from_slice(&[35, 1, 3, high, low]);
    pif_frame(0, &packet, 1)
}

/// A guest that adds one to the first byte of its Game Boy cartridge's RAM
/// through controller 1's Transfer Pak, then idles.
fn game_boy_counter() -> Vec<u8> {
    let frame = |index: u32| GB_FRAMES + 0x40 * index;
    let (read, write) = (frame(6), frame(7));
    let mut code = Vec::new();
    for index in 0..6 {
        code.extend(pif_exchange(frame(index), GB_REPLY));
    }
    code.extend(pif_exchange(read, GB_REPLY));
    code.extend([
        0x3c0d_a000,                  // t5 = uncached RDRAM
        0x91ae_0000 | (GB_REPLY + 5), // lbu t6, the block's first byte
        0x25ce_0001,                  // addiu t6, t6, 1
        0xa1ae_0000 | (write + 5),    // sb t6, into the write frame
    ]);
    code.extend(pif_exchange(write, GB_REPLY));
    code.extend(vi_ntsc(FB));
    code.extend([0x1000_ffff, 0]); // idle
    assert!(0x400 + 4 * code.len() as u32 <= GB_FRAMES);
    code.resize(((GB_FRAMES - 0x400) / 4) as usize, 0);
    code.extend(pif_frame(0, &[1, 3, 0], 3));
    code.extend(tpak_write(0x8000, 0x84)); // power
    code.extend(tpak_write(0xa000, 0)); // bank 0
    code.extend(tpak_write(0xb000, 1)); // access mode
    code.extend(tpak_write(0xc000, 0x0a)); // Game Boy 0x0000: RAM enable
    code.extend(tpak_write(0xa000, 2)); // bank 2
    let [high, low] = checksummed(0xe000);
    code.extend(pif_frame(0, &[3, 33, 2, high, low], 33));
    code.extend(tpak_write(0xe000, 0));
    code.resize(((GB_REPLY + 0x40 - 0x400) / 4) as usize, 0);
    rom(code)
}

/// A 32 KiB Game Boy image: MBC3 with a timer, 8 KiB of RAM and a battery.
fn game_boy_rom() -> Vec<u8> {
    let mut rom = vec![0; 0x8000];
    rom[0x147] = 0x10;
    rom[0x149] = 2;
    rom
}

/// A clock footer in the shared BGB/SameBoy layout.
fn clock_footer(registers: [u8; 5], written_at: u64) -> Vec<u8> {
    let mut footer: Vec<u8> = [registers, registers]
        .concat()
        .into_iter()
        .flat_map(|register| u32::from(register).to_le_bytes())
        .collect();
    footer.extend(written_at.to_le_bytes());
    footer
}

#[test]
fn a_transfer_pak_keeps_its_game_boy_save_and_clock() {
    let dir = out_dir("desktop-cartridge-transfer-pak");
    let (rom, game_boy) = (dir.join("tpak.z64"), dir.join("cart.gb"));
    std::fs::write(&rom, game_boy_counter()).unwrap();
    std::fs::write(&game_boy, game_boy_rom()).unwrap();
    let save = dir.join("cart.sav");
    let record = dir.join("tpak.record");
    let run = |extra: &[&std::ffi::OsStr], success: bool| {
        let args = [
            &[
                "--cartridge".as_ref(),
                "--transfer-pak".as_ref(),
                game_boy.as_os_str(),
                "--game-boy-save".as_ref(),
                save.as_os_str(),
            ][..],
            extra,
            &[rom.as_os_str()],
        ]
        .concat();
        expect(&dir, &args, success)
    };
    // A missing save is a new cartridge RAM, which the guest counts in; the
    // file gets the RAM and a clock that has not reached a second.
    run(&["--record".as_ref(), record.as_os_str()], true);
    let bytes = std::fs::read(&save).unwrap();
    assert_eq!(bytes.len(), GB_RAM_BYTES + GB_CLOCK_BYTES);
    assert_eq!(bytes[0], 1);
    assert!(bytes[1..GB_RAM_BYTES].iter().all(|&byte| byte == 0));
    assert!(
        bytes[GB_RAM_BYTES..GB_RAM_BYTES + 40]
            .iter()
            .all(|&byte| byte == 0)
    );
    assert_ne!(&bytes[GB_RAM_BYTES + 40..], &[0; 8]);
    let gb_rom = pinch64_host::sha256_hex(&game_boy_rom());
    let recording = std::fs::read_to_string(&record).unwrap();
    assert_eq!(
        recording.lines().nth(1),
        Some(format!("start boot transfer {gb_rom}").as_str())
    );
    // A saved clock comes back as it was: halted on day 0x123 at 04:05:06.
    let mut bytes = bytes[..GB_RAM_BYTES].to_vec();
    let registers = [6, 5, 4, 0x23, 0x41];
    bytes.extend(clock_footer(registers, 1));
    std::fs::write(&save, &bytes).unwrap();
    let start = pinch64_host::sha256_hex(&bytes);
    run(&["--record".as_ref(), record.as_os_str()], true);
    let after = std::fs::read(&save).unwrap();
    assert_eq!(after[0], 2);
    assert_eq!(
        after[GB_RAM_BYTES..GB_RAM_BYTES + 40],
        clock_footer(registers, 0)[..40]
    );
    let recording = std::fs::read_to_string(&record).unwrap();
    assert_eq!(
        recording.lines().nth(1),
        Some(format!("start boot transfer {gb_rom} gbsave {start}").as_str())
    );
    // That recording replays only with the same Game Boy save.
    let stderr = expect(
        &dir,
        &[
            "--cartridge".as_ref(),
            "--input".as_ref(),
            record.as_os_str(),
            "--transfer-pak".as_ref(),
            game_boy.as_os_str(),
            "--game-boy-save".as_ref(),
            save.as_os_str(),
            rom.as_os_str(),
        ],
        false,
    );
    assert!(stderr.contains("declares `start boot transfer"), "{stderr}");
    // Without --game-boy-save the change is reported and not kept.
    let stderr = expect(
        &dir,
        &[
            "--cartridge".as_ref(),
            "--transfer-pak".as_ref(),
            game_boy.as_os_str(),
            rom.as_os_str(),
        ],
        true,
    );
    assert!(
        stderr.contains(
            "the guest changed its Game Boy save; without --game-boy-save it is not kept"
        ),
        "{stderr}"
    );
    assert_eq!(std::fs::read(&save).unwrap(), after);
}

#[test]
fn transfer_paks_in_other_controllers_keep_their_own_files() {
    let dir = out_dir("desktop-cartridge-port-transfer-pak");
    let (rom, game_boy) = (dir.join("tpak.z64"), dir.join("cart.gb"));
    std::fs::write(&rom, game_boy_counter()).unwrap();
    std::fs::write(&game_boy, game_boy_rom()).unwrap();
    let mut cartridge = std::ffi::OsString::from("3=");
    cartridge.push(&game_boy);
    let unused = dir.join("three.sav");
    let mut third = std::ffi::OsString::from("3=");
    third.push(&unused);
    // Controller 3's cartridge is never addressed: its new save, whose clock
    // has not counted a second, is not written.
    expect(
        &dir,
        &[
            "--cartridge".as_ref(),
            "--port-transfer-pak".as_ref(),
            cartridge.as_os_str(),
            "--port-game-boy-save".as_ref(),
            third.as_os_str(),
            rom.as_os_str(),
        ],
        true,
    );
    assert!(!unused.exists());
    let short = dir.join("short.gb");
    std::fs::write(&short, &game_boy_rom()[..0x4000]).unwrap();
    let wrong = dir.join("wrong.sav");
    std::fs::write(&wrong, [0; GB_RAM_BYTES + 1]).unwrap();
    let mut second = std::ffi::OsString::from("2=");
    second.push(&unused);
    for (extra, error) in [
        (
            vec![
                "--port-transfer-pak".as_ref(),
                cartridge.as_os_str(),
                "--port-game-boy-save".as_ref(),
                second.as_os_str(),
            ],
            "--port-game-boy-save 2 needs --port-transfer-pak 2",
        ),
        (
            vec![
                "--port-transfer-pak".as_ref(),
                cartridge.as_os_str(),
                "--port-game-boy-save".as_ref(),
                third.as_os_str(),
                "--port-game-boy-save".as_ref(),
                third.as_os_str(),
            ],
            "controller 3 is given more than one Game Boy save",
        ),
        (
            vec![
                "--port-transfer-pak".as_ref(),
                cartridge.as_os_str(),
                "--port-rumble-pak".as_ref(),
                "3".as_ref(),
            ],
            "controller 3 is given more than one Pak",
        ),
        (
            vec!["--transfer-pak".as_ref(), short.as_os_str()],
            "cannot insert the Game Boy cartridge",
        ),
        (
            vec![
                "--transfer-pak".as_ref(),
                game_boy.as_os_str(),
                "--game-boy-save".as_ref(),
                wrong.as_os_str(),
            ],
            "8192 bytes of RAM, optionally followed by a 48- or 44-byte clock, not 8193 bytes",
        ),
        (
            vec![
                "--transfer-pak".as_ref(),
                game_boy.as_os_str(),
                "--game-boy-save".as_ref(),
                game_boy.as_os_str(),
            ],
            "--transfer-pak and --game-boy-save both name",
        ),
        (
            vec![
                "--transfer-pak".as_ref(),
                game_boy.as_os_str(),
                "--rumble-pak".as_ref(),
            ],
            "cannot be used with",
        ),
    ] {
        let args = [&["--cartridge".as_ref()][..], &extra, &[rom.as_os_str()]].concat();
        let stderr = expect(&dir, &args, false);
        assert!(stderr.contains(error), "{stderr}");
    }
    assert_eq!(
        std::fs::read(&wrong).unwrap(),
        vec![0; GB_RAM_BYTES + 1],
        "a refused save is kept"
    );
}

/// The counting image with a cartridge clock declared in its ED header.
fn clock_image() -> Vec<u8> {
    let mut rom = image();
    rom[0x3f] |= 1;
    rom
}

/// Runs the adapter with its local time zone set to UTC, which the clock
/// then starts from.
fn utc_desktop(dir: &Path, args: &[&std::ffi::OsStr], success: bool) -> String {
    let mut command = Command::new(env!("CARGO_BIN_EXE_pinch64-desktop"));
    command.env("TZ", "UTC");
    let output = desktop_in(command, dir, args);
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert_eq!(output.status.success(), success, "{stderr}");
    stderr
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

/// The time block of a new clock started at Unix time `start` in UTC.
fn utc_time(start: i64) -> [u8; 8] {
    pinch64_host::cartridge_clock::mount(
        None,
        Some(pinch64_host::cartridge_clock::WallClock {
            unix_seconds: start,
            utc_offset_seconds: 0,
        }),
    )
    .unwrap()
    .time
}

/// Whether `time` is the clock time at some second from `from` to `to`.
fn time_between(time: &[u8], from: i64, to: i64) -> bool {
    (from..=to).any(|second| utc_time(second) == time)
}

#[test]
fn the_clock_file_starts_at_local_time_and_counts_the_time_between_launches() {
    let dir = out_dir("desktop-cartridge-clock");
    let rom = dir.join("clock.z64");
    std::fs::write(&rom, clock_image()).unwrap();
    let clock = dir.join("clock.rtc");
    let args: [&std::ffi::OsStr; 4] = [
        "--cartridge".as_ref(),
        "--clock".as_ref(),
        clock.as_os_str(),
        rom.as_os_str(),
    ];

    // A new clock starts at local time and is written after the first field.
    let before = now();
    utc_desktop(&dir, &args, true);
    let after = now();
    let bytes = std::fs::read(&clock).unwrap();
    assert_eq!(bytes.len(), 32);
    assert_eq!(bytes[..16], [0; 16], "running and unlocked");
    assert!(time_between(&bytes[16..24], before, after), "{bytes:02x?}");
    let written = u64::from_be_bytes(bytes[24..].try_into().unwrap()) as i64;
    assert!((before..=after).contains(&written));

    // A file written an hour ago counts that hour on.
    let mut old = bytes.clone();
    old[16..24].copy_from_slice(&utc_time(1_797_174_245));
    old[24..].copy_from_slice(&((now() - 3600) as u64).to_be_bytes());
    std::fs::write(&clock, &old).unwrap();
    utc_desktop(&dir, &args, true);
    let bytes = std::fs::read(&clock).unwrap();
    assert!(
        time_between(&bytes[16..24], 1_797_174_245 + 3600, 1_797_174_245 + 3605),
        "{bytes:02x?}"
    );

    // Without the option the clock runs from local time and nothing is
    // reported, since the guest wrote no block.
    let stderr = utc_desktop(&dir, &["--cartridge".as_ref(), rom.as_os_str()], true);
    assert!(!stderr.contains("clock"), "{stderr}");

    // A cartridge without a clock refuses the option.
    let plain = dir.join("plain.z64");
    std::fs::write(&plain, image()).unwrap();
    let stderr = utc_desktop(
        &dir,
        &[
            "--cartridge".as_ref(),
            "--clock".as_ref(),
            clock.as_os_str(),
            plain.as_os_str(),
        ],
        false,
    );
    assert!(
        stderr.contains("has no cartridge clock; omit --clock"),
        "{stderr}"
    );
    // So does a file of another length, which is kept.
    std::fs::write(&clock, [0; 31]).unwrap();
    let stderr = utc_desktop(&dir, &args, false);
    assert!(
        stderr.contains("a cartridge clock file holds 32 bytes, not 31"),
        "{stderr}"
    );
    assert_eq!(std::fs::read(&clock).unwrap(), [0; 31]);
}

#[test]
fn a_recording_names_its_boot_clock_and_a_replay_starts_from_it() {
    let dir = out_dir("desktop-cartridge-clock-replay");
    let z64 = clock_image();
    let rom = dir.join("clock.z64");
    std::fs::write(&rom, &z64).unwrap();
    let clock = dir.join("clock.rtc");
    let mut old = vec![0; 32];
    // Block 1 holds game data, which the replay's clock carries too.
    old[8..16].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
    old[16..24].copy_from_slice(&utc_time(1_797_174_245));
    old[24..].copy_from_slice(&((now() - 60) as u64).to_be_bytes());
    std::fs::write(&clock, &old).unwrap();
    let input = dir.join("input.script");
    std::fs::write(&input, "0 0x8800 32 -16\n").unwrap();
    let recorded = dir.join("recorded.script");
    utc_desktop(
        &dir,
        &[
            "--cartridge".as_ref(),
            "--clock".as_ref(),
            clock.as_os_str(),
            "--input".as_ref(),
            input.as_os_str(),
            "--record".as_ref(),
            recorded.as_os_str(),
            rom.as_os_str(),
        ],
        true,
    );
    let script = std::fs::read_to_string(&recorded).unwrap();
    let start = script.lines().nth(1).unwrap();
    let blocks = start
        .strip_prefix("start boot clock ")
        .expect("the start names the clock");
    assert_eq!(blocks.len(), 48);
    assert!(
        blocks.starts_with(&format!("{}0102030405060708", "00".repeat(8))),
        "{start}"
    );
    let time: Vec<u8> = (0..8)
        .map(|i| u8::from_str_radix(&blocks[32 + 2 * i..34 + 2 * i], 16).unwrap())
        .collect();
    assert!(
        time_between(&time, 1_797_174_245 + 60, 1_797_174_245 + 65),
        "{start}"
    );
    // Later, with or without the clock file, the replay boots that clock:
    // the start matches although the file now says another time, and with
    // the file it then holds the replayed clock.
    let replayed = dir.join("replayed.script");
    let mut other = vec![0; 32];
    other[16..24].copy_from_slice(&utc_time(2_000_000_000));
    other[24..].copy_from_slice(&(now() as u64).to_be_bytes());
    std::fs::write(&clock, &other).unwrap();
    for with_file in [true, false] {
        let mut args: Vec<&std::ffi::OsStr> = vec![
            "--cartridge".as_ref(),
            "--input".as_ref(),
            recorded.as_os_str(),
            "--record".as_ref(),
            replayed.as_os_str(),
        ];
        if with_file {
            args.extend(["--clock".as_ref(), clock.as_os_str()]);
        }
        args.push(rom.as_os_str());
        let stderr = utc_desktop(&dir, &args, true);
        assert_eq!(std::fs::read_to_string(&replayed).unwrap(), script);
        if with_file {
            assert_eq!(std::fs::read(&clock).unwrap()[16..24], time, "{start}");
        } else {
            // The recorded block 1 is the baseline, not the local-time clock's
            // zeros: the guest wrote nothing, so nothing is reported.
            assert!(!stderr.contains("cartridge clock"), "{stderr}");
        }
    }
}
