// SPDX-License-Identifier: GPL-3.0-or-later

//! `--cartridge --control`: an agent drives SDL virtual gamepads through the
//! desktop's production gamepad path, over SDL's offscreen video and disk
//! audio drivers.
//!
//! The guest is libdragon's compatibility IPL3 followed by a hand-assembled
//! loop that reads all four controllers through one PIF frame and keeps the
//! PIF's reply in RDRAM, so each port's state is checked where the guest sees
//! it. Expected controller bytes come from N64brew's Joybus controller read
//! layout (A 0x8000 … C-right 0x0001, signed stick bytes, bit 7 of the
//! receive count for no response) and the desktop README's gamepad table, not
//! from the adapter's mapping code.

mod support;

use pinch64_host::sha256_hex;
use serde_json::{Value, json};
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use support::probe::*;
use support::{bmp_pixel, rom, store, vi_ntsc};

/// How long any one wait for the adapter may take.
const TIMEOUT: Duration = Duration::from_secs(60);

/// `--require-native-retirement` fails a native session whose guest work all
/// fell back to the reference interpreter, at its quit and in its exit
/// status, and passes one where generated code ran.
#[cfg(feature = "native-cpu")]
#[test]
fn requiring_native_retirement_fails_a_fallback_only_session() {
    let dir = out_dir("desktop-require-native");
    // The VI setup runs once from a cold instruction cache and the idle loop
    // is skipped, so the native engine never retires generated code.
    let fallback = rom([vi_ntsc(FB), vec![0x1000_ffff, 0]].concat());
    // A cached counting loop that the native engine compiles.
    let generated = probe_with_prefix(
        vec![
            0x3c08_8030, // lui t0, $8030
            0x2409_01f4, // addiu t1, zero, 500
            0x8d0a_0000, // loop: lw t2, 0(t0)
            0x254a_0001, // addiu t2, t2, 1
            0xad0a_0000, // sw t2, 0(t0)
            0x2529_ffff, // addiu t1, t1, -1
            0x1520_fffb, // bne t1, zero, loop
            0,           // delay slot
        ],
        false,
        false,
        0,
    );
    let required = ["--engine", "native", "--require-native-retirement"];
    for (name, image, extra, passes) in [
        ("fallback", &fallback, &required[..2], true),
        ("fallback-required", &fallback, &required[..], false),
        ("generated-required", &generated, &required[..], true),
    ] {
        let mut desktop = Desktop::launch(&dir, name, image, extra);
        let (mut client, _) = desktop.client();
        client.step(3);
        let execution = client.ok(json!({"op":"observe"}))["execution"].clone();
        assert_eq!(
            execution["native_retired"].as_u64().unwrap() > 0,
            name.starts_with("generated"),
            "{name}: {execution}"
        );
        assert!(
            execution["reference_retired"].as_u64().unwrap() > 0,
            "{name}: {execution}"
        );
        let reply = client.call(json!({ "op": "quit" }));
        assert_eq!(reply["ok"], passes, "{name}: {reply}");
        let log = desktop.wait_for_exit(if passes { 0 } else { 1 });
        if !passes {
            let error = reply["error"].as_str().unwrap();
            assert!(
                error.starts_with(
                    "--require-native-retirement: expected generated work, got 0 native retirements"
                ),
                "{reply}"
            );
            assert!(log.contains(error), "{log}");
        }
    }

    // An unattended run fails the same way.
    let rom = dir.join("frames.z64");
    std::fs::write(&rom, &fallback).unwrap();
    let mut command = Desktop::command(&dir, "frames");
    command
        .args(["--no-pacing", "--frames", "3"])
        .args(required)
        .arg(&rom);
    let mut desktop = Desktop::spawn(&dir, "frames", &mut command, false);
    let log = desktop.wait_for_status(1);
    assert!(
        log.contains("pinch64-desktop: --require-native-retirement: expected generated work"),
        "{log}"
    );

    // Without native execution, the requirement is an invalid command line.
    for engine in [&["--engine", "reference"][..], &[][..]] {
        let rom = dir.join("refused.z64");
        std::fs::write(&rom, &fallback).unwrap();
        let mut command = Desktop::command(&dir, "refused");
        command
            .arg("--control")
            .arg(dir.join("refused.control"))
            .args(engine)
            .arg("--require-native-retirement")
            .arg(&rom);
        let mut desktop = Desktop::spawn(&dir, "refused", &mut command, false);
        let log = desktop.wait_for_exit(2);
        assert!(log.contains("--require-native-retirement"), "{log}");
    }
}

#[cfg(all(feature = "rdp", feature = "native-cpu"))]
#[test]
fn native_control_runs_generated_code_in_the_rendered_session() {
    let image = probe_with_prefix(
        vec![
            0x3c08_8030, // lui t0, $8030
            0x2409_01f4, // addiu t1, zero, 500
            0xad00_0000, // sw zero, 0(t0)
            0x8d0a_0000, // loop: lw t2, 0(t0)
            0x254a_0001, // addiu t2, t2, 1
            0xad0a_0000, // sw t2, 0(t0)
            0x2529_ffff, // addiu t1, t1, -1
            0x1520_fffb, // bne t1, zero, loop
            0,           // delay slot
            0xbd15_0000, // cache Hit_Writeback_Invalidate_D, 0(t0)
        ],
        true,
        false,
        0,
    );
    let dir = out_dir("native-rendered-control");
    let mut expected = None;
    for engine in ["reference", "native"] {
        let trace = dir.join(format!("{engine}.trace"));
        let desktop = Desktop::launch(
            &dir,
            engine,
            &image,
            &["--engine", engine, "--trace", trace.to_str().unwrap()],
        );
        let (mut client, hello) = desktop.client();
        let initial = client.ok(json!({"op":"observe"}));
        assert_eq!(hello["engine"], engine);
        assert_eq!(initial["engine"], engine);
        if engine == "native" {
            assert_eq!(initial["execution"]["native_retired"], 0);
            assert_eq!(initial["execution"]["zero_retirement_entries"], 0);
            assert_eq!(initial["execution"]["changed_code"], 0);
        } else {
            assert!(initial.get("execution").is_none());
        }
        client.step(1);
        let field = client.ok(json!({"op":"observe"}));
        let after_pause = client.ok(json!({"op":"observe"}));
        assert_eq!(after_pause["field"], field["field"]);
        assert_eq!(after_pause["guest_ticks"], field["guest_ticks"]);
        client.step(2);
        let result = client.ok(json!({"op":"observe"}));
        assert_eq!(result["field"], 3);
        assert_eq!(result["image"], 3);
        let memory = client.ok(json!({"op":"read_memory","address":0x300000,"length":4}));
        assert_eq!(memory["bytes"], "000001f4");
        let color = client.ok(json!({"op":"read_memory","address":FB,"length":2}));
        assert_eq!(color["bytes"], "f801");
        if engine == "native" {
            let coverage = &result["execution"];
            assert_eq!(coverage["zero_retirement_entries"], 0);
            assert_eq!(coverage["fallback"]["compile_failure"], 0);
            assert_eq!(
                coverage["compile_failure"],
                coverage["fallback"]["compile_failure"]
            );
            assert!(coverage["fallback"]["unsupported_region"].is_u64());
            assert!(coverage["entries"].as_u64().unwrap() > 0, "{coverage}");
            assert!(
                coverage["native_retired"].as_u64().unwrap() > 0,
                "{coverage}"
            );
            assert!(
                coverage["reference_retired"].as_u64().unwrap() > 0,
                "{coverage}"
            );
        }
        desktop.quit(&mut client);
        let trace = std::fs::read(trace).unwrap();
        if let Some(expected) = &expected {
            assert_eq!(&trace, expected);
        } else {
            expected = Some(trace);
        }
    }
}

fn out_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A running `--control` session.
struct Desktop {
    child: Child,
    control: PathBuf,
    info: Value,
    stderr: PathBuf,
}

impl Desktop {
    fn launch(dir: &Path, name: &str, image: &[u8], extra: &[&str]) -> Self {
        Self::launch_paced(dir, name, image, &[&["--no-pacing"], extra].concat())
    }

    /// As `launch`, paced by guest time unless `extra` says otherwise.
    fn launch_paced(dir: &Path, name: &str, image: &[u8], extra: &[&str]) -> Self {
        Self::launch_with_stderr(dir, name, image, extra, false)
    }

    fn launch_with_stderr(
        dir: &Path,
        name: &str,
        image: &[u8],
        extra: &[&str],
        pipe_stderr: bool,
    ) -> Self {
        let rom = dir.join(format!("{name}.z64"));
        std::fs::write(&rom, image).unwrap();
        let control = dir.join(format!("{name}.control"));
        let mut command = Self::command(dir, name);
        command.arg("--control").arg(&control).args(extra).arg(&rom);
        let mut desktop = Self::spawn(dir, name, &mut command, pipe_stderr);
        desktop.info = Self::wait_for_control(&mut desktop);
        desktop
    }

    /// The control file's contents once `desktop` has written it.
    fn wait_for_control(desktop: &mut Self) -> Value {
        let started = Instant::now();
        loop {
            let text = std::fs::read_to_string(&desktop.control).unwrap_or_default();
            if let Ok(info) = serde_json::from_str::<Value>(&text) {
                return info;
            }
            if let Some(status) = desktop.child.try_wait().unwrap() {
                panic!("exited {status}: {}", desktop.log());
            }
            assert!(started.elapsed() < TIMEOUT, "no control file");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn command(dir: &Path, name: &str) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_pinch64-desktop"));
        command
            .env("SDL_VIDEO_DRIVER", "offscreen")
            // A host's own gamepads stay out of the run; virtual pads have
            // vendor and product 0, so they stay in.
            .env("SDL_GAMECONTROLLER_IGNORE_DEVICES_EXCEPT", "0x0000/0x0000")
            .env("SDL_AUDIO_DRIVER", "disk")
            .env(
                "SDL_AUDIO_DISK_OUTPUT_FILE",
                dir.join(format!("{name}.raw")),
            )
            .args(["--scale", "1", "--cartridge"])
            .stdin(Stdio::null());
        command
    }

    fn spawn(dir: &Path, name: &str, command: &mut Command, pipe_stderr: bool) -> Self {
        let stderr = dir.join(format!("{name}.stderr"));
        let stderr_output = if pipe_stderr {
            Stdio::piped()
        } else {
            Stdio::from(std::fs::File::create(&stderr).unwrap())
        };
        Self {
            child: command.stderr(stderr_output).spawn().unwrap(),
            control: dir.join(format!("{name}.control")),
            info: Value::Null,
            stderr,
        }
    }

    fn log(&self) -> String {
        std::fs::read_to_string(&self.stderr).unwrap_or_default()
    }

    /// A connection that has not said hello.
    fn connect(&self) -> Client {
        let stream = TcpStream::connect(self.info["address"].as_str().unwrap()).unwrap();
        stream.set_read_timeout(Some(TIMEOUT)).unwrap();
        Client {
            reader: BufReader::new(stream.try_clone().unwrap()),
            writer: stream,
            next: 0,
        }
    }

    /// A connection that said hello: its reply too.
    fn client(&self) -> (Client, Value) {
        let mut client = self.connect();
        let hello = client.ok(json!({ "op": "hello", "token": self.info["token"] }));
        (client, hello)
    }

    /// Quit through `client` and wait for a clean exit.
    fn quit(mut self, client: &mut Client) -> String {
        client.ok(json!({ "op": "quit" }));
        self.wait()
    }

    fn wait(&mut self) -> String {
        self.wait_for_exit(0)
    }

    fn wait_for_exit(&mut self, code: i32) -> String {
        let log = self.wait_for_status(code);
        assert!(!self.control.exists(), "the control file is removed");
        log
    }

    fn wait_for_status(&mut self, code: i32) -> String {
        let started = Instant::now();
        let status = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }
            assert!(started.elapsed() < TIMEOUT, "did not exit");
            std::thread::sleep(Duration::from_millis(20));
        };
        let log = self.log();
        assert_eq!(status.code(), Some(code), "{log}");
        log
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn startup_process(dir: &Path, name: &str, command: &mut Command) -> (Desktop, PathBuf) {
    let stdout = dir.join(format!("{name}.stdout"));
    command.stdout(std::fs::File::create(&stdout).unwrap());
    (Desktop::spawn(dir, name, command, false), stdout)
}

fn assert_startup_report(stdout: &str, outcome: &str, stage: &str) {
    assert!(stdout.ends_with('\n'), "{stdout:?}");
    assert_eq!(stdout.lines().count(), 1, "{stdout:?}");
    let report: Value = serde_json::from_str(stdout).unwrap();
    assert_eq!(
        report,
        json!({
            "format": "pinch64-desktop-startup",
            "version": 1,
            "outcome": outcome,
            "stage": stage,
            "requests_attempted": 0,
        })
    );
}

#[test]
fn startup_json_requires_control() {
    let dir = out_dir("desktop-startup-usage");
    let mut command = Desktop::command(&dir, "usage");
    command.arg("--startup-json").arg(dir.join("game.z64"));
    let (mut desktop, stdout) = startup_process(&dir, "usage", &mut command);
    let log = desktop.wait_for_exit(2);
    assert!(log.contains("--control"), "{log}");
    assert!(std::fs::read(stdout).unwrap().is_empty());
}

#[test]
fn control_gamepads_only_requires_control() {
    let dir = out_dir("desktop-gamepads-only-usage");
    let mut command = Desktop::command(&dir, "usage");
    command
        .arg("--control-gamepads-only")
        .arg(dir.join("game.z64"));
    let mut desktop = Desktop::spawn(&dir, "usage", &mut command, false);
    let log = desktop.wait_for_exit(2);
    assert!(log.contains("--control <FILE>"), "{log}");
}

#[test]
fn startup_json_reports_failures_before_control() {
    let dir = out_dir("desktop-startup-failures");
    let image = probe(false, false);
    let existing = b"endpoint owned by another session";
    let invalid_driver = "pinch64-test-invalid-video-driver";
    for (stage, cartridge, previous, video_driver, renderer) in [
        (
            "content",
            b"not a cartridge".as_slice(),
            None,
            "offscreen",
            "software",
        ),
        (
            "endpoint",
            image.as_slice(),
            Some(existing),
            "offscreen",
            "software",
        ),
        ("video", image.as_slice(), None, invalid_driver, "software"),
        ("video", image.as_slice(), None, "offscreen", invalid_driver),
    ] {
        let rom = dir.join(format!("{stage}.z64"));
        let control = dir.join(format!("{stage}.control"));
        std::fs::write(&rom, cartridge).unwrap();
        if let Some(previous) = previous {
            std::fs::write(&control, previous).unwrap();
        }
        let mut command = Desktop::command(&dir, stage);
        command
            .env("SDL_VIDEO_DRIVER", video_driver)
            .env("SDL_RENDER_DRIVER", renderer)
            .args(["--startup-json", "--control"])
            .arg(&control)
            .arg(&rom);
        let (mut desktop, stdout) = startup_process(&dir, stage, &mut command);
        let log = desktop.wait_for_status(1);
        assert_startup_report(&std::fs::read_to_string(stdout).unwrap(), "error", stage);
        if let Some(previous) = previous {
            assert_eq!(std::fs::read(control).unwrap(), previous.as_slice());
        } else {
            assert!(!control.exists(), "{log}");
        }
        if stage == "video" {
            assert!(log.contains("control: listening on"), "{log}");
        }
    }
}

#[test]
fn startup_json_is_ready_before_hello_and_written_once() {
    let dir = out_dir("desktop-startup-ready");
    let rom = dir.join("game.z64");
    let control = dir.join("game.control");
    std::fs::write(&rom, probe(false, false)).unwrap();
    let mut command = Desktop::command(&dir, "game");
    command
        .args(["--no-pacing", "--startup-json", "--control"])
        .arg(&control)
        .arg(&rom);
    let (mut desktop, stdout) = startup_process(&dir, "game", &mut command);
    let started = Instant::now();
    let report = loop {
        let report = std::fs::read_to_string(&stdout).unwrap();
        if report.ends_with('\n') {
            break report;
        }
        if let Some(status) = desktop.child.try_wait().unwrap() {
            panic!("exited {status}: {}", desktop.log());
        }
        assert!(started.elapsed() < TIMEOUT, "no startup report");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_startup_report(&report, "ready", "control");
    desktop.info = serde_json::from_str(&std::fs::read_to_string(&control).unwrap()).unwrap();
    let (mut client, _) = desktop.client();
    desktop.quit(&mut client);
    assert_eq!(std::fs::read_to_string(stdout).unwrap(), report);
}

struct Client {
    reader: BufReader<TcpStream>,
    writer: TcpStream,
    next: u64,
}

impl Client {
    fn disconnect(mut self) {
        // Wait for the server to close its side before reconnecting.
        self.writer.shutdown(std::net::Shutdown::Write).unwrap();
        assert_eq!(self.reader.read_line(&mut String::new()).unwrap(), 0);
    }

    fn call(&mut self, mut request: Value) -> Value {
        self.next += 1;
        request["id"] = json!(self.next);
        writeln!(self.writer, "{request}").unwrap();
        let reply = self.reply();
        assert_eq!(reply["id"], json!(self.next), "{reply}");
        reply
    }

    fn reply(&mut self) -> Value {
        let mut line = String::new();
        self.reader.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line:?}"))
    }

    fn ok(&mut self, request: Value) -> Value {
        let reply = self.call(request.clone());
        assert_eq!(reply["ok"], json!(true), "{request} -> {reply}");
        reply
    }

    fn error(&mut self, request: Value) -> String {
        let reply = self.call(request.clone());
        assert_eq!(reply["ok"], json!(false), "{request} -> {reply}");
        reply["error"].as_str().unwrap().to_owned()
    }

    fn attach(&mut self, pad: &str, port: u8) {
        let reply = self.ok(json!({ "op": "attach", "pad": pad, "port": port }));
        assert_eq!(reply["port"], json!(port), "{reply}");
    }

    fn step(&mut self, fields: u64) -> Value {
        let reply = self.ok(json!({ "op": "step", "fields": fields }));
        assert_eq!(reply["stop"], "fields", "{reply}");
        assert_eq!(reply["ran"], json!(fields));
        reply
    }

    /// Each channel's controller read as the guest last received it:
    /// `Some([buttons high, low, x, y])`, or `None` for no response.
    fn guest_ports(&mut self) -> [Option<[u8; 4]>; 4] {
        let reply = self.ok(json!({ "op": "read_memory", "address": REPLY, "length": 28 }));
        let hex = reply["bytes"].as_str().unwrap();
        let bytes: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();
        std::array::from_fn(|channel| {
            let packet = &bytes[channel * 7..channel * 7 + 7];
            assert_eq!((packet[0], packet[2]), (1, 1), "{packet:02x?}");
            match packet[1] & 0xc0 {
                0 => Some(packet[3..7].try_into().unwrap()),
                0x80 => None,
                _ => panic!("channel {channel}: {packet:02x?}"),
            }
        })
    }
}

/// A port as a step reports it.
fn port(buttons: u16, x: i8, y: i8) -> Value {
    json!({ "buttons": format!("0x{buttons:04x}"), "x": x, "y": y })
}

/// The same controller as the guest's read reply bytes.
fn read(buttons: u16, x: i8, y: i8) -> Option<[u8; 4]> {
    let [high, low] = buttons.to_be_bytes();
    Some([high, low, x as u8, y as u8])
}

#[test]
fn expanded_boot_records_its_memory_and_reaches_the_upper_bank() {
    let dir = out_dir("desktop-control-expanded");
    let recording = dir.join("expanded.script");
    let image = probe_with_prefix(
        vec![
            0x3c08_a060, // t0 = uncached RDRAM at 6 MiB
            0x3409_1234,
            0xad09_0000, // sw t1, 0(t0)
        ],
        cfg!(feature = "rdp"),
        false,
        0,
    );
    let desktop = Desktop::launch(
        &dir,
        "expanded",
        &image,
        &["--expansion-pak", "--record", recording.to_str().unwrap()],
    );
    let (mut client, hello) = desktop.client();
    assert_eq!(hello["start"], "start boot expansion-pak");
    client.step(3);
    let memory = client.ok(json!({"op":"read_memory","address":0x600000,"length":4}));
    assert_eq!(memory["bytes"], "00001234");
    if cfg!(feature = "rdp") {
        assert_eq!(hello["renderer"]["status"], "attached");
        let color = client.ok(json!({"op":"read_memory","address":FB,"length":2}));
        assert_eq!(color["bytes"], "f801");
    }
    desktop.quit(&mut client);
    let text = std::fs::read_to_string(recording).unwrap();
    assert_eq!(text.lines().nth(1), Some("start boot expansion-pak"));
    assert_eq!(text.lines().last(), Some("end 3"));
}

#[test]
fn four_virtual_pads_play_four_controllers_through_sdl() {
    let dir = out_dir("desktop-control-four");
    // Four replies take longer than the first partial VI field. This case
    // checks published guest bytes as well as the poll receipts at issue.
    let image = probe_with_prefix(pif_exchange(FRAMES, REPLY), false, false, 0);
    let desktop = Desktop::launch(&dir, "four", &image, &[]);
    let (mut client, hello) = desktop.client();
    assert_eq!(hello["field"], 0);
    assert_eq!(hello["start"], "start boot");
    assert_eq!(hello["cartridge"].as_str().unwrap().len(), 64);
    assert_eq!(hello["keyboard_controller"], true);
    // An empty port has every key, each null.
    assert_eq!(
        hello["ports"][1],
        json!({ "port": 2, "device": null, "path": null, "pad": null, "sdl": null, "rumble": null })
    );
    for (pad, port) in [("p1", 1), ("p2", 2), ("p3", 3), ("p4", 4)] {
        client.attach(pad, port);
    }
    let full = client.error(json!({ "op": "attach", "pad": "p5" }));
    assert!(full.contains("all four controller ports"), "{full}");
    let observed = client.ok(json!({ "op": "observe" }));
    assert_eq!(observed["keyboard_controller"], true);
    assert_eq!(observed.get("last_polls"), Some(&Value::Null));
    assert_eq!(observed["ports"][3]["pad"], "p4");
    assert_eq!(observed["ports"][3]["sdl"]["left_trigger"], 0);
    // An occupied port has the same keys as an empty one; an SDL virtual
    // pad has no device path.
    let keys = |port: &Value| {
        port.as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(keys(&observed["ports"][3]), keys(&hello["ports"][1]));
    assert_eq!(observed["ports"][3]["path"], Value::Null);
    assert_eq!(
        observed["pads"].as_object().unwrap().len(),
        4,
        "p5 was detached"
    );

    // Four different states, sent together for the next field.
    client.ok(json!({ "op": "set", "pads": {
        // A + Start, stick full right and full up (a diagonal).
        "p1": { "buttons": ["south", "start"], "left_x": 32767, "left_y": -32768,
                "right_trigger": 32766 },
        // B + L, Z just past half trigger, C-right just past half, stick
        // full left and down.
        "p2": { "buttons": ["west", "left_shoulder"], "left_trigger": 0x4001,
                "right_x": 0x4001, "left_x": -32768, "left_y": 32767, "right_trigger": 1 },
        // D-pad up and right + R, C-up past half; a trigger at exactly half
        // is not Z; a partial stick keeps its high byte.
        "p3": { "buttons": ["dpad_up", "dpad_right", "right_shoulder"],
                "right_y": -0x4001, "left_trigger": 0x4000, "right_trigger": 16383,
                "left_x": 0x2080, "left_y": 0x1000 },
        // Unmapped buttons and the right trigger: a connected, neutral pad.
        "p4": { "buttons": ["east", "north", "back", "guide", "left_stick", "right_stick"],
                "right_trigger": 32767, "right_x": 0x4000 },
    }}));
    let expected = [
        (0x9000, 127, 127),
        (0x6021, -128, -128),
        (0x0918, 0x20, -0x10),
        (0x0000, 0, 0),
    ];
    let step = client.step(1);
    let field = &step["fields"][0];
    assert_eq!(field["field"], 0);
    assert_eq!(field["focus"], true, "the offscreen window has focus");
    assert_eq!(field.get("pacing"), Some(&Value::Null)); // --no-pacing
    let polls = field["polls"].as_array().expect("poll receipts");
    assert_eq!(polls.len(), 4);
    for (index, (buttons, x, y)) in expected.into_iter().enumerate() {
        assert_eq!(field["ports"][index], port(buttons, x, y), "{field}");
        assert_eq!(polls[index]["bytes"], json!(read(buttons, x, y)));
    }
    // SDL's gamepad layer reported exactly what was set, triggers included.
    for (pad, axis, value) in [
        ("p1", "left_trigger", 0),
        ("p2", "right_trigger", 1),
        ("p3", "right_trigger", 16383),
        ("p1", "right_trigger", 32766),
        ("p2", "left_trigger", 0x4001),
        ("p3", "left_trigger", 0x4000),
        ("p3", "left_x", 0x2080),
        ("p4", "right_trigger", 32767),
    ] {
        assert_eq!(field["pads"][pad]["sdl"][axis], value, "{pad} {axis}");
    }
    assert_eq!(field["pads"]["p2"]["port"], 2);
    // Each port reports its pad's SDL state.
    let observed = client.ok(json!({ "op": "observe" }));
    assert_eq!(
        observed["last_polls"],
        json!({ "field": 0, "ports": polls })
    );
    for poll in polls {
        let ticks = poll["guest_ticks"].as_u64().unwrap();
        assert!(ticks > 0 && ticks <= observed["guest_ticks"].as_u64().unwrap());
    }
    for (index, pad) in ["p1", "p2", "p3", "p4"].into_iter().enumerate() {
        assert_eq!(
            observed["ports"][index]["sdl"], observed["pads"][pad]["sdl"],
            "{pad}"
        );
    }
    assert_eq!(observed["ports"][1]["sdl"]["left_trigger"], 0x4001);
    assert_eq!(
        client.guest_ports(),
        expected.map(|(buttons, x, y)| read(buttons, x, y))
    );

    // The states hold for later fields until changed; one pad can change
    // alone, and `release` centers everything.
    client.ok(json!({ "op": "set", "pads": { "p4": { "buttons": ["dpad_down"] } } }));
    let step = client.step(2);
    assert_eq!(step["fields"][1]["field"], 2);
    assert_eq!(step["next_field"], 3);
    assert_eq!(step["fields"][1]["ports"][3], port(0x0400, 0, 0));
    assert_eq!(step["fields"][1]["ports"][0], port(0x9000, 127, 127));
    client.ok(json!({ "op": "release" }));
    let step = client.step(1);
    for index in 0..4 {
        assert_eq!(step["fields"][0]["ports"][index], port(0, 0, 0));
    }
    assert_eq!(client.guest_ports(), [read(0, 0, 0); 4]);
    desktop.quit(&mut client);
}

#[test]
fn requests_are_validated_atomically() {
    let dir = out_dir("desktop-control-requests");
    let desktop = Desktop::launch(&dir, "requests", &probe(false, false), &[]);
    let mut stranger = desktop.connect();
    let before_hello = stranger.error(json!({ "op": "observe" }));
    assert!(before_hello.contains("hello"), "{before_hello}");
    let mut stranger = desktop.connect();
    let wrong = stranger.error(json!({ "op": "hello", "token": "0" }));
    assert_eq!(wrong, "wrong token");

    let (mut client, _) = desktop.client();
    // One client at a time.
    let mut second = desktop.connect();
    let busy = second.reply();
    assert!(
        busy["error"].as_str().unwrap().starts_with("busy"),
        "{busy}"
    );

    client.attach("p1", 1);
    for (request, message) in [
        (json!({ "op": "hello", "token": "0" }), "already accepted"),
        (json!({ "op": "step", "fields": 0 }), "a step runs 1 to 600"),
        (
            json!({ "op": "step", "fields": 601 }),
            "a step runs 1 to 600",
        ),
        (json!({ "op": "attach", "pad": "p1" }), "already attached"),
        (json!({ "op": "attach", "pad": "bad name" }), "pad name"),
        (
            json!({ "op": "attach", "pad": "p9", "port": 5 }),
            "not 1 to 4",
        ),
        (json!({ "op": "detach", "pad": "p9" }), "no pad `p9`"),
        (
            json!({ "op": "read_memory", "address": 0, "length": 0 }),
            "read 1 to 4096",
        ),
        (
            json!({ "op": "screenshot", "path": dir.join("x.bmp") }),
            "no image",
        ),
        (json!({ "op": "fly" }), "bad request"),
        (
            json!({ "op": "set", "pads": { "p1": { "buttons": ["south"] }, "p2": {} } }),
            "no pad `p2`",
        ),
        (
            json!({ "op": "set", "pads": { "p1": { "left_trigger": -1 } } }),
            "triggers run 0 to 32767",
        ),
        (
            json!({ "op": "set", "pads": { "p1": { "left_x": 40000 } } }),
            "bad request",
        ),
    ] {
        let error = client.error(request.clone());
        assert!(error.contains(message), "{request}: {error}");
    }
    // The refused `set` naming p2 left p1 unchanged.
    let step = client.step(1);
    assert_eq!(step["fields"][0]["ports"][0], port(0, 0, 0));
    // An expected port that is taken refuses the pad instead of moving it.
    client.attach("p2", 2);
    let moved = client.error(json!({ "op": "attach", "pad": "p3", "port": 2 }));
    assert!(moved.contains("would be controller 3, not 2"), "{moved}");
    assert!(moved.contains("controller 2 already has"), "{moved}");
    let observed = client.ok(json!({ "op": "observe" }));
    assert_eq!(observed["ports"][2]["device"], Value::Null, "{observed}");
    desktop.quit(&mut client);
}

#[test]
fn a_disconnected_pad_empties_its_port_and_a_new_one_takes_the_lowest_free_port() {
    let dir = out_dir("desktop-control-hotplug");
    let desktop = Desktop::launch(&dir, "hotplug", &probe(false, false), &[]);
    let (mut client, _) = desktop.client();
    for (pad, port) in [("p1", 1), ("p2", 2), ("p3", 3)] {
        client.attach(pad, port);
    }
    client.ok(json!({ "op": "set", "pads": {
        "p2": { "buttons": ["south"], "left_x": 32767 },
        "p3": { "buttons": ["start"] },
    }}));
    let step = client.step(1);
    assert_eq!(step["fields"][0]["ports"][1], port(0x8000, 127, 0));
    // Unplugged while A and the stick are held: port 2 is empty, which the
    // guest sees as no response, and port 3 keeps its pad.
    let detached = client.ok(json!({ "op": "detach", "pad": "p2" }));
    assert_eq!(detached["port"], 2);
    let step = client.step(1);
    let ports = &step["fields"][0]["ports"];
    assert_eq!(ports[1], Value::Null);
    assert_eq!(ports[2], port(0x1000, 0, 0));
    let polls = step["fields"][0]["polls"].as_array().unwrap();
    assert_eq!(polls.len(), 4);
    assert_eq!(polls[1], Value::Null);
    assert_eq!(polls[2]["bytes"], json!(read(0x1000, 0, 0)));
    assert_eq!(polls[3], Value::Null);
    assert_eq!(
        client.guest_ports(),
        [read(0, 0, 0), None, read(0x1000, 0, 0), None]
    );
    // A new pad takes port 2 and is connected and neutral: unlike an empty
    // port, the guest reads zeros from it.
    client.attach("p2b", 2);
    let step = client.step(1);
    assert_eq!(step["fields"][0]["ports"][1], port(0, 0, 0));
    assert_eq!(step["fields"][0]["ports"][3], Value::Null);
    assert_eq!(
        client.guest_ports(),
        [read(0, 0, 0), read(0, 0, 0), read(0x1000, 0, 0), None]
    );
    desktop.quit(&mut client);
}

#[test]
fn gamepads_only_keeps_sparse_ports_through_the_guest_and_replay() {
    let dir = out_dir("desktop-control-gamepads-only");
    let image = probe_with_prefix(pif_exchange(FRAMES, REPLY), false, false, 0);
    let (record, trace) = (dir.join("sparse.script"), dir.join("sparse.trace"));
    let desktop = Desktop::launch(
        &dir,
        "sparse",
        &image,
        &[
            "--control-gamepads-only",
            "--record",
            record.to_str().unwrap(),
            "--trace",
            trace.to_str().unwrap(),
        ],
    );
    let (mut client, hello) = desktop.client();
    assert_eq!(hello["keyboard_controller"], false);
    // Queue both requests together. The refused pad must already be gone
    // when the client inspects the ports, even without a round trip.
    let attach = json!({"op": "attach", "pad": "p3", "port": 3, "id": 101});
    let observe = json!({"op": "observe", "id": 102});
    let requests = format!("{attach}\n{observe}\n");
    client.writer.write_all(requests.as_bytes()).unwrap();
    let refused = client.reply();
    assert_eq!(refused["id"], 101);
    assert_eq!(refused["ok"], false);
    let moved = refused["error"].as_str().unwrap();
    assert!(moved.contains("would be controller 1, not 3"), "{moved}");
    assert!(moved.contains("lowest free"), "{moved}");
    assert!(!moved.contains("already has"), "{moved}");
    let observed = client.reply();
    assert_eq!(observed["id"], 102);
    assert_eq!(observed["ok"], true);
    assert_eq!(observed["ports"][0]["sdl"], Value::Null, "{observed}");
    assert_eq!(observed["keyboard_controller"], false);
    assert_eq!(observed["pads"], json!({}));

    let check_field = |client: &mut Client, expected: [Option<(u16, i8, i8)>; 4]| {
        let step = client.step(1);
        let field = &step["fields"][0];
        let ports = expected.map(|state| state.map(|(buttons, x, y)| port(buttons, x, y)));
        assert_eq!(field["ports"], json!(ports), "{field}");
        let bytes = expected.map(|state| state.and_then(|(buttons, x, y)| read(buttons, x, y)));
        let polls = field["polls"].as_array().unwrap();
        assert_eq!(polls.len(), 4);
        for (poll, bytes) in polls.iter().zip(bytes) {
            if let Some(bytes) = bytes {
                assert_eq!(poll["bytes"], json!(bytes), "{field}");
            } else {
                assert_eq!(*poll, Value::Null, "{field}");
            }
        }
        assert_eq!(client.guest_ports(), bytes);
    };
    check_field(&mut client, [None; 4]);
    for (pad, port) in [("p1", 1), ("p2", 2), ("p3", 3)] {
        client.attach(pad, port);
    }
    client.ok(json!({ "op": "set", "pads": {
        "p1": { "buttons": ["south"] },
        "p3": { "buttons": ["start"] },
    }}));
    let neutral = Some((0, 0, 0));
    let start = Some((0x1000, 0, 0));
    check_field(&mut client, [Some((0x8000, 0, 0)), neutral, start, None]);
    client.ok(json!({ "op": "detach", "pad": "p1" }));
    client.ok(json!({ "op": "detach", "pad": "p2" }));
    check_field(&mut client, [None, None, start, None]);
    client.attach("p1", 1);
    check_field(&mut client, [neutral, None, start, None]);
    desktop.quit(&mut client);

    let program = pinch64_host::sha256_hex(&image);
    assert_eq!(
        std::fs::read_to_string(&record).unwrap(),
        format!(
            "program {program}\nstart boot\n0 none\n1 0x8000 0 0\n1 port 2 0x0000 0 0\n\
             1 port 3 0x1000 0 0\n2 none\n2 port 2 none\n3 0x0000 0 0\nend 4\n"
        )
    );
    let replay = dir.join("replay.trace");
    let mut command = Desktop::command(&dir, "replay");
    command
        .args(["--no-pacing", "--input"])
        .arg(&record)
        .arg("--trace")
        .arg(&replay)
        .arg(dir.join("sparse.z64"));
    Desktop::spawn(&dir, "replay", &mut command, false).wait();
    let traced = std::fs::read_to_string(&trace).unwrap();
    assert_eq!(traced.lines().count(), 4);
    assert_eq!(std::fs::read_to_string(&replay).unwrap(), traced);
}

#[test]
fn control_pacing_resumes_on_the_guest_clock_and_stops_at_the_frame_limit() {
    let dir = out_dir("desktop-control-pacing");
    let mut desktop =
        Desktop::launch_paced(&dir, "paced", &probe(false, false), &["--frames", "5"]);
    let (mut client, hello) = desktop.client();
    let before = client.ok(json!({ "op": "observe" }))["guest_ticks"]
        .as_u64()
        .unwrap();
    let step = client.step(2);
    let first = &step["fields"][0]["pacing"];
    let second = &step["fields"][1]["pacing"];
    assert_eq!(first["resumed"], true);
    assert_eq!(second["resumed"], false);
    let after = client.ok(json!({ "op": "observe" }))["guest_ticks"]
        .as_u64()
        .unwrap();
    let mut total = 0;
    for plan in [first, second] {
        let period = plan["period_ns"].as_u64().unwrap();
        let late = plan["late_ns"].as_u64().unwrap();
        let delay = plan["delay_ns"].as_u64().unwrap();
        assert!(late == 0 || delay == 0);
        // Sixteen periods, at most 267 ms of host time.
        assert_eq!(plan["rebased"], late > (16 * period).min(267_000_000));
        total += period;
    }
    // Two independently rounded requests at 93.75 MHz. Do not depend on
    // the scheduler meeting deadlines on the test machine.
    assert!(total.abs_diff(((after - before) * 32 + 1) / 3) <= 1);

    // The synchronous observe finished before we sent this step. The
    // server exhausts that input batch and goes idle between them.
    assert_eq!(client.step(1)["fields"][0]["pacing"]["resumed"], true);

    client.ok(json!({
        "op": "reset", "session": hello["session"], "timeline": 0, "request": 1
    }));
    let step = client.ok(json!({ "op": "step", "fields": 2 }));
    assert_eq!(step["stop"], "frames");
    assert_eq!(step["fields"][0]["pacing"]["resumed"], true);
    assert_eq!(step["fields"][1].get("pacing"), Some(&Value::Null));
    desktop.wait();
}

#[test]
fn a_client_that_disconnects_leaves_no_pads_or_held_input() {
    let dir = out_dir("desktop-control-disconnect");
    // Paced, so a long step is still running when the client goes.
    let desktop = Desktop::launch_paced(&dir, "disconnect", &probe(false, false), &[]);
    let (mut first, _) = desktop.client();
    first.attach("p1", 1);
    first.attach("p2", 2);
    first.ok(json!({ "op": "set", "pads": {
        "p1": { "buttons": ["south"] },
        "p2": { "buttons": ["west"], "left_y": -32768 },
    }}));
    first.step(1);
    // Disconnecting in the middle of a step cancels it.
    writeln!(first.writer, r#"{{"op":"step","fields":600}}"#).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    first.writer.shutdown(std::net::Shutdown::Write).unwrap();
    let cancelled = first.reply();
    assert_eq!(cancelled["id"], Value::Null, "{cancelled}");
    assert_eq!(cancelled["error"], "the step was cancelled: disconnected");
    drop(first);

    let (mut second, hello) = desktop.client();
    for index in 0..4 {
        assert_eq!(hello["ports"][index]["device"], Value::Null, "{hello}");
    }
    let resumed = hello["field"].as_u64().unwrap();
    assert!((2..601).contains(&resumed), "cancelled mid-step: {hello}");
    let step = second.step(1);
    // Port 1 is connected by default (the keyboard plays it); the others are empty.
    assert_eq!(step["fields"][0]["ports"][0], port(0, 0, 0));
    assert_eq!(step["fields"][0]["ports"][1], Value::Null);
    assert_eq!(second.guest_ports(), [read(0, 0, 0), None, None, None]);
    let log = desktop.quit(&mut second);
    assert!(
        log.contains("detached 2 virtual pad(s) (disconnected)"),
        "{log}"
    );
}

fn step_at_request(state: &Value, request: u64, fields: u64) -> Value {
    json!({
        "op": "step_at", "session": state["session"], "timeline": state["timeline"],
        "field": state["field"], "request": request, "fields": fields,
    })
}

#[test]
fn guarded_steps_keep_their_receipts_and_request_order_across_reconnect_and_reset() {
    let dir = out_dir("desktop-control-step-at");
    let desktop = Desktop::launch(&dir, "step-at", &probe(false, false), &[]);
    let (mut client, hello) = desktop.client();
    let observe = json!({ "op": "observe" });
    let session = &hello["session"];
    assert_eq!(hello["step_at"], true);
    assert_eq!(
        client.ok(observe.clone()).get("last_step"),
        Some(&Value::Null)
    );

    let step = client.ok(step_at_request(&hello, 0, 2));
    assert_eq!(step["stop"], "fields");
    assert_eq!(step["ran"], 2);
    assert_eq!(step["next_field"], 2);
    assert_eq!(step["fields"].as_array().unwrap().len(), 2);
    for field in 0..2 {
        assert_eq!(step["fields"][field]["field"], field);
        assert_eq!(step["fields"][field]["timeline"], 0);
    }
    assert!(step["files"].is_array());
    let first_receipt = json!({
        "session": session, "timeline": 0, "field": 0, "request": 0,
        "fields": 2, "ran": 2, "next_field": 2, "stop": "fields",
    });
    assert_eq!(step["step"], first_receipt);
    let after_first = client.ok(observe.clone());
    assert_eq!(after_first["last_step"], first_receipt);

    // Wait for the reply to become readable, then abandon it and reconnect.
    let lost = step_at_request(&after_first, 42, 1);
    writeln!(client.writer, "{lost}").unwrap();
    assert_eq!(client.writer.peek(&mut [0]).unwrap(), 1);
    client.writer.shutdown(std::net::Shutdown::Write).unwrap();
    std::io::copy(&mut client.reader, &mut std::io::sink()).unwrap();
    drop(client);

    let (mut client, reconnected) = desktop.client();
    assert_eq!(&reconnected["session"], session);
    assert_eq!(reconnected["field"], 3);
    let receipt = json!({
        "session": session, "timeline": 0, "field": 2, "request": 42,
        "fields": 1, "ran": 1, "next_field": 3, "stop": "fields",
    });
    let after_lost = client.ok(observe.clone());
    assert_eq!(after_lost["last_step"], receipt);
    client.error(lost);
    client.error(step_at_request(&after_lost, 42, 1));
    client.error(step_at_request(&after_lost, 41, 1));

    let legacy = client.step(1);
    assert!(legacy.get("step").is_none());
    let before_reset = client.ok(observe.clone());
    assert_eq!(before_reset["field"], 4);
    assert_eq!(before_reset["last_step"], receipt);
    client.ok(json!({ "op": "reset", "session": session, "timeline": 0, "request": 42 }));
    let current = client.ok(observe.clone());
    assert_eq!(current["timeline"], 1);
    assert_eq!(current["last_step"], receipt);
    client.error(step_at_request(&current, 42, 1));

    let valid = step_at_request(&current, u64::MAX, 1);
    for key in ["session", "timeline", "field", "request", "fields"] {
        let mut invalid = valid.clone();
        invalid.as_object_mut().unwrap().remove(key);
        client.error(invalid);
    }
    for (key, wrong) in [
        ("session", json!("different-session")),
        ("timeline", before_reset["timeline"].clone()),
        ("field", after_lost["field"].clone()),
        ("request", json!(-1)),
        ("fields", json!(0)),
        ("fields", json!(601)),
    ] {
        let mut invalid = valid.clone();
        invalid[key] = wrong;
        client.error(invalid);
    }
    let unchanged = client.ok(observe);
    for key in ["field", "timeline", "guest_ticks", "last_step"] {
        assert_eq!(unchanged[key], current[key], "{key}: {unchanged}");
    }
    let step = client.ok(step_at_request(&current, 43, 1));
    assert_eq!(
        step["step"],
        json!({
            "session": session, "timeline": 1, "field": 4, "request": 43,
            "fields": 1, "ran": 1, "next_field": 5, "stop": "fields",
        })
    );
    desktop.quit(&mut client);
}

#[test]
fn a_disconnected_guarded_step_records_its_completed_prefix() {
    let dir = out_dir("desktop-control-step-at-disconnect");
    let desktop = Desktop::launch_paced(&dir, "step-at", &probe(false, false), &[]);
    let (mut first, hello) = desktop.client();
    first.step(1);
    let observe = json!({ "op": "observe" });
    let before = first.ok(observe.clone());
    let request = step_at_request(&before, 7, 600);
    writeln!(first.writer, "{request}").unwrap();
    std::thread::sleep(Duration::from_millis(300));
    first.writer.shutdown(std::net::Shutdown::Write).unwrap();
    let cancelled = first.reply();
    assert_eq!(cancelled["ok"], false, "{cancelled}");
    assert_eq!(cancelled["error"], "the step was cancelled: disconnected");
    drop(first);

    let (mut second, reconnected) = desktop.client();
    let next_field = reconnected["field"].as_u64().unwrap();
    assert!(
        (2..601).contains(&next_field),
        "cancelled mid-step: {reconnected}"
    );
    let paused = second.ok(observe);
    assert_eq!(
        paused["last_step"],
        json!({
            "session": hello["session"], "timeline": 0, "field": 1, "request": 7,
            "fields": 600, "ran": next_field - 1, "next_field": next_field, "stop": "cancelled",
        })
    );
    second.error(step_at_request(&paused, 7, 1));
    let resumed = second.ok(step_at_request(&paused, 8, 1));
    assert_eq!(resumed["fields"][0]["field"], next_field);
    assert_eq!(resumed["next_field"], next_field + 1);
    desktop.quit(&mut second);
}

#[test]
fn sessions_are_isolated() {
    let dir = out_dir("desktop-control-isolated");
    let image = probe(false, false);
    let one = Desktop::launch(&dir, "one", &image, &[]);
    let two = Desktop::launch(&dir, "two", &image, &[]);
    let (mut first, _) = one.client();
    let (mut second, _) = two.client();
    first.attach("p1", 1);
    first.attach("p2", 2);
    // Each process has its own SDL instance: the other session sees no pads.
    let observed = second.ok(json!({ "op": "observe" }));
    assert_eq!(observed["ports"][0]["device"], Value::Null);
    assert_eq!(observed["ports"][1]["device"], Value::Null);
    second.attach("p1", 1);
    // A control file that exists belongs to someone else.
    let output = Command::new(env!("CARGO_BIN_EXE_pinch64-desktop"))
        .env("SDL_VIDEO_DRIVER", "offscreen")
        .args(["--cartridge", "--control"])
        .arg(&one.control)
        .arg(dir.join("one.z64"))
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("already exists"), "{stderr}");
    one.quit(&mut first);
    two.quit(&mut second);
}

/// The desktop's side of a supervised process timeout (docs/AGENT_TESTING.md,
/// "Session control and observations"): one of two sessions stops
/// responding. The test acts as the supervisor. Its host deadline expires
/// without a reply, the stopped session's endpoint names its process, and
/// killing that process ends its connection, keeps its log and leaves its
/// endpoint until removed, after which the path is usable again. The peer
/// keeps working throughout. SDL virtual pads live inside each process, so
/// none outlive it.
#[cfg(unix)]
#[test]
fn a_frozen_session_times_out_without_disturbing_its_peer() {
    let dir = out_dir("desktop-control-frozen");
    let image = probe(false, false);
    let mut frozen = Desktop::launch(&dir, "frozen", &image, &[]);
    let peer = Desktop::launch(&dir, "peer", &image, &[]);
    // The endpoint names its process, so a supervisor can tell its own
    // session from another one at the same path.
    assert_eq!(frozen.info["pid"], json!(frozen.child.id()));
    let (mut stuck, frozen_hello) = frozen.client();
    let (mut other, _) = peer.client();
    stuck.attach("p1", 1);
    other.attach("p1", 1);
    stuck.step(1);
    other.step(1);
    let neutral = [read(0, 0, 0), None, None, None];

    let status = Command::new("kill")
        .args(["-STOP", &frozen.child.id().to_string()])
        .status()
        .unwrap();
    assert!(status.success());
    // The request is sent but not answered within the host deadline. The
    // reader and writer share one socket and so one read timeout.
    stuck
        .writer
        .set_read_timeout(Some(Duration::from_millis(500)))
        .unwrap();
    stuck.next += 1;
    let request = json!({ "op": "step", "fields": 1, "id": stuck.next });
    writeln!(stuck.writer, "{request}").unwrap();
    let error = stuck.reader.read_line(&mut String::new()).unwrap_err();
    assert!(
        matches!(
            error.kind(),
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
        ),
        "{error}"
    );

    // The peer's guest and pads are unaffected while its sibling is stopped.
    other.step(1);
    assert_eq!(other.guest_ports(), neutral);

    // Kill and reap only the owned, stopped process. Its connection ends,
    // its log survives, and its endpoint outlives it and blocks the path.
    frozen.child.kill().unwrap();
    assert!(!frozen.child.wait().unwrap().success());
    stuck.writer.set_read_timeout(Some(TIMEOUT)).unwrap();
    match stuck.reader.read_line(&mut String::new()) {
        Ok(0) => {}
        Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => {}
        other => panic!("{other:?}"),
    }
    // The killed session's own endpoint address marks its log.
    let evidence = frozen.log();
    assert!(
        evidence.contains(frozen.info["address"].as_str().unwrap()),
        "{evidence}"
    );
    assert!(
        frozen.control.exists(),
        "a killed session cannot remove its endpoint"
    );
    let stale: Value =
        serde_json::from_str(&std::fs::read_to_string(&frozen.control).unwrap()).unwrap();
    assert_eq!(stale["pid"], frozen.info["pid"]);
    other.step(1);
    assert_eq!(other.guest_ports(), neutral);

    // Once the supervisor removes the stale endpoint, a new session can use
    // the path. Its own log leaves the killed session's intact.
    std::fs::remove_file(&frozen.control).unwrap();
    let rom = dir.join("frozen.z64");
    let mut command = Desktop::command(&dir, "restarted");
    command
        .arg("--control")
        .arg(&frozen.control)
        .arg("--no-pacing")
        .arg(&rom);
    let mut restarted = Desktop::spawn(&dir, "restarted", &mut command, false);
    restarted.control = frozen.control.clone();
    restarted.info = Desktop::wait_for_control(&mut restarted);
    let (mut client, hello) = restarted.client();
    assert_ne!(hello["session"], frozen_hello["session"]);
    restarted.quit(&mut client);
    assert_eq!(frozen.log(), evidence);

    other.step(1);
    assert_eq!(other.guest_ports(), neutral);
    peer.quit(&mut other);
}

#[test]
fn a_controlled_session_records_and_replays_its_controllers() {
    let dir = out_dir("desktop-control-record");
    let image = probe(false, false);
    let (record, trace) = (dir.join("play.script"), dir.join("play.trace"));
    let desktop = Desktop::launch(
        &dir,
        "play",
        &image,
        &[
            "--record",
            record.to_str().unwrap(),
            "--trace",
            trace.to_str().unwrap(),
        ],
    );
    let (mut client, _) = desktop.client();
    client.attach("p1", 1);
    client.attach("p2", 2);
    client.attach("p3", 3);
    client.ok(json!({ "op": "set", "pads": {
        "p1": { "buttons": ["south"] },
        "p3": { "left_x": -32768 },
    }}));
    client.step(2);
    client.ok(json!({ "op": "set", "pads": {
        "p1": {},
        "p2": { "buttons": ["dpad_left", "left_shoulder"], "right_y": 32767 },
    }}));
    client.ok(json!({ "op": "detach", "pad": "p3" }));
    client.step(2);
    desktop.quit(&mut client);
    let program = pinch64_host::sha256_hex(&image);
    // Mapped N64 input, per field: what replay reproduces.
    assert_eq!(
        std::fs::read_to_string(&record).unwrap(),
        format!(
            "program {program}\nstart boot\n0 0x8000 0 0\n0 port 2 0x0000 0 0\n\
             0 port 3 0x0000 -128 0\n2 0x0000 0 0\n2 port 2 0x0224 0 0\n2 port 3 none\nend 4\n"
        )
    );
    let replay = dir.join("replay.trace");
    let output = Command::new(env!("CARGO_BIN_EXE_pinch64-desktop"))
        .env("SDL_VIDEO_DRIVER", "offscreen")
        .env("SDL_GAMECONTROLLER_IGNORE_DEVICES_EXCEPT", "0x0000/0x0000")
        .env("SDL_AUDIO_DRIVER", "disk")
        .env("SDL_AUDIO_DISK_OUTPUT_FILE", dir.join("replay.raw"))
        .args(["--scale", "1", "--no-pacing", "--cartridge", "--input"])
        .arg(&record)
        .arg("--trace")
        .arg(&replay)
        .arg(dir.join("play.z64"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let traced = std::fs::read_to_string(&trace).unwrap();
    assert_eq!(traced.lines().count(), 4);
    assert_eq!(std::fs::read_to_string(&replay).unwrap(), traced);
}

#[test]
fn a_rumble_pak_motor_is_requested_of_controller_1s_virtual_pad() {
    let dir = out_dir("desktop-control-rumble");
    let desktop = Desktop::launch(&dir, "rumble", &probe(false, true), &["--rumble-pak"]);
    let (mut client, hello) = desktop.client();
    assert_eq!(hello["start"], "start boot rumble");
    client.attach("p1", 1);
    client.attach("p2", 2);
    let step = client.step(2);
    // The adapter asks SDL to vibrate controller 1's pad; an SDL virtual pad
    // has no motor, so SDL refuses. Controller 2's pad is never asked.
    let field = &step["fields"][1];
    assert_eq!(
        field["rumble"][0],
        json!({ "on": true, "refused": true }),
        "{field}"
    );
    assert_eq!(field["rumble"][1], json!({ "on": false, "refused": false }));
    assert_eq!(field["rumble"][2], Value::Null);
    // Detaching stops it before the pad goes.
    client.ok(json!({ "op": "detach", "pad": "p1" }));
    let observed = client.ok(json!({ "op": "observe" }));
    assert_eq!(observed["ports"][0]["device"], Value::Null);
    let log = desktop.quit(&mut client);
    assert_eq!(log.matches("cannot vibrate").count(), 1, "{log}");
}

#[test]
fn secondary_rumble_requests_reach_only_the_addressed_virtual_pad() {
    let dir = out_dir("desktop-control-port-rumble");
    for rumble_port in 2..=4 {
        let channel = rumble_port - 1;
        let desktop = Desktop::launch(
            &dir,
            &format!("rumble{rumble_port}"),
            &probe_on(false, true, channel),
            &["--port-rumble-pak", &rumble_port.to_string()],
        );
        let (mut client, hello) = desktop.client();
        assert_eq!(
            hello["start"],
            format!("start boot port {rumble_port} rumble")
        );
        for (pad, port) in [("p1", 1), ("p2", 2), ("p3", 3), ("p4", 4)] {
            client.attach(pad, port);
        }

        let step = client.step(2);
        let fields = step["fields"].as_array().unwrap();
        // The targeted virtual pad refuses the request because it has no motor.
        assert_eq!(
            fields[1]["rumble"][channel],
            json!({ "on": true, "refused": true }),
            "Rumble Pak in port {rumble_port}: {}",
            fields[1]
        );
        for field in fields {
            for index in (0..4).filter(|&index| index != channel) {
                assert_eq!(
                    field["rumble"][index],
                    json!({ "on": false, "refused": false }),
                    "Rumble Pak in port {rumble_port}: {field}"
                );
            }
        }
        // A + Start on a sibling must not stop this motor. Stop through
        // the guest on the selected port while every pad stays connected.
        client.ok(json!({"op":"set", "pads":{"p1":{"buttons":["south", "start"]}}}));
        assert_eq!(client.step(2)["fields"][1]["rumble"][channel]["on"], true);
        let pad = format!("p{rumble_port}");
        client.ok(json!({"op":"set", "pads":{(pad):{"buttons":["south", "start"]}}}));
        let stopped = client.step(2);
        let motors = stopped["fields"][1]["rumble"].as_array().unwrap();
        assert_eq!(motors.len(), 4);
        for motor in motors {
            assert_eq!(motor["on"], false, "{stopped}");
        }
        let log = desktop.quit(&mut client);
        assert_eq!(log.matches("cannot vibrate").count(), 1, "{log}");
        let refusal = format!("controller {rumble_port}'s gamepad cannot vibrate");
        assert!(log.contains(&refusal), "{log}");
    }
}

#[test]
fn a_step_reports_why_it_stopped() {
    let dir = out_dir("desktop-control-stops");
    let drawing = Desktop::launch(&dir, "draw", &probe(true, false), &[]);
    let (mut client, hello) = drawing.client();
    assert_eq!(hello["timeline"], 0);
    let before = client.ok(json!({ "op": "observe" }));
    assert_eq!(before["guest_ticks"], 0);
    assert_eq!(hello["engine"], "reference");
    assert_eq!(before["engine"], "reference");
    assert_eq!(hello["timing_contract"], "exact");
    assert_eq!(before["timing_contract"], "exact");
    assert!(matches!(
        hello["rsp_engine"].as_str(),
        Some("native" | "reference")
    ));
    assert_eq!(hello["rsp_engine"], before["rsp_engine"]);
    assert_eq!(hello["renderer"], before["renderer"]);
    let renderer = &hello["renderer"];
    if cfg!(feature = "rdp") {
        assert_eq!(renderer["status"], "attached");
        assert_eq!(renderer["backend"], "parallel-rdp-vulkan");
        assert!(renderer["rdram_imported"].is_boolean());
        let profile = &renderer["profile"];
        assert_eq!(profile["render_scale"], 1);
        assert_eq!(
            profile["rdram"],
            if renderer["rdram_imported"] == true {
                "imported"
            } else {
                "mirrored"
            }
        );
        assert_eq!(profile["minimum"]["stage_storage_buffers"], 14);
        assert_eq!(profile["enabled"]["storage_buffer_8bit"], true);
        assert_eq!(profile["shader_bank_sha256"].as_str().unwrap().len(), 64);
        let device = &renderer["device"];
        assert!(device["name"].is_string());
        assert!(device["api_version"].as_u64().unwrap() > 0);
        for key in [
            "vendor_id",
            "device_id",
            "device_type",
            "driver_id",
            "driver_version",
        ] {
            assert!(device[key].is_u64(), "{device}");
        }
    } else {
        assert_eq!(renderer, &json!({ "status": "not_built" }));
    }
    let step = client.ok(json!({ "op": "step", "fields": 5 }));
    let observed = client.ok(json!({ "op": "observe" }));
    assert_eq!(observed["timeline"], 0);
    assert_eq!(&observed["renderer"], renderer);
    for field in step["fields"].as_array().unwrap() {
        assert_eq!(field["timeline"], 0);
    }
    let memory = client.ok(json!({ "op": "read_memory", "address": FB, "length": 2 }));
    assert_eq!(memory["timeline"], 0);
    if cfg!(feature = "rdp") {
        assert_eq!(step["stop"], "fields", "the renderer drew: {step}");
        // A renderer drew the field: a screenshot shows that new image.
        let image = observed["image"].as_u64().unwrap();
        assert!(image >= 1);
        let relative = client.error(json!({ "op": "screenshot", "path": "draw.bmp" }));
        assert!(relative.contains("absolute path"), "{relative}");
        let program = dir.join("draw.z64");
        let alias = dir.join("aliased.bmp");
        let original = std::fs::read(&program).unwrap();
        std::fs::hard_link(&program, &alias).unwrap();
        let refused = client.call(json!({ "op": "screenshot", "path": alias }));
        assert!(
            std::fs::read(&program).unwrap() == original,
            "screenshot changed the cartridge"
        );
        assert_eq!(refused["ok"], false, "{refused}");
        // A failed export must leave the last capture available. Retrying
        // replaces just the requested name, preserving any archived link.
        let capture = dir.join("draw.bmp");
        let archive = dir.join("archive.bmp");
        let blocked = capture.with_added_extension("partial");
        std::fs::write(&capture, b"previous capture").unwrap();
        std::fs::hard_link(&capture, &archive).unwrap();
        std::fs::create_dir(&blocked).unwrap();
        let request = json!({ "op": "screenshot", "path": capture });
        let error = client.error(request.clone());
        assert!(error.contains("cannot save"), "{error}");
        assert_eq!(std::fs::read(&capture).unwrap(), b"previous capture");
        std::fs::remove_dir(blocked).unwrap();
        let shot = client.ok(request);
        assert_eq!(std::fs::read(archive).unwrap(), b"previous capture");
        assert_eq!(shot["image"], json!(image));
        assert_eq!(shot["capture_stage"], "presented_window");
        assert_eq!(shot["timeline"], 0);
        // The middle of the picture is the guest's 5-bit red fill.
        let (_, _, [r, g, b]) = bmp_pixel(&std::fs::read(dir.join("draw.bmp")).unwrap(), 160, 120);
        assert_eq!([r >> 3, g >> 3, b >> 3], [31, 0, 0]);
    } else {
        // Without a renderer the guest stops at its first RDP command, and
        // the step stops with it.
        assert_eq!(step["stop"], "halted", "{step}");
        let last = step["fields"].as_array().unwrap().last().unwrap().clone();
        assert_eq!(last["outcome"], "halted");
        assert!(last["halt"].as_str().is_some(), "{last}");
        assert_eq!(observed["halted"], last["halt"]);
        assert_eq!(observed["image"], Value::Null);
    }
    drawing.quit(&mut client);

    // `--frames` ends the run inside a step.
    let bounded = Desktop::launch(&dir, "bounded", &probe(false, false), &["--frames", "3"]);
    let (mut client, _) = bounded.client();
    client.attach("p1", 1);
    let step = client.ok(json!({ "op": "step", "fields": 10 }));
    assert_eq!((&step["stop"], &step["ran"]), (&json!("frames"), &json!(3)));
    let mut bounded = bounded;
    let log = bounded.wait();
    assert!(log.contains("detached 1 virtual pad(s) (frames)"), "{log}");
}

/// An `rdp` build that finds no Vulkan device says so instead of passing:
/// `renderer` is `unavailable`, a drawing guest halts at its first RDP
/// command and no image is ever available to capture. Linux only: elsewhere
/// Granite can open a driver directly (MoltenVK on macOS), which ignores the
/// loader variables.
#[cfg(all(feature = "rdp", target_os = "linux"))]
#[test]
fn an_rdp_build_without_a_vulkan_device_reports_an_unavailable_renderer() {
    let dir = out_dir("desktop-control-no-vulkan");
    let rom = dir.join("draw.z64");
    std::fs::write(&rom, probe(true, false)).unwrap();
    let mut command = Desktop::command(&dir, "draw");
    // With these set, the loader searches no other driver manifests.
    let missing = dir.join("missing-icd.json");
    command
        .env_remove("GRANITE_VULKAN_LIBRARY")
        .env_remove("VK_ADD_DRIVER_FILES")
        .env("VK_ICD_FILENAMES", &missing)
        .env("VK_DRIVER_FILES", &missing)
        .arg("--control")
        .arg(dir.join("draw.control"))
        .arg("--no-pacing")
        .arg(&rom);
    let mut desktop = Desktop::spawn(&dir, "draw", &mut command, false);
    desktop.info = Desktop::wait_for_control(&mut desktop);
    let (mut client, hello) = desktop.client();
    assert_eq!(
        hello["renderer"],
        json!({ "status": "unavailable" }),
        "{hello}"
    );
    let step = client.ok(json!({ "op": "step", "fields": 5 }));
    assert_eq!(step["stop"], "halted", "{step}");
    let last = step["fields"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(last["outcome"], "halted", "{last}");
    assert!(last["halt"].as_str().is_some(), "{last}");
    let observed = client.ok(json!({ "op": "observe" }));
    assert_eq!(observed["renderer"], json!({ "status": "unavailable" }));
    assert_eq!(observed["halted"], last["halt"]);
    assert_eq!(observed["image"], Value::Null);
    let shot = client.error(json!({ "op": "screenshot", "path": dir.join("draw.bmp") }));
    assert!(shot.contains("no image"), "{shot}");
    assert!(!dir.join("draw.bmp").exists());
    let log = desktop.quit(&mut client);
    assert!(log.contains("no RDP renderer"), "{log}");
}

/// AI_DACRATE for the audio guest: 48,681,818 / 1523 ≈ 31.96 kHz.
const DACRATE: u32 = 1522;
/// Guest PCM frames the audio guest plays once.
const AUDIO_FRAMES: u32 = 64;
/// Where the audio guest keeps its PCM.
const PCM: u32 = 0x2000;

/// A guest that starts the VI, plays `AUDIO_FRAMES` of PCM once through the
/// AI, then spins. AI registers per N64brew "Audio Interface".
fn audio_probe() -> Vec<u8> {
    audio_probe_with(|_| 0x1000_2000)
}

fn audio_probe_with(sample: impl Fn(u32) -> u32) -> Vec<u8> {
    audio_probe_program(vi_ntsc(FB), AUDIO_FRAMES, sample)
}

fn audio_probe_program(mut code: Vec<u32>, frames: u32, sample: impl Fn(u32) -> u32) -> Vec<u8> {
    code.push(0x3c08_a450); // lui t0, AI
    for (offset, value) in [
        (0x10, DACRATE),
        (0x14, 15), // AI_BITRATE
        (0x08, 1),  // AI_CONTROL: DMA enable
        (0x00, PCM),
        (0x04, 4 * frames), // AI_LEN starts the buffer
    ] {
        code.extend(store(offset, value));
    }
    code.extend([0x1000_ffff, 0]); // b .
    code.resize(((PCM - 0x400) / 4) as usize, 0);
    code.extend((0..frames).map(sample));
    rom(code)
}

#[test]
fn a_reset_restarts_the_guest_and_keeps_its_receipt_across_connections() {
    let dir = out_dir("desktop-control-reset");
    let desktop = Desktop::launch(&dir, "reset", &audio_probe(), &[]);
    let (mut client, hello) = desktop.client();
    let session = hello["session"].as_str().unwrap();
    let observe = json!({ "op": "observe", "scanout_digest": true });
    let initial = client.ok(observe.clone());
    assert_eq!(initial.get("last_reset"), Some(&Value::Null));
    assert_eq!(initial["scanout_capture_stage"], "renderer_scanout");
    assert_eq!(initial["scanout_field"], Value::Null);
    assert!(
        client
            .ok(json!({ "op": "observe" }))
            .get("scanout_capture_stage")
            .is_none()
    );

    client.step(4);
    let before = client.ok(observe.clone());
    assert!(before["guest_ticks"].as_u64().unwrap() > 0, "{before}");
    assert_eq!(before["field"], 4);
    assert_eq!(before["audio"]["guest"]["total_frames"], AUDIO_FRAMES);
    assert_eq!(before["audio"]["guest"]["field"], 3);
    if cfg!(feature = "rdp") {
        assert!(before["scanout_digest"].is_string());
        assert_eq!(before["scanout_field"], 3);
    } else {
        assert_eq!(before.get("scanout_digest"), Some(&Value::Null));
        assert_eq!(before["scanout_field"], Value::Null);
    }
    let reset = json!({
        "op": "reset", "session": session, "timeline": hello["timeline"], "request": 42,
    });
    let mut wrong_session = reset.clone();
    wrong_session["session"] = json!(format!("{session}-other"));
    let error = client.error(wrong_session);
    assert!(error.contains("different session"), "{error}");
    let unchanged = client.ok(observe.clone());
    for key in [
        "field",
        "timeline",
        "guest_ticks",
        "last_reset",
        "scanout_digest",
    ] {
        assert_eq!(unchanged[key], before[key], "{unchanged}");
    }

    let receipt = json!({
        "session": session, "request": 42, "field": 4, "timeline": 1,
        "guest_ticks": 0, "halted": null,
    });
    assert_eq!(client.ok(reset.clone())["reset"], receipt);
    client.disconnect();
    let (mut client, hello) = desktop.client();
    assert_eq!(hello["session"], session);
    assert_eq!(hello["timeline"], 1);
    let error = client.error(reset);
    assert!(error.contains("current timeline"), "{error}");

    let paused = client.ok(observe.clone());
    assert_eq!(paused["last_reset"], receipt);
    assert_eq!(paused["field"], 4);
    assert_eq!(paused["timeline"], 1);
    assert_eq!(paused["guest_ticks"], 0);
    assert_eq!(paused["halted"], Value::Null);
    assert_eq!(paused["image"], Value::Null);
    assert_eq!(paused["image_field"], Value::Null);
    assert_eq!(paused.get("scanout_digest"), Some(&Value::Null));
    assert_eq!(
        paused["audio"]["guest"],
        json!({ "field": null, "last": null, "total_frames": AUDIO_FRAMES })
    );
    let shot = json!({ "op": "screenshot", "path": dir.join("reset.bmp") });
    let error = client.error(shot.clone());
    assert!(error.contains("no image"), "{error}");

    // The fixture submits exactly one PCM buffer at boot, then idles.
    let step = client.step(4);
    assert_eq!(step["fields"][0]["field"], 4);
    assert_eq!(step["fields"][0]["timeline"], 1);
    let restarted = client.ok(observe);
    assert_eq!(restarted["field"], 8);
    assert_eq!(restarted["guest_ticks"], before["guest_ticks"]);
    assert_eq!(restarted["scanout_digest"], before["scanout_digest"]);
    assert_eq!(
        restarted["audio"]["guest"]["total_frames"],
        2 * AUDIO_FRAMES
    );
    if cfg!(feature = "rdp") {
        let old_image = before["image"].as_u64().unwrap();
        let fresh = client.ok(shot);
        assert!(fresh["image"].as_u64().unwrap() > old_image, "{fresh}");
        assert_eq!(fresh["timeline"], 1);
    }
    desktop.quit(&mut client);
}

fn slot_request(op: &str, state: &Value, revision: u64, request: u64) -> Value {
    json!({
        "op": op, "session": state["session"], "timeline": state["timeline"],
        "field": state["field"], "revision": revision, "request": request,
    })
}

#[test]
fn observe_reports_only_the_latest_requests_scanout_digest() {
    let mut code = vi_ntsc(FB);
    // VI_V_VIDEO starts at half-line 0x25. Wait until VI_CURRENT advances
    // past the first field start, then blank video for subsequent requests.
    code.extend([
        0x8d0a_0010, // loop: lw t2, VI_CURRENT
        0x2d4a_0026, // sltiu t2, t2, $26
        0x1540_fffd, // bnez t2, loop
        0,
        0xad00_0000, // sw zero, VI_CONTROL
        0x1000_ffff, // b .
        0,
    ]);
    let dir = out_dir("desktop-control-scanout-digest");
    let trace = dir.join("guest.trace");
    let desktop = Desktop::launch(
        &dir,
        "video",
        &rom(code),
        &["--trace", trace.to_str().unwrap()],
    );
    let (mut client, hello) = desktop.client();
    assert_eq!(hello["scanout_digest"], true);
    let observe = json!({ "op": "observe", "scanout_digest": true, "state_digest": true });
    let initial = client.ok(observe.clone());
    assert_eq!(initial.get("scanout_digest"), Some(&Value::Null));
    client.ok(slot_request("checkpoint", &initial, 0, 41));

    let step = client.step(1);
    assert_eq!(step["fields"][0]["outcome"], "field");
    let first = client.ok(observe.clone());
    let video = first.get("scanout_digest").unwrap();
    if cfg!(feature = "rdp") {
        let hash = video.as_str().unwrap().strip_prefix("640x240:").unwrap();
        assert_eq!(hash.len(), 64, "{video}");
        assert!(hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
        assert!(first["image"].is_u64());
    } else {
        assert_eq!(video, &Value::Null);
    }
    let omitted = client.ok(json!({ "op": "observe" }));
    assert!(omitted.get("scanout_digest").is_none());
    let disabled = client.ok(json!({ "op": "observe", "scanout_digest": false }));
    assert!(disabled.get("scanout_digest").is_none());
    assert_eq!(
        client.ok(observe.clone()).get("scanout_digest"),
        Some(video)
    );

    client.ok(slot_request("restore", &first, 1, 42));
    let restored = client.ok(observe.clone());
    assert_eq!(restored.get("scanout_digest"), Some(&Value::Null));
    assert_eq!(restored["state_digest"], initial["state_digest"]);
    client.step(1);
    let replayed = client.ok(observe.clone());
    assert_eq!(replayed.get("scanout_digest"), Some(video));

    let step = client.step(1);
    assert_eq!(step["fields"][0]["outcome"], "no_field");
    let blank = client.ok(observe);
    assert_eq!(blank["image"], replayed["image"]);
    assert_eq!(blank.get("scanout_digest"), Some(&Value::Null));

    desktop.quit(&mut client);
    let traced = std::fs::read_to_string(trace).unwrap();
    let mut columns = traced.lines().next().unwrap().split_ascii_whitespace();
    assert_eq!(columns.next(), Some("0"));
    assert_eq!(
        columns.next(),
        Some(first["state_digest"].as_str().unwrap())
    );
    assert_eq!(columns.next(), Some(video.as_str().unwrap_or("-")));
}

#[test]
fn poll_receipts_follow_each_field_and_clear_on_restore_and_reset() {
    // One Joybus exchange at startup leaves the pad connected and held
    // during later fields without any further controller reads.
    let mut code = vi_ntsc(FB);
    code.extend(pif_exchange(FRAMES, REPLY));
    code.extend([0x1000_ffff, 0]); // b .
    code.resize(((FRAMES - 0x400) / 4) as usize, 0);
    code.extend(frame(&[(&[1, 4, 1], 4)]));

    let dir = out_dir("desktop-control-poll-receipts");
    let desktop = Desktop::launch(&dir, "once", &rom(code), &[]);
    let (mut client, _) = desktop.client();
    let observe = json!({ "op": "observe" });
    let initial = client.ok(observe.clone());
    assert_eq!(initial.get("last_polls"), Some(&Value::Null));
    client.ok(slot_request("checkpoint", &initial, 0, 41));
    client.attach("p1", 1);
    client.ok(json!({ "op": "set", "pads": { "p1": { "buttons": ["south"] } } }));

    let first = client.step(1);
    let polls = &first["fields"][0]["polls"];
    let ticks = polls[0]["guest_ticks"].as_u64().unwrap();
    assert_eq!(
        *polls,
        json!([{ "guest_ticks": ticks, "bytes": [0x80, 0, 0, 0] }, null, null, null])
    );
    assert_eq!(
        client.ok(observe.clone())["last_polls"],
        json!({ "field": 0, "ports": polls })
    );

    let second = client.step(1);
    let no_polls = json!([null, null, null, null]);
    assert_eq!(second["fields"][0]["ports"][0], port(0x8000, 0, 0));
    assert_eq!(second["fields"][0]["polls"], no_polls);
    let before = client.ok(observe.clone());
    assert_eq!(
        before["last_polls"],
        json!({ "field": 1, "ports": no_polls })
    );

    client.ok(slot_request("restore", &before, 1, 42));
    assert_eq!(
        client.ok(observe.clone()).get("last_polls"),
        Some(&Value::Null)
    );
    let replay = client.step(1);
    assert_eq!(replay["fields"][0]["polls"], *polls);
    let before = client.ok(observe.clone());
    assert_eq!(before["last_polls"], json!({ "field": 2, "ports": polls }));

    client.ok(json!({
        "op": "reset", "session": before["session"], "timeline": before["timeline"],
        "request": 43,
    }));
    assert_eq!(client.ok(observe).get("last_polls"), Some(&Value::Null));
    desktop.quit(&mut client);
}

#[test]
fn a_checkpoint_restores_guest_output_and_retains_receipts_across_connections() {
    let dir = out_dir("desktop-control-checkpoints");
    let pcm = dir.join("guest.pcm");
    let trace = dir.join("guest.trace");
    let archives = [&pcm, &trace].map(|path| {
        let archive = path.with_added_extension("archive");
        std::fs::write(path, b"previous run").unwrap();
        std::fs::hard_link(path, &archive).unwrap();
        archive
    });
    let desktop = Desktop::launch(
        &dir,
        "audio",
        &audio_probe_with(|i| (i << 16) | (0x2000 + i)),
        &[
            "--audio-dump",
            pcm.to_str().unwrap(),
            "--trace",
            trace.to_str().unwrap(),
        ],
    );
    let (mut client, hello) = desktop.client();
    let session = &hello["session"];
    assert_eq!(hello["checkpoints"], true);
    assert_eq!(hello["state_digest"], true);
    let observe = json!({ "op": "observe" });
    let observe_digest = json!({ "op": "observe", "state_digest": true });
    let initial = client.ok(observe.clone());
    assert!(initial.get("state_digest").is_none());
    assert_eq!(initial.get("checkpoint"), Some(&Value::Null));
    assert_eq!(initial.get("last_restore"), Some(&Value::Null));
    client.error(slot_request("restore", &initial, 0, 40));

    let first = slot_request("checkpoint", &initial, 0, 41);
    let first_receipt = json!({
        "session": session, "request": 41, "field": 0, "timeline": 0,
        "guest_ticks": 0, "revision": 1,
    });
    assert_eq!(client.ok(first.clone())["checkpoint"], first_receipt);
    client.disconnect();
    let (mut client, _) = desktop.client();
    assert_eq!(client.ok(observe.clone())["checkpoint"], first_receipt);
    client.error(first);
    assert_eq!(client.ok(observe.clone())["checkpoint"], first_receipt);

    // Replace the boot checkpoint midway through the AI transfer.
    client.step(1);
    let split = client.ok(observe_digest.clone());
    let split_digest = split["state_digest"].as_str().unwrap();
    assert_eq!(split_digest.len(), 64);
    assert!(
        split_digest
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    );
    let without_digest = client.ok(json!({ "op": "observe", "state_digest": false }));
    assert!(without_digest.get("state_digest").is_none());
    assert!(split["guest_ticks"].as_u64().unwrap() > 0, "{split}");
    let played = split["audio"]["guest"]["total_frames"].as_u64().unwrap() as u32;
    assert!((1..AUDIO_FRAMES).contains(&played));
    let total = AUDIO_FRAMES + (AUDIO_FRAMES - played);
    let second_receipt = json!({
        "session": session, "request": 42, "field": 1, "timeline": 0,
        "guest_ticks": split["guest_ticks"], "revision": 2,
    });
    let second = slot_request("checkpoint", &split, 1, 42);
    assert_eq!(client.ok(second)["checkpoint"], second_receipt);

    let uninterrupted = client.step(4);
    let before = client.ok(observe_digest.clone());
    assert_ne!(before["state_digest"], split_digest);
    assert_eq!(before["field"], 5);
    assert_eq!(before["audio"]["guest"]["total_frames"], AUDIO_FRAMES);
    assert_eq!(before["checkpoint"], second_receipt);
    assert_eq!(before["last_restore"], Value::Null);

    // Every selector must identify this paused boundary and this slot revision.
    for op in ["checkpoint", "restore"] {
        for (key, wrong) in [
            ("session", json!("different-session")),
            ("timeline", json!(1)),
            ("field", split["field"].clone()),
            ("revision", first_receipt["revision"].clone()),
        ] {
            let mut request = slot_request(op, &before, 2, 43);
            request[key] = wrong;
            client.error(request);
        }
    }
    let unchanged = client.ok(observe_digest.clone());
    for key in [
        "field",
        "timeline",
        "guest_ticks",
        "halted",
        "image",
        "image_field",
        "checkpoint",
        "last_restore",
        "state_digest",
    ] {
        assert_eq!(unchanged[key], before[key], "{key}: {unchanged}");
    }
    assert_eq!(unchanged["audio"]["guest"], before["audio"]["guest"]);

    let restore = slot_request("restore", &before, 2, 44);
    let receipt = json!({
        "session": session, "request": 44, "field": 5, "timeline": 1,
        "guest_ticks": split["guest_ticks"], "revision": 2, "halted": null,
    });
    assert_eq!(client.ok(restore.clone())["restore"], receipt);
    client.disconnect();

    let (mut client, reconnected) = desktop.client();
    assert_eq!(&reconnected["session"], session);
    assert_eq!(reconnected["timeline"], 1);
    assert_eq!(reconnected["field"], 5);
    client.error(restore);
    client.error(slot_request("checkpoint", &before, 2, 45));
    let paused = client.ok(observe_digest.clone());
    assert_eq!(paused["state_digest"], split_digest);
    assert_eq!(paused["last_restore"], receipt);
    assert_eq!(paused["checkpoint"], second_receipt);
    for key in ["field", "timeline", "guest_ticks", "halted"] {
        assert_eq!(paused[key], receipt[key], "{key}: {paused}");
    }
    assert_eq!(paused["image"], Value::Null);
    assert_eq!(paused["image_field"], Value::Null);
    assert_eq!(
        paused["audio"]["guest"],
        json!({ "field": null, "last": null, "total_frames": AUDIO_FRAMES })
    );
    assert_eq!(paused["audio"]["host"]["queued_frames"], 0);
    let shot = json!({ "op": "screenshot", "path": dir.join("restored.bmp") });
    let error = client.error(shot.clone());
    assert!(error.contains("no image"), "{error}");

    let replay = client.step(4);
    for (i, (original, restored)) in uninterrupted["fields"]
        .as_array()
        .unwrap()
        .iter()
        .zip(replay["fields"].as_array().unwrap())
        .enumerate()
    {
        assert_eq!(restored["field"], 5 + i);
        assert_eq!(restored["timeline"], 1);
        assert_eq!(restored["outcome"], original["outcome"]);
        assert_eq!(restored["audio"], original["audio"]);
    }
    let continued = client.ok(observe_digest);
    assert_eq!(continued["state_digest"], before["state_digest"]);
    assert_eq!(continued["field"], 9);
    assert_eq!(continued["guest_ticks"], before["guest_ticks"]);
    assert_eq!(continued["audio"]["guest"]["total_frames"], total);
    if let Some(old_image) = before["image"].as_u64() {
        let fresh = client.ok(shot);
        assert!(fresh["image"].as_u64().unwrap() > old_image, "{fresh}");
        assert_eq!(fresh["timeline"], 1);
    }
    desktop.quit(&mut client);
    for archive in archives {
        assert_eq!(std::fs::read(archive).unwrap(), b"previous run");
    }
    let traced = std::fs::read_to_string(trace).unwrap();
    let first_field = traced.lines().next().unwrap();
    assert_eq!(
        first_field.split_ascii_whitespace().nth(1),
        Some(split_digest)
    );

    // The ROM submits an ascending stereo ramp once. After restoring,
    // the dump must repeat only the suffix from the in-flight AI transfer.
    let expected: Vec<_> = (0..AUDIO_FRAMES)
        .chain(played..AUDIO_FRAMES)
        .flat_map(|i| [i as u8, 0, i as u8, 0x20])
        .collect();
    assert_eq!(std::fs::read(pcm).unwrap(), expected);
}

#[test]
fn steps_and_observations_report_guest_and_host_audio() {
    let dir = out_dir("desktop-control-audio");
    let desktop = Desktop::launch(&dir, "audio", &audio_probe(), &[]);
    let (mut client, _) = desktop.client();
    let before = client.ok(json!({ "op": "observe" }))["audio"].clone();
    assert_eq!(
        before["guest"],
        json!({ "field": null, "last": null, "total_frames": 0 })
    );
    assert_eq!(before["host"]["output"], "unopened", "{before}");
    assert_eq!(before["host"]["queued_frames"], Value::Null);
    assert_eq!(before["host"]["written_frames"], 0);

    let step = client.step(4);
    let mut frames = 0;
    for field in step["fields"].as_array().unwrap() {
        assert_eq!(field.get("audio_pressure"), Some(&Value::Null), "unpaced");
        let audio = &field["audio"];
        assert_eq!(audio["incomplete"], false, "{field}");
        let segments = audio["segments"].as_array().unwrap();
        let sum: u64 = segments.iter().map(|s| s["frames"].as_u64().unwrap()).sum();
        assert_eq!(audio["frames"], json!(sum), "{audio}");
        for segment in segments {
            // NTSC VI clock; DACRATE + 1 clocks per sample.
            assert_eq!(segment["clock_hz"], 48_681_818, "{segment}");
            assert_eq!(segment["clocks_per_sample"], DACRATE + 1);
            assert!(segment["frames"].as_u64().unwrap() > 0);
        }
        frames += sum;
    }
    assert_eq!(frames, u64::from(AUDIO_FRAMES), "{step}");

    let audio = client.ok(json!({ "op": "observe" }))["audio"].clone();
    let guest = &audio["guest"];
    assert_eq!(guest["field"], 3, "{audio}");
    assert_eq!(guest["last"], step["fields"][3]["audio"]);
    assert_eq!(guest["total_frames"], AUDIO_FRAMES);
    let host = &audio["host"];
    // SDL's disk driver is a real output device for the desktop.
    assert_eq!(host["output"], "open", "{audio}");
    assert_eq!(host["rate"], 48_000);
    assert_eq!(host["target_frames"], 48_000 / 20);
    assert_eq!(host["max_frames"], 48_000 / 4);
    // The queue starts empty, so output starts with silence up to the
    // target, and so does each restart after an underrun. An unoptimized,
    // unpaced build can fall behind SDL's disk device between requests, so
    // underruns are bounded here, not ruled out.
    let target = 48_000 / 20;
    let underruns = host["underruns"].as_u64().unwrap();
    let silence = host["silence_frames"].as_u64().unwrap();
    assert!(underruns <= 3, "{audio}");
    assert!(
        (target..=target * (1 + underruns)).contains(&silence),
        "{audio}"
    );
    // 64 guest frames at 31.96 kHz are about 96 output frames; the 4-point
    // resampler holds back two input frames (three output frames) until
    // more input arrives.
    let written = host["written_frames"].as_u64().unwrap();
    assert!((90..=97).contains(&(written - silence)), "{audio}");
    assert!(
        host["queued_frames"].as_u64().unwrap() <= written,
        "{audio}"
    );
    assert_eq!(host["dropped_frames"], 0, "{audio}");
    assert_eq!(host["failed_writes"], 0, "{audio}");
    // SDL's disk driver lists one playback device at startup.
    assert_eq!(host["playback_devices"], 1, "{audio}");
    assert_eq!(host["devices_removed"], 0, "{audio}");
    assert_eq!(host["outputs_lost"], 0, "{audio}");
    desktop.quit(&mut client);
}

#[test]
fn paced_steps_report_pressure_at_the_first_delivery() {
    let dir = out_dir("desktop-control-audio-pressure");
    let image = audio_probe_program(vi_ntsc(FB), 4096, |_| 0x1000_2000);
    let desktop = Desktop::launch_paced(&dir, "paced", &image, &[]);
    let (mut client, hello) = desktop.client();
    let step = client.step(14);
    let fields = step["fields"].as_array().unwrap();
    assert_eq!(fields[0].get("audio_pressure"), Some(&Value::Null));
    let mut audible = false;
    let mut silent = false;
    for pair in fields.windows(2) {
        let previous = &pair[0];
        let current = &pair[1];
        assert_eq!(previous["outcome"], "field", "{previous}");
        assert_eq!(current["pacing"]["resumed"], false, "{current}");
        let pressure = current.get("audio_pressure").unwrap();
        if previous["audio"]["frames"] == 0 || current["audio"]["frames"] == 0 {
            silent = true;
            assert_eq!(pressure, &Value::Null, "{current}");
        } else {
            audible = true;
            let queued = pressure["queued_frames"].as_u64().unwrap();
            let period_ns = current["pacing"]["period_ns"].as_u64().unwrap();
            let period_frames = (period_ns * 48_000).div_ceil(1_000_000_000);
            // The SDL disk driver drains independently of the test. Use the
            // sampled depth to check the exact decision without timing it.
            assert_eq!(
                pressure,
                &json!({
                    "queued_frames": queued,
                    "period_frames": period_frames,
                    "imminent": queued < 16 + period_frames,
                }),
                "{current}"
            );
        }
    }
    assert!(audible && silent, "{step}");

    client.ok(json!({
        "op": "reset", "session": hello["session"], "timeline": 0, "request": 1,
    }));
    for attempt in 0..4 {
        let step = client.step(1);
        if step["fields"][0]["audio"]["frames"].as_u64().unwrap() > 0 {
            break;
        }
        assert!(attempt < 3, "the restarted guest produced no audio");
    }
    // As in the pacing test, a synchronous observe exhausts the server's
    // input batch before the next step. The previous field produced PCM.
    // Let the disk driver drain during the intentional pause. Check the
    // actual depth instead of assuming a particular playback rate.
    let start = Instant::now();
    let before = loop {
        let observed = client.ok(json!({ "op": "observe" }));
        let host = &observed["audio"]["host"];
        assert_eq!(host["output"], "open", "{host}");
        if host["queued_frames"] == 0 {
            break host["underruns"].as_u64().unwrap();
        }
        assert!(start.elapsed() < TIMEOUT, "queue did not drain: {host}");
        std::thread::sleep(Duration::from_millis(10));
    };
    let step = client.step(1);
    let resumed = &step["fields"][0];
    assert_eq!(resumed["pacing"]["resumed"], true, "{resumed}");
    assert_eq!(resumed.get("audio_pressure"), Some(&Value::Null));
    let observed = client.ok(json!({ "op": "observe" }));
    let host = &observed["audio"]["host"];
    assert_eq!(host["underruns"], before + 1, "{host}");
    assert_eq!(host["resume_underruns"], 1, "{host}");
    desktop.quit(&mut client);

    let blank_vi = audio_probe_program(
        vec![
            0x3c08_a440, // lui t0, VI
            0xad00_0000, // sw zero, VI_CONTROL
        ],
        4096,
        |_| 0x1000_2000,
    );
    let desktop = Desktop::launch_paced(&dir, "blank", &blank_vi, &[]);
    let (mut client, _) = desktop.client();
    let step = client.step(4);
    let fields = step["fields"].as_array().unwrap();
    assert!(
        fields[..3]
            .iter()
            .any(|field| field["audio"]["frames"].as_u64().unwrap() > 0)
    );
    for field in fields {
        assert_eq!(field["outcome"], "no_field", "{field}");
        assert_eq!(field.get("audio_pressure"), Some(&Value::Null), "{field}");
    }
    desktop.quit(&mut client);
}

#[test]
fn junk_from_a_stray_connection_does_not_stop_the_session() {
    let dir = out_dir("desktop-control-junk");
    let desktop = Desktop::launch(&dir, "junk", &probe(false, false), &[]);
    // Many blank lines, then a line longer than any request may be.
    let mut stray = desktop.connect();
    stray.writer.write_all(&vec![b'\n'; 1 << 20]).unwrap();
    let _ = stray.writer.write_all(&vec![b'x'; 200 * 1024]);
    let reply = stray.reply();
    assert!(
        reply["error"].as_str().unwrap().contains("longer than"),
        "{reply}"
    );
    drop(stray);
    // A connection that never says hello is dropped in time.
    let mut silent = desktop.connect();
    let reply = silent.reply();
    assert_eq!(reply["error"], "no `hello` in time");
    // A request before hello ends the connection.
    let mut rude = desktop.connect();
    let error = rude.error(json!({ "op": "observe" }));
    assert!(error.contains("hello"), "{error}");
    let (mut client, _) = desktop.client();
    client.attach("p1", 1);
    client.step(1);
    desktop.quit(&mut client);
}

/// The word the saving guest writes to its SRAM, and where it keeps it.
const SAVED: u32 = 0x1234_5678;
const SAVED_AT: u32 = 0x1000;

/// A guest that starts the VI, copies `SAVED` to the first word of its
/// 32 KiB SRAM with one PI DMA (PI_RD_LEN, RDRAM to cartridge), then idles.
/// With `revert`, it first spins for several fields, then copies 0xffffffff
/// over that word, restoring a blank save's bytes.
fn saving_probe(revert: bool) -> Vec<u8> {
    let copy = |from: u32| {
        [
            0x3c08_a460,        // lui t0, PI
            0x3c09_0800,        // t1 = SRAM, PI address 0x0800_0000
            0x340a_0000 | from, // t2 = the word's RDRAM address
            0x340b_0003,        // t3 = four bytes minus one
            0xad0a_0000,        // PI_DRAM_ADDR
            0xad09_0004,        // PI_CART_ADDR
            0xad0b_0008,        // PI_RD_LEN
        ]
    };
    let mut code = vi_ntsc(FB);
    code.extend(copy(SAVED_AT));
    if revert {
        code.extend([
            0x3c0c_0080, // lui t4, 0x80: 8 Mi iterations
            0x258c_ffff, // loop: addiu t4, t4, -1
            0x1580_fffe, // bnez t4, loop
            0,
        ]);
        code.extend(copy(SAVED_AT + 8)); // keep the PI DMA source eight-byte aligned
    }
    code.extend([0x1000_ffff, 0]); // idle
    code.resize(((SAVED_AT - 0x400) / 4) as usize, 0);
    code.extend([SAVED, 0, 0xffff_ffff]);
    rom(code)
}

/// A guest that starts the VI, issues a FlashRAM chip erase, and polls status.
fn flash_erase_probe() -> Vec<u8> {
    let mut code = vi_ntsc(0x2000);
    code.extend([
        0x3c08_a801, // lui t0, FlashRAM command port
        0x3c09_3c00, // lui t1, chip erase setup
        0xad09_0000, // sw t1, 0(t0)
        0x3c09_7800, // lui t1, execute erase
        0xad09_0000, // sw t1, 0(t0)
        0x3c08_a800, // lui t0, FlashRAM status port
        0x8d0a_0000, // poll: lw t2, 0(t0)
        0x1000_fffe, // b poll
        0,           // delay slot
    ]);
    let mut image = rom(code);
    image[0x3f] = 0x50; // libdragon header extension for Matsushita FlashRAM
    image
}

/// A save file of all 0xff whose temporary `.partial` path is blocked by a
/// directory, so each write fails until the directory is removed.
fn blocked_save(dir: &Path) -> PathBuf {
    let save = dir.join("saving.sav");
    std::fs::write(&save, vec![0xff; 32 * 1024]).unwrap();
    std::fs::create_dir(save.with_added_extension("partial")).unwrap();
    save
}

fn first_save_word(save: &Path) -> u32 {
    u32::from_be_bytes(std::fs::read(save).unwrap()[..4].try_into().unwrap())
}

#[test]
fn a_restore_leaves_pending_save_progress_available_for_retry() {
    let dir = out_dir("desktop-control-restore-pending");
    let save = blocked_save(&dir);
    let blank = vec![0xff; 32 * 1024];
    let mut saved = blank.clone();
    saved[..4].copy_from_slice(&SAVED.to_be_bytes());
    let blank_digest = sha256_hex(&blank);
    let saved_digest = sha256_hex(&saved);
    let desktop = Desktop::launch(
        &dir,
        "saving",
        &saving_probe(false),
        &["--save", save.to_str().unwrap()],
    );
    let (mut client, _) = desktop.client();
    let observe = json!({ "op": "observe", "save_digests": true });
    let initial = client.ok(observe.clone());
    assert_eq!(initial["save_digests"]["cartridge"], blank_digest);
    let checkpoint = client.ok(slot_request("checkpoint", &initial, 0, 50));
    let step = client.step(1);
    assert!(step["files"][0]["error"].is_string(), "{step}");

    let before = client.ok(observe.clone());
    assert_eq!(before["save_digests"]["cartridge"], saved_digest);
    let error = client.error(slot_request("restore", &before, 1, 51));
    assert!(error.contains("pending"), "{error}");
    let refused = client.ok(observe.clone());
    assert_eq!(refused["last_restore"], Value::Null);
    assert_eq!(refused["checkpoint"], checkpoint["checkpoint"]);
    for key in ["field", "timeline", "guest_ticks", "files", "save_digests"] {
        assert_eq!(refused[key], before[key], "{key}: {refused}");
    }
    assert_eq!(first_save_word(&save), 0xffff_ffff);

    // Once the file path is clear, the live guest's original write survives.
    std::fs::remove_dir(save.with_added_extension("partial")).unwrap();
    let step = client.step(1);
    assert_eq!(step["files"][0]["error"], Value::Null, "{step}");
    assert_eq!(first_save_word(&save), SAVED);
    let current = client.ok(observe.clone());
    let restored = client.ok(slot_request("restore", &current, 1, 52));
    assert_eq!(restored["restore"]["timeline"], 1);
    assert_eq!(restored["restore"]["field"], 2);
    assert_eq!(restored["restore"]["guest_ticks"], 0);
    // As for F7, the restored bytes are committed on the next field or exit.
    assert_eq!(first_save_word(&save), SAVED);
    assert_eq!(
        client.ok(observe)["save_digests"]["cartridge"],
        blank_digest
    );
    desktop.quit(&mut client);
    assert_eq!(std::fs::read(save).unwrap(), blank);
}

#[cfg(target_os = "linux")]
#[test]
fn a_save_replaced_with_a_fifo_is_left_in_place_until_retry() {
    use std::os::unix::fs::{FileTypeExt as _, MetadataExt as _};

    let dir = out_dir("desktop-control-save-fifo");
    let save = dir.join("saving.sav");
    let original = [0xff; 32 * 1024];
    std::fs::write(&save, original).unwrap();
    let desktop = Desktop::launch(
        &dir,
        "saving",
        &saving_probe(false),
        &["--save", save.to_str().unwrap()],
    );
    let (mut client, _) = desktop.client();

    std::fs::remove_file(&save).unwrap();
    assert!(
        Command::new("mkfifo")
            .arg(&save)
            .status()
            .unwrap()
            .success()
    );
    let pipe = std::fs::symlink_metadata(&save).unwrap();
    let step = client.step(1);
    assert!(step["files"][0]["error"].is_string(), "{step}");
    assert_eq!(step["files"][0]["conflict"], Value::Null, "{step}");
    let after = std::fs::symlink_metadata(&save).unwrap();
    assert!(after.file_type().is_fifo());
    assert_eq!((after.dev(), after.ino()), (pipe.dev(), pipe.ino()));

    std::fs::remove_file(&save).unwrap();
    std::fs::write(&save, original).unwrap();
    let step = client.step(1);
    assert_eq!(step["files"][0]["error"], Value::Null, "{step}");
    assert_eq!(step["files"][0]["conflict"], Value::Null, "{step}");
    assert_eq!(first_save_word(&save), SAVED);
    desktop.quit(&mut client);
}

#[cfg(any(target_os = "linux", windows))]
#[cfg_attr(windows, ignore = "requires Windows symbolic link creation privileges")]
#[test]
fn a_contested_save_rechecks_the_winning_bytes_before_retrying() {
    let dir = out_dir("desktop-control-contested");
    let other = dir.join("media");
    std::fs::create_dir(&other).unwrap();
    let save = other.join("game.sav");
    let link = dir.join("linked.sav");
    std::fs::write(&save, [0xff; 32 * 1024]).unwrap();
    #[cfg(target_os = "linux")]
    std::os::unix::fs::symlink(&save, &link).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_file(&save, &link).unwrap();
    let desktop = Desktop::launch(
        &dir,
        "saving",
        &saving_probe(false),
        &["--save", link.to_str().unwrap()],
    );
    let (mut client, _) = desktop.client();

    // Losing the referent after boot must not replace the link itself.
    std::fs::remove_file(&save).unwrap();
    let step = client.step(1);
    assert!(step["files"][0]["error"].is_string(), "{step}");
    assert!(link.is_symlink());
    assert!(!save.exists());
    std::fs::write(&save, [0xff; 32 * 1024]).unwrap();

    // Another writer holds the destination reservation across its final
    // comparison and replacement. The control session must remain responsive.
    let writer = pinch64_host::lock_save_target(&save).unwrap();
    let step = client.step(1);
    assert!(step["files"][0]["error"].is_string(), "{step}");
    assert_eq!(step["files"][0]["conflict"], Value::Null);
    assert_eq!(std::fs::read(&save).unwrap(), [0xff; 32 * 1024]);
    let theirs = [0x53; 32 * 1024];
    std::fs::write(&save, theirs).unwrap();
    drop(writer);

    // Diversion must acquire the new directory, too.
    let conflict = link.with_added_extension("conflict");
    let second = pinch64_host::lock_save_target(&conflict).unwrap();
    let step = client.step(1);
    assert!(step["files"][0]["error"].is_string(), "{step}");
    assert_eq!(step["files"][0]["conflict"], conflict.to_str().unwrap());
    assert!(!conflict.exists());
    drop(second);
    let step = client.step(1);
    assert_eq!(step["files"][0]["error"], Value::Null);
    desktop.quit(&mut client);
    assert!(link.is_symlink());
    assert_eq!(std::fs::read(save).unwrap(), theirs);
    let mut ours = [0xff; 32 * 1024];
    ours[..4].copy_from_slice(&SAVED.to_be_bytes());
    assert_eq!(std::fs::read(conflict).unwrap(), ours);
}

#[cfg(target_os = "linux")]
#[test]
fn a_revert_during_contention_must_still_check_the_winners_save() {
    let dir = out_dir("desktop-control-contested-revert");
    let save = dir.join("game.sav");
    let original = [0xff; 32 * 1024];
    std::fs::write(&save, original).unwrap();
    let desktop = Desktop::launch(
        &dir,
        "saving",
        &saving_probe(true),
        &["--save", save.to_str().unwrap()],
    );
    let (mut client, _) = desktop.client();
    let writer = std::fs::File::open(&save).unwrap();
    writer.try_lock().unwrap();
    // The guest writes SAVED and then restores the original bytes. The
    // other session has not yet published, so neither is confirmed.
    let step = client.step(60);
    assert!(step["files"][0]["error"].is_string(), "lost pending write");
    let theirs = [0x32; 32 * 1024];
    let stage = dir.join("other");
    std::fs::write(&stage, theirs).unwrap();
    std::fs::rename(stage, &save).unwrap();
    drop(writer);
    let step = client.step(1);
    let conflict = save.with_added_extension("conflict");
    assert_eq!(step["files"][0]["conflict"], json!(conflict));
    assert_eq!(step["files"][0]["error"], Value::Null);
    desktop.quit(&mut client);
    assert_eq!(std::fs::read(save).unwrap(), theirs);
    assert_eq!(std::fs::read(conflict).unwrap(), original);
}

#[test]
fn a_failed_save_write_is_reported_to_the_client_until_it_succeeds() {
    let dir = out_dir("desktop-control-save-failure");
    let save = blocked_save(&dir);
    let desktop = Desktop::launch(
        &dir,
        "saving",
        &saving_probe(false),
        &["--save", save.to_str().unwrap()],
    );
    let (mut client, _) = desktop.client();
    let file =
        |error: Value| json!([{ "file": "save", "path": save, "error": error, "conflict": null }]);
    assert_eq!(
        client.ok(json!({ "op": "observe" }))["files"],
        file(Value::Null)
    );

    // The guest changes its save in the first field, whose write fails.
    let step = client.step(1);
    let error = step["files"][0]["error"].clone();
    assert!(
        error
            .as_str()
            .is_some_and(|error| error.starts_with("cannot write the save to ")),
        "{step}"
    );
    assert_eq!(step["files"], file(error.clone()));
    assert_eq!(step["fields"][0]["files"], file(error.clone()));
    assert_eq!(client.ok(json!({ "op": "observe" }))["files"], file(error));
    assert_eq!(first_save_word(&save), 0xffff_ffff);

    // The next field's retry succeeds once the path is clear.
    std::fs::remove_dir(save.with_added_extension("partial")).unwrap();
    let step = client.step(1);
    assert_eq!(step["fields"][0]["files"], file(Value::Null), "{step}");
    assert_eq!(step["files"], file(Value::Null));
    assert_eq!(first_save_word(&save), SAVED);
    let log = desktop.quit(&mut client);
    assert_eq!(log.matches("cannot write the save").count(), 1, "{log}");
    assert!(log.contains("the save is up to date again"), "{log}");
}

/// Write block zero, optionally try a second block and read twice while the
/// first is programming, then leave the guest idle long enough to commit.
fn eeprom_probe(contend: bool) -> Vec<u8> {
    let mut code = pif_exchange(FRAMES, REPLY);
    if contend {
        for offset in [64, 128, 128] {
            code.extend(pif_exchange(FRAMES + offset, REPLY + offset));
        }
    }
    code.extend(vi_ntsc(FB));
    code.extend([0x1000_ffff, 0]); // idle
    code.resize(((FRAMES - 0x400) / 4) as usize, 0);
    for block in [0, 1] {
        code.extend(support::pif_frame(
            4,
            &[10, 1, 5, block, 1, 2, 3, 4, 5, 6, 7, 8],
            1,
        ));
    }
    code.extend(support::pif_frame(4, &[2, 8, 4, 0], 8));
    let mut image = rom(code);
    image[0x3f] = 0x10; // libdragon header extension for 4 Kbit EEPROM
    image
}

#[test]
fn buffered_eeprom_records_its_board_and_persists_both_guest_writes() {
    let dir = out_dir("desktop-control-buffered-eeprom");
    let save = dir.join("progress.sav");
    let recording = dir.join("buffered.script");
    let seed = [0x35; 2048];
    std::fs::write(&save, seed).unwrap();
    let mut image = eeprom_probe(true);
    image[0x3f] = 0x20; // 16 Kbit EEPROM
    let desktop = Desktop::launch(
        &dir,
        "buffered",
        &image,
        &[
            "--buffered-eeprom",
            "--save",
            save.to_str().unwrap(),
            "--record",
            recording.to_str().unwrap(),
        ],
    );
    let (mut client, hello) = desktop.client();
    let start = format!("start boot buffered-eeprom save {}", sha256_hex(&seed));
    assert_eq!(hello["start"], start);
    let step = client.step(2);
    assert_eq!(
        step["fields"][1]["eeprom_activity"],
        json!({"writes_accepted": 2, "writes_busy": 0, "reads_busy": 0})
    );
    for (offset, bytes) in [(64 + 16, "00"), (128 + 8, "0102030405060708")] {
        let reply = client.ok(json!({
            "op": "read_memory", "address": REPLY + offset, "length": bytes.len() / 2
        }));
        assert_eq!(reply["bytes"], bytes);
    }
    let log = desktop.quit(&mut client);
    assert!(!log.contains("EEPROM contention"), "{log}");
    let mut expected = seed;
    expected[..16].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8, 1, 2, 3, 4, 5, 6, 7, 8]);
    assert_eq!(std::fs::read(save).unwrap(), expected);
    let text = std::fs::read_to_string(recording).unwrap();
    assert_eq!(text.lines().nth(1), Some(start.as_str()));
}

#[test]
fn eeprom_contention_remains_observable_after_a_successful_commit() {
    let dir = out_dir("desktop-control-eeprom");
    let save = dir.join("eeprom.sav");
    let options = ["--save", save.to_str().unwrap()];
    let mut expected = [0x35; 512];
    std::fs::write(&save, expected).unwrap();
    expected[..8].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
    let observe = json!({ "op": "observe", "save_digests": true });
    let idle = json!({"writes_accepted": 0, "writes_busy": 0, "reads_busy": 0});
    let contended = json!({"writes_accepted": 1, "writes_busy": 1, "reads_busy": 2});

    let image = eeprom_probe(true);
    let mut desktop = Desktop::launch(&dir, "contended", &image, &options);
    let (mut client, _) = desktop.client();
    let initial = client.ok(observe.clone());
    client.ok(slot_request("checkpoint", &initial, 0, 1));
    let step = client.step(2);
    let after = client.ok(observe.clone());
    assert_eq!(after["cartridge_save_busy"], false);
    assert_eq!(after["files"][0].get("error"), Some(&Value::Null));
    assert_eq!(std::fs::read(&save).unwrap(), expected);
    // The guest received a busy reply to the second write and erased bytes
    // on the read, even though programming has finished by this point.
    let mut reply = |offset: u32, length: u32| {
        client.ok(json!({ "op": "read_memory", "address": REPLY + offset, "length": length }))
    };
    assert_eq!(reply(64 + 16, 1)["bytes"], "80");
    assert_eq!(reply(128 + 8, 8)["bytes"], "ffffffffffffffff");
    assert_eq!(after["eeprom_activity"], contended);
    assert_eq!(initial["eeprom_activity"], idle);
    assert_eq!(step["fields"][1]["eeprom_activity"], contended);

    // Restore rolls back the guest but keeps the machine's host counters.
    client.ok(slot_request("restore", &after, 1, 2));
    assert_eq!(client.ok(observe.clone())["eeprom_activity"], contended);
    client.step(2);
    let quit = client.ok(json!({ "op": "quit" }));
    assert_eq!(
        quit["eeprom_activity"],
        json!({"writes_accepted": 2, "writes_busy": 2, "reads_busy": 4})
    );
    let log = desktop.wait();
    assert_eq!(log.matches("EEPROM contention").count(), 1, "{log}");

    // A cold launch mounts only the committed block.
    let desktop = Desktop::launch(&dir, "cold", &image, &options);
    let (mut client, _) = desktop.client();
    let cold = client.ok(observe.clone());
    assert_eq!(cold["save_digests"]["cartridge"], sha256_hex(&expected));
    assert_eq!(cold["eeprom_activity"], idle);
    desktop.quit(&mut client);

    // A lone accepted write raises no warning. A reset starts fresh counters.
    let desktop = Desktop::launch(&dir, "clean", &eeprom_probe(false), &options);
    let (mut client, _) = desktop.client();
    client.step(2);
    let state = client.ok(observe.clone());
    assert_eq!(
        state["eeprom_activity"],
        json!({"writes_accepted": 1, "writes_busy": 0, "reads_busy": 0})
    );
    client.ok(json!({
        "op": "reset", "session": state["session"], "timeline": state["timeline"],
        "request": 3,
    }));
    assert_eq!(client.ok(observe)["eeprom_activity"], idle);
    let log = desktop.quit(&mut client);
    assert!(!log.contains("EEPROM contention"), "{log}");
}

#[test]
fn control_reports_flash_erase_progress_through_quit() {
    let dir = out_dir("desktop-control-flash-erase");
    let save = dir.join("flash.sav");
    let seed = vec![0x31; 128 * 1024];
    let erased = vec![0xff; seed.len()];
    std::fs::write(&save, &seed).unwrap();
    let image = flash_erase_probe();
    let options = ["--save", save.to_str().unwrap()];
    let files = json!([{ "file": "save", "path": save, "error": null, "conflict": null }]);
    let observe = json!({ "op": "observe", "save_digests": true });
    let seed_digest = sha256_hex(&seed);

    let mut desktop = Desktop::launch(&dir, "unfinished", &image, &options);
    let (mut client, _) = desktop.client();
    let initial = client.ok(observe.clone());
    assert_eq!(initial["cartridge_save_busy"], false, "{initial}");
    assert_eq!(initial.get("eeprom_activity"), Some(&Value::Null));
    assert_eq!(initial["save_digests"]["cartridge"], seed_digest);

    let step = client.step(1);
    let field = &step["fields"][0];
    assert_eq!(field["cartridge_save_busy"], true, "{field}");
    assert_eq!(field["files"], files);
    let pending = client.ok(observe.clone());
    assert_eq!(pending["cartridge_save_busy"], true, "{pending}");
    assert_eq!(pending["files"], files);
    assert_eq!(pending["save_digests"]["cartridge"], seed_digest);
    assert_eq!(std::fs::read(&save).unwrap(), seed);

    let quit = client.ok(json!({ "op": "quit" }));
    assert_eq!(quit["cartridge_save_busy"], true, "{quit}");
    assert_eq!(quit["files"], files);
    let log = desktop.wait();
    assert!(log.contains("unfinished cartridge save"), "{log}");
    assert_eq!(std::fs::read(&save).unwrap(), seed);

    // An independent output failure must still report the lost operation.
    let record = dir.join("missing").join("inputs");
    let mut desktop = Desktop::launch(
        &dir,
        "failed-recording",
        &image,
        &[
            "--save",
            save.to_str().unwrap(),
            "--record",
            record.to_str().unwrap(),
        ],
    );
    let (mut client, _) = desktop.client();
    client.step(1);
    let quit = client.call(json!({ "op": "quit" }));
    assert_eq!(quit["ok"], false, "{quit}");
    assert!(
        quit["error"]
            .as_str()
            .unwrap()
            .contains(record.to_str().unwrap())
    );
    assert_eq!(quit["cartridge_save_busy"], true, "{quit}");
    assert_eq!(quit["files"], files);
    desktop.wait_for_exit(1);
    assert_eq!(std::fs::read(&save).unwrap(), seed);

    let mut desktop = Desktop::launch(&dir, "completed", &image, &options);
    let (mut client, _) = desktop.client();
    let step = client.step(30); // The 300 ms erase fits within 30 NTSC fields.
    assert_eq!(step["fields"][0]["cartridge_save_busy"], true, "{step}");
    let field = &step["fields"][29];
    assert_eq!(field["cartridge_save_busy"], false, "{field}");
    assert_eq!(field["files"], files);
    let completed = client.ok(observe);
    assert_eq!(completed["cartridge_save_busy"], false, "{completed}");
    assert_eq!(completed["save_digests"]["cartridge"], sha256_hex(&erased));
    assert_eq!(std::fs::read(&save).unwrap(), erased);

    let quit = client.ok(json!({ "op": "quit" }));
    assert_eq!(quit["cartridge_save_busy"], false, "{quit}");
    assert_eq!(quit["files"], files);
    let log = desktop.wait();
    assert!(!log.contains("unfinished cartridge save"), "{log}");
}

#[test]
fn quit_reports_the_exit_retry_and_recording_before_replying() {
    let dir = out_dir("desktop-control-quit-save");
    let save = blocked_save(&dir);
    let record = dir.join("inputs");
    let mut desktop = Desktop::launch(
        &dir,
        "saving",
        &saving_probe(false),
        &[
            "--save",
            save.to_str().unwrap(),
            "--record",
            record.to_str().unwrap(),
        ],
    );
    let (mut client, hello) = desktop.client();
    assert_eq!(hello["quit_completion"], true);
    client.attach("last", 1);
    assert!(client.step(1)["files"][0]["error"].is_string());
    std::fs::remove_dir(save.with_added_extension("partial")).unwrap();

    let reply = client.ok(json!({ "op": "quit" }));
    assert_eq!(
        reply["files"],
        json!([{"file":"save", "path":save, "error":null, "conflict":null}])
    );
    assert_eq!(first_save_word(&save), SAVED);
    assert!(
        std::fs::read_to_string(record)
            .unwrap()
            .ends_with("end 1\n")
    );
    assert!(!desktop.control.exists());
    assert!(desktop.wait().contains("detached 1 virtual pad"));
}

#[test]
fn quit_recovers_a_published_save_changed_while_paused() {
    let dir = out_dir("desktop-control-quit-save-conflict");
    let save = dir.join("saving.sav");
    let mut ours = [0xff; 32 * 1024];
    std::fs::write(&save, ours).unwrap();
    let mut desktop = Desktop::launch(
        &dir,
        "saving",
        &saving_probe(false),
        &["--save", save.to_str().unwrap()],
    );
    let (mut client, _) = desktop.client();
    let step = client.step(1);
    assert_eq!(
        step["files"],
        json!([{ "file": "save", "path": save, "error": null, "conflict": null }]),
        "{step}"
    );
    ours[..4].copy_from_slice(&SAVED.to_be_bytes());
    assert_eq!(std::fs::read(&save).unwrap(), ours);

    // No guest field runs between the external edit and quit.
    let theirs = [0x53; 32 * 1024];
    std::fs::write(&save, theirs).unwrap();
    let conflict = save.with_added_extension("conflict");
    let reply = client.ok(json!({ "op": "quit" }));
    assert_eq!(
        reply["files"],
        json!([{ "file": "save", "path": save, "error": null, "conflict": conflict }]),
        "{reply}"
    );
    assert_eq!(std::fs::read(&save).unwrap(), theirs);
    assert_eq!(std::fs::read(&conflict).unwrap(), ours);
    let log = desktop.wait();
    assert!(
        log.contains(&format!(
            "{} was changed by another program",
            save.display()
        )),
        "{log}"
    );
    assert!(
        log.contains(&format!("the session's save is in {}", conflict.display())),
        "{log}"
    );
}

#[test]
fn quit_reports_both_failed_save_and_recording() {
    let dir = out_dir("desktop-control-quit-error");
    let save = blocked_save(&dir);
    let record = dir.join("missing").join("inputs");
    let mut desktop = Desktop::launch(
        &dir,
        "saving",
        &saving_probe(false),
        &[
            "--save",
            save.to_str().unwrap(),
            "--record",
            record.to_str().unwrap(),
        ],
    );
    let (mut client, _) = desktop.client();
    client.step(1);
    let reply = client.call(json!({ "op": "quit" }));
    assert_eq!(reply["ok"], false, "{reply}");
    let error = reply["error"].as_str().unwrap();
    assert!(error.contains("cannot write the save"), "{reply}");
    assert!(error.contains(record.to_str().unwrap()), "{reply}");
    assert!(error.contains(reply["files"][0]["error"].as_str().unwrap()));
    assert_eq!(first_save_word(&save), 0xffff_ffff);
    assert!(!record.exists());
    assert!(!desktop.control.exists());
    desktop.wait_for_exit(1);
}

#[test]
fn a_save_write_that_fails_at_exit_is_in_the_last_steps_reply() {
    let dir = out_dir("desktop-control-save-exit");
    let save = blocked_save(&dir);
    let mut desktop = Desktop::launch(
        &dir,
        "saving",
        &saving_probe(false),
        &["--save", save.to_str().unwrap(), "--frames", "2"],
    );
    let (mut client, _) = desktop.client();
    // The step and the run end together. The reply still comes after
    // the exit write, which fails too.
    let step = client.ok(json!({ "op": "step", "fields": 2 }));
    assert_eq!((&step["stop"], &step["ran"]), (&json!("frames"), &json!(2)));
    let error = &step["files"][0]["error"];
    assert!(
        error
            .as_str()
            .is_some_and(|error| error.starts_with("cannot write the save to ")),
        "{step}"
    );
    for field in step["fields"].as_array().unwrap() {
        assert_eq!(field["files"][0]["error"], *error, "{step}");
    }
    // The session then fails, and the save is unchanged.
    desktop.wait_for_exit(1);
    assert_eq!(first_save_word(&save), 0xffff_ffff);
}

#[test]
fn a_guest_that_restores_the_files_bytes_clears_the_error() {
    // The first write fails and stays blocked, but the guest then puts back
    // the bytes the file holds, so no write is pending.
    let dir = out_dir("desktop-control-save-revert");
    let save = blocked_save(&dir);
    let desktop = Desktop::launch(
        &dir,
        "saving",
        &saving_probe(true),
        &["--save", save.to_str().unwrap()],
    );
    let (mut client, _) = desktop.client();
    let step = client.step(60);
    let errors: Vec<bool> = step["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|field| !field["files"][0]["error"].is_null())
        .collect();
    let cleared = errors
        .iter()
        .position(|failing| !failing)
        .unwrap_or(errors.len());
    assert!(
        errors[0] && cleared > 1 && cleared < errors.len(),
        "the error clears after some fields: {errors:?}"
    );
    assert!(
        errors[cleared..].iter().all(|failing| !failing),
        "{errors:?}"
    );
    assert_eq!(step["files"][0]["error"], Value::Null, "{step}");
    let log = desktop.quit(&mut client);
    assert_eq!(log.matches("cannot write the save").count(), 1, "{log}");
    assert_eq!(
        log.matches("the save is up to date again").count(),
        1,
        "{log}"
    );
    assert_eq!(first_save_word(&save), 0xffff_ffff);
}

#[test]
fn a_closed_stderr_pipe_allows_save_retry_and_recording_on_quit() {
    let dir = out_dir("desktop-control-closed-stderr");
    let save = blocked_save(&dir);
    let record = dir.join("inputs.script");
    let mut desktop = Desktop::launch_with_stderr(
        &dir,
        "saving",
        &saving_probe(false),
        &[
            "--no-pacing",
            "--save",
            save.to_str().unwrap(),
            "--record",
            record.to_str().unwrap(),
        ],
        true,
    );
    let (mut client, _) = desktop.client();
    client.attach("p1", 1);
    drop(desktop.child.stderr.take().unwrap());

    let step = client.step(1);
    assert!(
        step["files"][0]["error"]
            .as_str()
            .is_some_and(|error| error.starts_with("cannot write the save to ")),
        "{step}"
    );
    assert_eq!(first_save_word(&save), 0xffff_ffff);
    std::fs::remove_dir(save.with_added_extension("partial")).unwrap();

    desktop.quit(&mut client);
    assert_eq!(first_save_word(&save), SAVED);
    let recording = std::fs::read_to_string(record).unwrap();
    assert!(recording.contains("\nstart boot save "), "{recording}");
    assert!(recording.ends_with("end 1\n"), "{recording}");
}

#[test]
fn files_lists_the_save_and_controller_paks_the_session_writes() {
    let dir = out_dir("desktop-control-files");
    let save = dir.join("game.sav");
    let paks = ["one", "two", "four"].map(|name| dir.join(format!("{name}.pak")));
    let pak_1 = vec![0x11; 32 * 1024];
    let pak_4 = vec![0x44; 32 * 1024];
    std::fs::write(&paks[0], &pak_1).unwrap();
    std::fs::write(&paks[2], &pak_4).unwrap();
    // Given out of order: the save comes first, then the Paks by controller.
    let desktop = Desktop::launch(
        &dir,
        "paks",
        &probe(false, false),
        &[
            "--port-controller-pak",
            &format!("4={}", paks[2].display()),
            "--controller-pak",
            paks[0].to_str().unwrap(),
            "--save",
            save.to_str().unwrap(),
            "--port-controller-pak",
            &format!("2={}", paks[1].display()),
        ],
    );
    let (mut client, hello) = desktop.client();
    assert_eq!(hello["save_digests"], true);
    let omitted = client.ok(json!({ "op": "observe" }));
    assert!(omitted.get("save_digests").is_none());
    assert_eq!(
        omitted["files"],
        json!([
            { "file": "save", "path": save, "error": null, "conflict": null },
            { "file": "controller_pak_1", "path": paks[0], "error": null, "conflict": null },
            { "file": "controller_pak_2", "path": paks[1], "error": null, "conflict": null },
            { "file": "controller_pak_4", "path": paks[2], "error": null, "conflict": null },
        ])
    );
    let disabled = client.ok(json!({ "op": "observe", "save_digests": false }));
    assert!(disabled.get("save_digests").is_none());
    let observe = json!({ "op": "observe", "save_digests": true });
    let mounted = client.ok(observe.clone());
    assert_eq!(mounted["ports"][3]["device"], Value::Null);
    let blank_pak = sha256_hex(&[0; 32 * 1024]);
    let blank_save = sha256_hex(&[0xff; 32 * 1024]);
    assert_eq!(
        mounted["save_digests"],
        json!({
            "cartridge": blank_save,
            "controller_paks": [sha256_hex(&pak_1), blank_pak, null, sha256_hex(&pak_4)],
        })
    );
    assert!(!save.exists());
    assert!(!paks[1].exists());
    desktop.quit(&mut client);

    // Without --save, the save is not listed.
    let pak_3 = dir.join("three.pak");
    let desktop = Desktop::launch(
        &dir,
        "pak3",
        &probe(false, false),
        &["--port-controller-pak", &format!("3={}", pak_3.display())],
    );
    let (mut client, _) = desktop.client();
    let mounted = client.ok(observe.clone());
    assert_eq!(
        mounted["files"],
        json!([{ "file": "controller_pak_3", "path": pak_3, "error": null, "conflict": null }])
    );
    assert_eq!(
        mounted["save_digests"],
        json!({ "cartridge": blank_save, "controller_paks": [null, null, blank_pak, null] })
    );
    desktop.quit(&mut client);

    // An image without a save board never writes its --save file.
    let mut image = probe(false, false);
    image[0x3c..0x40].fill(0);
    let unused = dir.join("unused.sav");
    let desktop = Desktop::launch(
        &dir,
        "boardless",
        &image,
        &["--save", unused.to_str().unwrap()],
    );
    let (mut client, _) = desktop.client();
    let empty = client.ok(observe);
    assert_eq!(empty["files"], json!([]));
    assert_eq!(
        empty["save_digests"],
        json!({ "cartridge": null, "controller_paks": [null, null, null, null] })
    );
    let log = desktop.quit(&mut client);
    assert!(log.contains("has no recognized save board"), "{log}");
    assert!(!unused.exists());
}

/// A path that is not UTF-8 is listed as displayed, not refused.
#[cfg(unix)]
#[test]
fn a_save_path_that_is_not_utf8_is_listed_as_displayed() {
    use std::os::unix::ffi::OsStrExt as _;
    let dir = out_dir("desktop-control-save-bytes");
    let save = dir.join(std::ffi::OsStr::from_bytes(b"s\xff.sav"));
    let rom = dir.join("plain.z64");
    std::fs::write(&rom, probe(false, false)).unwrap();
    let control = dir.join("plain.control");
    let mut child = Command::new(env!("CARGO_BIN_EXE_pinch64-desktop"))
        .env("SDL_VIDEO_DRIVER", "offscreen")
        .env("SDL_GAMECONTROLLER_IGNORE_DEVICES_EXCEPT", "0x0000/0x0000")
        .env("SDL_AUDIO_DRIVER", "disk")
        .env("SDL_AUDIO_DISK_OUTPUT_FILE", dir.join("plain.raw"))
        .args(["--scale", "1", "--no-pacing", "--cartridge", "--control"])
        .arg(&control)
        .arg("--save")
        .arg(&save)
        .arg(&rom)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let started = Instant::now();
    let info: Value = loop {
        let text = std::fs::read_to_string(&control).unwrap_or_default();
        if let Ok(info) = serde_json::from_str(&text) {
            break info;
        }
        assert!(child.try_wait().unwrap().is_none(), "the session exited");
        assert!(started.elapsed() < TIMEOUT, "no control file");
        std::thread::sleep(Duration::from_millis(20));
    };
    let desktop = Desktop {
        child,
        control,
        info,
        stderr: dir.join("plain.stderr"),
    };
    let (mut client, _) = desktop.client();
    let files = client.ok(json!({ "op": "observe" }))["files"].clone();
    assert_eq!(
        files,
        json!([{ "file": "save", "path": save.display().to_string(), "error": null, "conflict": null }])
    );
    client.ok(json!({ "op": "quit" }));
}

#[test]
fn a_save_file_changed_by_another_program_is_not_overwritten() {
    let dir = out_dir("desktop-control-save-conflict");
    let save = dir.join("saving.sav");
    std::fs::write(&save, vec![0xff; 32 * 1024]).unwrap();
    // An earlier session's diverted save is kept too.
    let earlier = save.with_added_extension("conflict");
    std::fs::write(&earlier, b"earlier").unwrap();
    let desktop = Desktop::launch(
        &dir,
        "saving",
        &saving_probe(true),
        &["--save", save.to_str().unwrap()],
    );
    let (mut client, _) = desktop.client();
    client.step(1);
    assert_eq!(first_save_word(&save), SAVED);

    // Another program rewrites the file in place, keeping its length.
    let mut theirs = vec![0xff; 32 * 1024];
    theirs[..4].copy_from_slice(&0xaaaa_aaaau32.to_be_bytes());
    std::fs::write(&save, &theirs).unwrap();
    // The guest's next change, putting back 0xffffffff, goes beside it.
    let diverted = save.with_added_extension("conflict-2");
    let step = client.step(60);
    let expected = json!([{
        "file": "save",
        "path": save,
        "error": null,
        "conflict": diverted,
    }]);
    assert_eq!(step["files"], expected, "{step}");
    assert_eq!(client.ok(json!({ "op": "observe" }))["files"], expected);
    let log = desktop.quit(&mut client);
    assert_eq!(std::fs::read(&save).unwrap(), theirs);
    assert_eq!(std::fs::read(&earlier).unwrap(), b"earlier");
    assert_eq!(first_save_word(&diverted), 0xffff_ffff);
    assert_eq!(
        log.matches("was changed by another program").count(),
        1,
        "{log}"
    );
    assert!(
        log.contains(&format!("the session's save is in {}", diverted.display())),
        "{log}"
    );
}

#[test]
fn the_sessions_own_writes_are_not_taken_for_another_programs() {
    // No file at boot; the guest writes its save twice, fields apart.
    let dir = out_dir("desktop-control-save-own");
    let save = dir.join("saving.sav");
    let desktop = Desktop::launch(
        &dir,
        "saving",
        &saving_probe(true),
        &["--save", save.to_str().unwrap()],
    );
    let (mut client, _) = desktop.client();
    client.step(1);
    assert_eq!(first_save_word(&save), SAVED);
    let step = client.step(60);
    assert_eq!(
        step["files"],
        json!([{ "file": "save", "path": save, "error": null, "conflict": null }]),
        "{step}"
    );
    let log = desktop.quit(&mut client);
    assert_eq!(first_save_word(&save), 0xffff_ffff);
    assert!(!save.with_added_extension("conflict").exists());
    assert!(!log.contains("another program"), "{log}");
}

/// A blank save whose file another program rewrites before the session's
/// first write, with `extra` options.
fn launch_with_their_save(dir: &Path, extra: &[&str]) -> (Desktop, PathBuf, Vec<u8>) {
    let save = dir.join("saving.sav");
    std::fs::write(&save, vec![0xff; 32 * 1024]).unwrap();
    let desktop = Desktop::launch(
        dir,
        "saving",
        &saving_probe(true),
        &[&["--save", save.to_str().unwrap()], extra].concat(),
    );
    let mut theirs = vec![0xff; 32 * 1024];
    theirs[..4].copy_from_slice(&0xaaaa_aaaau32.to_be_bytes());
    std::fs::write(&save, &theirs).unwrap();
    (desktop, save, theirs)
}

#[test]
fn a_conflict_file_changed_by_another_program_is_diverted_again() {
    let dir = out_dir("desktop-control-save-conflict-again");
    let (desktop, save, theirs) = launch_with_their_save(&dir, &[]);
    let (mut client, _) = desktop.client();
    let first = save.with_added_extension("conflict");
    let step = client.step(1);
    assert_eq!(step["files"][0]["conflict"], json!(first), "{step}");
    assert_eq!(first_save_word(&first), SAVED);
    // Another program changes the conflict file too.
    std::fs::write(&first, b"also theirs").unwrap();
    let second = save.with_added_extension("conflict-2");
    let step = client.step(60);
    assert_eq!(step["files"][0]["conflict"], json!(second), "{step}");
    assert_eq!(step["files"][0]["error"], Value::Null, "{step}");
    let log = desktop.quit(&mut client);
    assert_eq!(std::fs::read(&save).unwrap(), theirs);
    assert_eq!(std::fs::read(&first).unwrap(), b"also theirs");
    assert_eq!(first_save_word(&second), 0xffff_ffff);
    assert_eq!(
        log.matches("was changed by another program").count(),
        2,
        "{log}"
    );
}

#[test]
fn quit_recovers_a_diverted_save_changed_while_paused() {
    let dir = out_dir("desktop-control-quit-save-conflict-again");
    let (mut desktop, save, theirs) = launch_with_their_save(&dir, &[]);
    let (mut client, _) = desktop.client();
    let first = save.with_added_extension("conflict");
    let step = client.step(1);
    assert_eq!(
        step["files"],
        json!([{ "file": "save", "path": save, "error": null, "conflict": first }]),
        "{step}"
    );
    let mut ours = [0xff; 32 * 1024];
    ours[..4].copy_from_slice(&SAVED.to_be_bytes());
    assert_eq!(std::fs::read(&first).unwrap(), ours);

    std::fs::write(&first, b"also theirs").unwrap();
    let second = save.with_added_extension("conflict-2");
    let reply = client.ok(json!({ "op": "quit" }));
    assert_eq!(
        reply["files"],
        json!([{ "file": "save", "path": save, "error": null, "conflict": second }]),
        "{reply}"
    );
    assert_eq!(std::fs::read(&save).unwrap(), theirs);
    assert_eq!(std::fs::read(&first).unwrap(), b"also theirs");
    assert_eq!(std::fs::read(&second).unwrap(), ours);
    let log = desktop.wait();
    assert!(
        log.contains(&format!(
            "{} was changed by another program",
            first.display()
        )),
        "{log}"
    );
    assert!(
        log.contains(&format!("the session's save is in {}", second.display())),
        "{log}"
    );
}

#[test]
fn a_conflict_file_is_never_another_options_file() {
    // --record names what would be the first conflict file; it is written
    // only at exit, so the diverted save takes the next name.
    let dir = out_dir("desktop-control-save-conflict-reserved");
    let record = dir.join("saving.sav.conflict");
    let (desktop, save, _) = launch_with_their_save(&dir, &["--record", record.to_str().unwrap()]);
    let (mut client, _) = desktop.client();
    let step = client.step(1);
    let second = save.with_added_extension("conflict-2");
    assert_eq!(step["files"][0]["conflict"], json!(second), "{step}");
    desktop.quit(&mut client);
    assert_eq!(first_save_word(&second), SAVED);
    assert!(
        std::fs::read_to_string(&record)
            .unwrap()
            .contains("start boot")
    );
}

#[test]
fn a_failed_write_to_a_conflict_file_stays_pending_when_the_guest_reverts() {
    // The diverted file cannot be written yet. The guest then puts back the
    // bytes this session first wrote to the original file: the conflict
    // file still holds nothing, so the write stays pending until it works.
    let dir = out_dir("desktop-control-save-conflict-pending");
    let (desktop, save, theirs) = launch_with_their_save(&dir, &[]);
    let conflict = save.with_added_extension("conflict");
    let blocked = conflict.with_added_extension("partial");
    std::fs::create_dir(&blocked).unwrap();
    let (mut client, _) = desktop.client();
    let step = client.step(1);
    assert_eq!(step["files"][0]["conflict"], json!(conflict), "{step}");
    assert!(step["files"][0]["error"].is_string(), "{step}");
    let step = client.step(60);
    let entry = &step["files"][0];
    assert!(
        entry["error"].is_string(),
        "the write is still pending: {step}"
    );
    assert!(!conflict.exists());
    std::fs::remove_dir(&blocked).unwrap();
    let step = client.step(1);
    assert_eq!(step["files"][0]["error"], Value::Null, "{step}");
    desktop.quit(&mut client);
    assert_eq!(first_save_word(&conflict), 0xffff_ffff);
    assert_eq!(std::fs::read(&save).unwrap(), theirs);
}
