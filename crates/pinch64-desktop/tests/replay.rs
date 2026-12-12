// SPDX-License-Identifier: GPL-3.0-or-later

//! M1-05: one recorded input sequence replayed through both PC adapters, the
//! desktop binary (through SDL's offscreen video and dummy audio drivers) and the
//! libretro core (through its C entry points, driven here as a frontend would).
//! The Android adapter's JNI-free [`pinch64_android::Instance`] (M1-04) replays
//! it too, on this host: this covers its adapter logic, not Android.
//!
//! Each adapter writes a trace in `pinch64-host`'s format: per guest field, the
//! canonical state digest, the new scanout's pixels and the delivered PCM. The
//! traces must agree field by field, from a fresh load and after restoring state
//! saved by any adapter into any other. The fixture README
//! (cases/m1-input-video-audio/README.md), not a run, gives the images and the
//! PCM the trace must contain.

use pinch64_core::ControllerState;
use pinch64_host::{self as host, Session, script};
use pinch64_libretro::retro;
use std::ffi::{c_char, c_uint, c_void};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard};

const PROGRAM: &[u8] = include_bytes!("../../../cases/m1-input-video-audio/program.bin");
const FIELDS: u64 = 8;
/// The fixture's two controller states, from fields 0 and 1.
const INPUT: &str = "0 0x8800 32 -16\n1 0x4021 0 127\n";
/// Restore point: the boundary before this field.
const SPLIT: u64 = 3;

fn program_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../cases/m1-input-video-audio/program.bin")
}

fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("replay");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

/// Run the desktop binary and return its trace.
fn desktop(name: &str, args: &[&str], paths: &[(&str, &Path)]) -> String {
    let trace = scratch(&format!("{name}.trace"));
    let mut command = Command::new(env!("CARGO_BIN_EXE_pinch64-desktop"));
    command
        .env("SDL_VIDEO_DRIVER", "offscreen")
        // A host's own gamepads stay out of the run.
        .env("SDL_GAMECONTROLLER_IGNORE_DEVICES_EXCEPT", "0x0000/0x0000")
        .env("SDL_AUDIO_DRIVER", "dummy")
        .args(["--scale", "1", "--no-pacing"])
        .args(args)
        .arg("--trace")
        .arg(&trace);
    for (flag, path) in paths {
        command.arg(flag).arg(path);
    }
    let output = command.arg(program_path()).output().unwrap();
    assert!(
        output.status.success(),
        "{name}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    std::fs::read_to_string(trace).unwrap()
}

/// The first differing field, for a readable failure.
fn assert_same(left: &str, right: &str, what: &str) {
    for (a, b) in left.lines().zip(right.lines()) {
        assert_eq!(a, b, "{what}: first mismatch");
    }
    assert_eq!(
        left.lines().count(),
        right.lines().count(),
        "{what}: field count"
    );
}

fn tail(trace: &str, from: u64) -> String {
    trace
        .lines()
        .skip(from as usize)
        .map(|line| format!("{line}\n"))
        .collect()
}

// The libretro side. The core keeps one instance in process globals, as
// libretro specifies, so its runs are serialized.

unsafe extern "C" {
    fn retro_set_environment(callback: Option<unsafe extern "C" fn(c_uint, *mut c_void) -> bool>);
    fn retro_set_video_refresh(
        callback: Option<unsafe extern "C" fn(*const c_void, c_uint, c_uint, usize)>,
    );
    fn retro_set_audio_sample_batch(
        callback: Option<unsafe extern "C" fn(*const i16, usize) -> usize>,
    );
    fn retro_set_input_poll(callback: Option<unsafe extern "C" fn()>);
    fn retro_set_input_state(
        callback: Option<unsafe extern "C" fn(c_uint, c_uint, c_uint, c_uint) -> i16>,
    );
    fn retro_init();
    fn retro_deinit();
    fn retro_load_game(game: *const GameInfo) -> bool;
    fn retro_unload_game();
    fn retro_run();
    fn retro_serialize_size() -> usize;
    fn retro_serialize(data: *mut c_void, size: usize) -> bool;
    fn retro_unserialize(data: *const c_void, size: usize) -> bool;
}

/// `struct retro_game_info` from libretro.h.
#[repr(C)]
struct GameInfo {
    path: *const c_char,
    data: *const c_void,
    size: usize,
    meta: *const c_char,
}

// libretro.h values used by this frontend.
const DEVICE_JOYPAD: c_uint = 1;
const DEVICE_ANALOG: c_uint = 5;
const INDEX_ANALOG_LEFT: c_uint = 0;
const INDEX_ANALOG_RIGHT: c_uint = 1;
const ID_ANALOG_X: c_uint = 0;
const ENVIRONMENT_SET_PIXEL_FORMAT: c_uint = 10;
const ENVIRONMENT_SET_INPUT_DESCRIPTORS: c_uint = 11;
const ENVIRONMENT_SET_SYSTEM_AV_INFO: c_uint = 32;

static INSTANCE: Mutex<()> = Mutex::new(());
static PAD: Mutex<retro::RetroPad> = Mutex::new(retro::RetroPad {
    buttons: 0,
    left_x: 0,
    left_y: 0,
    right_x: 0,
    right_y: 0,
});
static VIDEO: Mutex<Option<(u16, u16, Vec<u32>)>> = Mutex::new(None);
static AUDIO: Mutex<Vec<[i16; 2]>> = Mutex::new(Vec::new());

unsafe extern "C" fn environment(command: c_uint, _data: *mut c_void) -> bool {
    matches!(
        command,
        ENVIRONMENT_SET_PIXEL_FORMAT
            | ENVIRONMENT_SET_INPUT_DESCRIPTORS
            | ENVIRONMENT_SET_SYSTEM_AV_INFO
    )
}

/// Keeps the frame the core presents in a run. The core passes one every run,
/// the previous frame again after a field without a new scanout, which the
/// desktop trace records as `-`; the fixture scans out every field. A null
/// frame, which the core does not send, or no call leaves nothing.
unsafe extern "C" fn video(data: *const c_void, width: c_uint, height: c_uint, pitch: usize) {
    if data.is_null() {
        return;
    }
    let (width, height) = (width as usize, height as usize);
    let mut pixels = Vec::with_capacity(width * height);
    for row in 0..height {
        // SAFETY: the core passes `height` rows of `pitch` bytes, each holding
        // `width` XRGB8888 pixels.
        let line =
            unsafe { std::slice::from_raw_parts(data.cast::<u8>().add(row * pitch), width * 4) };
        pixels.extend(
            line.as_chunks::<4>()
                .0
                .iter()
                .map(|p| u32::from_ne_bytes(*p)),
        );
    }
    *VIDEO.lock().unwrap() = Some((width as u16, height as u16, pixels));
}

unsafe extern "C" fn audio(data: *const i16, frames: usize) -> usize {
    // SAFETY: the core passes `frames` interleaved stereo frames.
    let samples = unsafe { std::slice::from_raw_parts(data, frames * 2) };
    AUDIO
        .lock()
        .unwrap()
        .extend(samples.as_chunks::<2>().0.iter().copied());
    frames
}

unsafe extern "C" fn poll() {}

unsafe extern "C" fn input(port: c_uint, device: c_uint, index: c_uint, id: c_uint) -> i16 {
    let pad = *PAD.lock().unwrap();
    match (port, device, index) {
        (0, DEVICE_JOYPAD, _) => i16::from(pad.buttons & (1 << id) != 0),
        (0, DEVICE_ANALOG, INDEX_ANALOG_LEFT) if id == ID_ANALOG_X => pad.left_x,
        (0, DEVICE_ANALOG, INDEX_ANALOG_LEFT) => pad.left_y,
        (0, DEVICE_ANALOG, INDEX_ANALOG_RIGHT) if id == ID_ANALOG_X => pad.right_x,
        (0, DEVICE_ANALOG, INDEX_ANALOG_RIGHT) => pad.right_y,
        _ => 0,
    }
}

/// RetroPad input that the core maps to `state`; checked through the core's
/// own mapping, so an unrepresentable state fails instead of replaying wrongly.
fn retropad(state: ControllerState) -> retro::RetroPad {
    let buttons = retro::BUTTON_MAP
        .iter()
        .filter(|(_, bit, _)| state.buttons & bit != 0)
        .fold(0, |pad, (id, _, _)| pad | (1 << id));
    let c = |negative: u16, positive: u16| match (
        state.buttons & negative != 0,
        state.buttons & positive != 0,
    ) {
        (true, false) => i16::MIN,
        (false, true) => i16::MAX,
        _ => 0,
    };
    let pad = retro::RetroPad {
        buttons,
        left_x: i16::from(state.x) << 8,
        // libretro's Y axis points down; saturate so that -128 stays in range.
        left_y: (i16::from(state.y) << 8).saturating_neg(),
        right_x: c(0x0002, 0x0001),
        right_y: c(0x0008, 0x0004),
    };
    assert_eq!(
        retro::controller(pad),
        state,
        "RetroPad cannot express {state:?}"
    );
    pad
}

enum Step<'a> {
    /// Run fields with the script's input.
    Run(u64),
    /// Serialize, as a frontend's state save.
    Save,
    /// Unserialize this state, saved before the given field.
    Restore(&'a [u8], u64),
}

struct Libretro {
    trace: String,
    saved: Vec<Vec<u8>>,
    pcm: Vec<[i16; 2]>,
}

/// Drive the libretro core through `steps` with the script's input.
fn libretro(script: &script::Script, steps: &[Step]) -> Libretro {
    let _instance: MutexGuard<()> = INSTANCE.lock().unwrap_or_else(|e| e.into_inner());
    let mut probe = Session::load(PROGRAM).unwrap();
    let mut result = Libretro {
        trace: String::new(),
        saved: Vec::new(),
        pcm: Vec::new(),
    };
    let mut field = 0;
    // SAFETY: one frontend thread (INSTANCE) calling the entry points in
    // libretro's order with valid callbacks and buffers.
    unsafe {
        retro_set_environment(Some(environment));
        retro_set_video_refresh(Some(video));
        retro_set_audio_sample_batch(Some(audio));
        retro_set_input_poll(Some(poll));
        retro_set_input_state(Some(input));
        retro_init();
        let game = GameInfo {
            path: std::ptr::null(),
            data: PROGRAM.as_ptr().cast(),
            size: PROGRAM.len(),
            meta: std::ptr::null(),
        };
        assert!(retro_load_game(&raw const game));
        let serialize = || {
            let mut state = vec![0; retro_serialize_size()];
            assert!(retro_serialize(state.as_mut_ptr().cast(), state.len()));
            state
        };
        for step in steps {
            match step {
                Step::Run(count) => {
                    for _ in 0..*count {
                        *PAD.lock().unwrap() = retropad(script.ports_at(field)[0].unwrap());
                        retro_run();
                        let video = VIDEO.lock().unwrap().take();
                        let pcm = std::mem::take(&mut *AUDIO.lock().unwrap());
                        // The canonical digest of the serialized state, read
                        // through pinch64-host as the desktop adapter reads its own.
                        probe.restore_state(&serialize()).unwrap();
                        let line = host::trace_line(
                            field,
                            &probe.machine().state_digest(),
                            video
                                .as_ref()
                                .map(|(w, h, pixels)| (*w, *h, pixels.as_slice())),
                            &pcm,
                        );
                        result.trace.push_str(&line);
                        result.trace.push('\n');
                        result.pcm.extend(pcm);
                        field += 1;
                    }
                }
                Step::Save => result.saved.push(serialize()),
                Step::Restore(state, at) => {
                    assert!(retro_unserialize(state.as_ptr().cast(), state.len()));
                    field = *at;
                }
            }
        }
        retro_unload_game();
        retro_deinit();
    }
    result
}

/// Drive the Android adapter's instance with the script's input over fields
/// `from..to`, after restoring `state` when given (saved before field `from`).
/// Returns the trace and the state saved before `save_at`, if reached.
fn android(
    script: &script::Script,
    state: Option<&[u8]>,
    from: u64,
    to: u64,
    save_at: Option<u64>,
) -> (String, Option<Vec<u8>>) {
    let mut instance = pinch64_android::Instance::load(PROGRAM).unwrap();
    if let Some(state) = state {
        instance.restore_state(state).unwrap();
    }
    let mut trace = String::new();
    let mut saved = None;
    for field in from..to {
        if save_at == Some(field) {
            saved = Some(instance.save_state());
        }
        assert!(!matches!(
            instance.run_field(script.ports_at(field)[0].unwrap()),
            pinch64_android::Field::Halted(_)
        ));
        trace.push_str(&instance.trace_line(field));
        trace.push('\n');
    }
    (trace, saved)
}

/// The README framebuffer with the given top-left frame colour, as presented
/// XRGB8888 (5-to-8-bit expansion by bit replication).
fn readme_image(top_left: (u8, u8, u8)) -> String {
    let pixels: Vec<u8> = (0..240usize)
        .flat_map(|y| (0..320usize).map(move |x| (y, x)))
        .flat_map(|(y, x)| {
            let (r, g, b) = match (y < 120, x < 160) {
                (true, true) => top_left,
                (true, false) => (255, 0, 0),
                (false, true) => (0, 255, 0),
                (false, false) => (0, 0, 255),
            };
            ((u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)).to_le_bytes()
        })
        .collect();
    format!("320x240:{}", host::sha256_hex(&pixels))
}

#[test]
fn a_recorded_sequence_replays_identically_through_every_adapter() {
    // Record the fixture's input through the desktop adapter, then replay the
    // recording (which names the program and a fresh start) through each.
    let hand = scratch("hand.script");
    std::fs::write(&hand, INPUT).unwrap();
    let recorded = scratch("recorded.script");
    let frames = FIELDS.to_string();
    let first = desktop(
        "desktop-hand",
        &["--frames", &frames],
        &[("--input", &hand), ("--record", &recorded)],
    );
    let recording = std::fs::read_to_string(&recorded).unwrap();
    assert_eq!(
        recording,
        format!(
            "program {}\nstart fresh\n{INPUT}end {FIELDS}\n",
            host::sha256_hex(PROGRAM)
        )
    );
    // Asked for more fields than were recorded, the replay stops at the end,
    // and still takes the screenshot of its last field.
    let shot = scratch("replay-end.bmp");
    let _ = std::fs::remove_file(&shot);
    let replayed = desktop(
        "desktop-replay",
        &["--frames", &(FIELDS + 4).to_string()],
        &[("--input", &recorded), ("--screenshot", &shot)],
    );
    assert!(std::fs::metadata(&shot).unwrap().len() > 0);
    assert_same(&first, &replayed, "desktop recording vs its replay");

    let script = script::Script::parse(&recording).unwrap();
    let core = libretro(&script, &[Step::Run(FIELDS)]);
    assert_same(&replayed, &core.trace, "desktop vs libretro");
    let (android_trace, _) = android(&script, None, 0, FIELDS, None);
    assert_same(&replayed, &android_trace, "desktop vs Android adapter");

    // Independent anchors: the presented images are the README's frame-0
    // picture, then its frame-1 picture; the PCM is its square wave in order.
    let mut images: Vec<&str> = core
        .trace
        .lines()
        .map(|line| line.split(' ').nth(2).unwrap())
        .collect();
    images.dedup();
    assert_eq!(
        images,
        [readme_image((140, 0, 0)), readme_image((66, 0, 132))]
    );
    assert!(core.pcm.len() >= 1024);
    for (index, frame) in core.pcm.iter().enumerate() {
        let expected = if (index % 512) / 32 % 2 == 0 {
            [4096, 2048]
        } else {
            [-4096, -2048]
        };
        assert_eq!(*frame, expected, "PCM frame {index}");
    }
}

#[test]
fn state_saved_by_any_adapter_continues_identically_in_every_adapter() {
    let hand = scratch("split.script");
    std::fs::write(&hand, INPUT).unwrap();
    let script = script::Script::parse(INPUT).unwrap();
    let frames = FIELDS.to_string();
    let split = SPLIT.to_string();
    let rest = (FIELDS - SPLIT).to_string();

    // The uninterrupted run, saving state at the split.
    let desktop_state = scratch("desktop.state");
    let whole = desktop(
        "desktop-whole",
        &["--frames", &frames, "--save-state-at", &split],
        &[("--input", &hand), ("--state", &desktop_state)],
    );
    let continuation = tail(&whole, SPLIT);
    let desktop_state = std::fs::read(desktop_state).unwrap();

    // libretro: save at the split, run on, then load the state again in the
    // same instance and run the continuation a second time.
    let core = libretro(
        &script,
        &[Step::Run(SPLIT), Step::Save, Step::Run(FIELDS - SPLIT)],
    );
    assert_same(&whole, &core.trace, "desktop vs libretro, uninterrupted");
    let libretro_state = core.saved[0].clone();
    // The same state: libretro's is the desktop file zero-padded to a fixed size.
    assert_eq!(
        &libretro_state[..desktop_state.len()],
        desktop_state.as_slice()
    );
    assert!(
        libretro_state[desktop_state.len()..]
            .iter()
            .all(|&b| b == 0)
    );

    // The Android adapter: uninterrupted, and saving the same state.
    let (android_whole, android_state) = android(&script, None, 0, FIELDS, Some(SPLIT));
    assert_same(
        &whole,
        &android_whole,
        "desktop vs Android adapter, uninterrupted",
    );
    let android_state = android_state.unwrap();
    assert_eq!(android_state, desktop_state);

    let again = libretro(
        &script,
        &[
            Step::Run(FIELDS),
            Step::Restore(&libretro_state, SPLIT),
            Step::Run(FIELDS - SPLIT),
        ],
    );
    assert_same(
        &tail(&again.trace, FIELDS),
        &continuation,
        "libretro reload in place",
    );

    // Each adapter restores each adapter's state into a fresh instance.
    for (from, state) in [("desktop", &desktop_state), ("libretro", &libretro_state)] {
        let core = libretro(
            &script,
            &[Step::Restore(state, SPLIT), Step::Run(FIELDS - SPLIT)],
        );
        assert_same(
            &core.trace,
            &continuation,
            &format!("{from} state in libretro"),
        );
        let (resumed, _) = android(&script, Some(state), SPLIT, FIELDS, None);
        assert_same(
            &resumed,
            &continuation,
            &format!("{from} state in the Android adapter"),
        );

        let file = scratch(&format!("{from}-copy.state"));
        std::fs::write(&file, state).unwrap();
        let record = scratch(&format!("{from}-continuation.script"));
        let resumed = desktop(
            &format!("desktop-from-{from}"),
            &["--frames", &rest, "--from-field", &split],
            &[
                ("--restore", &file),
                ("--input", &hand),
                ("--record", &record),
            ],
        );
        assert_same(&resumed, &continuation, &format!("{from} state in desktop"));
        // The continuation's recording names its starting state and field.
        // Both files hold one state: libretro's zero padding is not part of
        // its identity.
        let recording = std::fs::read_to_string(record).unwrap();
        assert!(recording.contains(&format!(
            "start state {} {SPLIT}\n",
            host::sha256_hex(&desktop_state)
        )));
        assert!(recording.ends_with(&format!("end {FIELDS}\n")));
    }
}

#[test]
fn a_state_save_the_run_does_not_reach_is_an_error() {
    let state = scratch("unreached.state");
    let _ = std::fs::remove_file(&state);
    let run = |args: &[&str]| {
        let mut all = vec!["--state".as_ref(), state.as_os_str()];
        all.extend(args.iter().map(std::ffi::OsStr::new));
        run_desktop(&all)
    };
    // Beyond the last field run: the boundary before field 5 is never reached.
    let output = run(&["--frames", "4", "--save-state-at", "5"]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("no state was saved"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!state.exists());
    // The boundary after the last field is reached.
    assert!(
        run(&["--frames", "4", "--save-state-at", "4"])
            .status
            .success()
    );
    assert!(state.exists());

    // A replay whose recording ends before the run's first field is refused.
    let early = scratch("early-end.script");
    std::fs::write(&early, "0 0x0 0 0\nend 2\n").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_pinch64-desktop"))
        .env("SDL_VIDEO_DRIVER", "offscreen")
        // A host's own gamepads stay out of the run.
        .env("SDL_GAMECONTROLLER_IGNORE_DEVICES_EXCEPT", "0x0000/0x0000")
        .env("SDL_AUDIO_DRIVER", "dummy")
        .args([
            "--scale",
            "1",
            "--no-pacing",
            "--from-field",
            "4",
            "--restore",
        ])
        .arg(&state)
        .arg("--input")
        .arg(&early)
        .arg(program_path())
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("before this run's first field"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Runs the desktop binary on the fixture with SDL's offscreen video and
/// dummy audio.
fn run_desktop(args: &[&std::ffi::OsStr]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_pinch64-desktop"))
        .env("SDL_VIDEO_DRIVER", "offscreen")
        // A host's own gamepads stay out of the run.
        .env("SDL_GAMECONTROLLER_IGNORE_DEVICES_EXCEPT", "0x0000/0x0000")
        .env("SDL_AUDIO_DRIVER", "dummy")
        .args(["--scale", "1", "--no-pacing"])
        .args(args)
        .arg(program_path())
        .output()
        .unwrap()
}

#[cfg(unix)]
#[test]
fn a_state_saved_through_a_symlink_replaces_the_file_it_names() {
    let target = scratch("linked-target.state");
    let link = scratch("linked.state");
    let plain = scratch("unlinked.state");
    let _ = std::fs::remove_file(&link);
    std::fs::write(&target, b"an older state").unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    std::os::unix::fs::symlink(&target, &link).unwrap();
    for state in [&link, &plain] {
        let output = run_desktop(&[
            "--frames".as_ref(),
            "2".as_ref(),
            "--save-state-at".as_ref(),
            "2".as_ref(),
            "--state".as_ref(),
            state.as_os_str(),
        ]);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
    // The replaced target kept its mode.
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&target).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    // The same field's state, saved without a link.
    assert_eq!(
        std::fs::read(&target).unwrap(),
        std::fs::read(&plain).unwrap()
    );
    assert!(!target.with_added_extension("partial").exists());
    assert!(!link.with_added_extension("partial").exists());
}

#[test]
fn a_failed_state_write_leaves_no_temporary_file() {
    // A directory cannot be replaced by the saved file.
    let state = scratch("directory.state");
    std::fs::create_dir_all(&state).unwrap();
    let output = run_desktop(&[
        "--frames".as_ref(),
        "1".as_ref(),
        "--save-state-at".as_ref(),
        "1".as_ref(),
        "--state".as_ref(),
        state.as_os_str(),
    ]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(stderr.contains("cannot save state"), "{stderr}");
    assert!(state.is_dir());
    assert!(!state.with_added_extension("partial").exists());
}

#[test]
fn an_empty_replay_names_the_screenshot_it_did_not_take() {
    let script = scratch("empty.script");
    std::fs::write(&script, "end 0\n").unwrap();
    let shot = scratch("empty.bmp");
    let _ = std::fs::remove_file(&shot);
    let output = run_desktop(&[
        "--input".as_ref(),
        script.as_os_str(),
        "--screenshot".as_ref(),
        shot.as_os_str(),
    ]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert!(stderr.contains("no screenshot was taken"), "{stderr}");
    assert!(!shot.exists());
}

#[test]
fn the_diagnostic_ignores_lines_for_controllers_2_to_4_with_a_note() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("desktop-replay-ports");
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("ports.script");
    std::fs::write(&script, "0 0x0000 0 0\n0 port 2 0x8000 0 0\n").unwrap();
    let output = run_desktop(&[
        "--frames".as_ref(),
        "1".as_ref(),
        "--input".as_ref(),
        script.as_os_str(),
    ]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert!(
        stderr.contains("the diagnostic reads controller 1 only"),
        "{stderr}"
    );
}

#[test]
fn the_diagnostic_rejects_an_absent_first_controller_before_recording() {
    let script = scratch("absent.script");
    let record = scratch("absent.record");
    std::fs::write(&script, "1 none\nend 2\n").unwrap();
    std::fs::write(&record, "original").unwrap();
    let output = run_desktop(&[
        "--input".as_ref(),
        script.as_os_str(),
        "--record".as_ref(),
        record.as_os_str(),
    ]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(
        stderr.contains("an empty controller 1 requires --cartridge"),
        "{stderr}"
    );
    assert_eq!(std::fs::read_to_string(record).unwrap(), "original");
}
