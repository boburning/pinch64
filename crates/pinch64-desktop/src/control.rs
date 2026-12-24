// SPDX-License-Identifier: GPL-3.0-or-later

//! `--control FILE`: virtual gamepads that an agent drives over a local
//! connection.
//!
//! The adapter listens on a loopback TCP port and writes its address and a
//! session token to `FILE`. One client at a time sends JSON requests, one per
//! line, and gets one JSON reply per request. Each pad the client attaches is
//! an SDL virtual gamepad in the adapter's own SDL instance, so it goes
//! through the same discovery, port assignment, mapping and polling as a
//! physical pad ([`crate::gamepad`]); this module only calls SDL's
//! virtual-device setters.
//!
//! The session starts paused. Guest fields run only inside a bounded `step`;
//! between steps the adapter keeps pumping SDL events. State set before a
//! step reaches SDL at the next event pump, before the step's first field is
//! sampled, and holds until changed. A step reports, per field, the state SDL
//! reported for each pad and the controller state each port received.
//!
//! When the client disconnects, quits, or the run ends, its pads are
//! released, their vibration is stopped and they are detached. Pads that
//! other clients or the host own are never touched. See the crate README for
//! the protocol.

use crate::gamepad::{self, Gamepads};
use pinch64_core::{AudioBatch, ControllerState, EepromActivity, PhysicalAddress};
use pinch64_host::{CartridgeSession, CartridgeSnapshot};
use pinch64_sdl::{HostAudio, diagnostic};
use sdl3::JoystickSubsystem;
use sdl3::gamepad::{Axis, Button};
use sdl3::joystick::{
    Joystick, JoystickType, VirtualJoystickConnection, VirtualJoystickDescription,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{ErrorKind, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The SDL name of every agent pad. SDL can name pads of one kind after the
/// first it saw, so requests name pads by their own `pad` names instead.
const DEVICE: &str = "Pinch64 agent pad";

/// The protocol version `hello` reports.
pub const PROTOCOL: u32 = 1;
/// The most fields one `step` runs.
pub const MAX_STEP: u64 = 600;
/// The most bytes one `read_memory` returns.
const MAX_MEMORY: usize = 4096;
/// The longest request line.
const MAX_LINE: usize = 64 * 1024;
/// How long each write of a reply may wait for a client that does not read.
/// A long reply takes several writes, so a slow reader can stall the adapter
/// for longer.
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a new connection has to say `hello` before it is dropped, so a
/// stray connection cannot hold the only client slot.
const HELLO_TIMEOUT: Duration = Duration::from_secs(5);

/// Gamepad buttons by position, as SDL's standard layout names them. Their
/// order is SDL's button order, so a virtual pad's button index is SDL's code.
pub const BUTTONS: [(Button, &str); 15] = [
    (Button::South, "south"),
    (Button::East, "east"),
    (Button::West, "west"),
    (Button::North, "north"),
    (Button::Back, "back"),
    (Button::Guide, "guide"),
    (Button::Start, "start"),
    (Button::LeftStick, "left_stick"),
    (Button::RightStick, "right_stick"),
    (Button::LeftShoulder, "left_shoulder"),
    (Button::RightShoulder, "right_shoulder"),
    (Button::DPadUp, "dpad_up"),
    (Button::DPadDown, "dpad_down"),
    (Button::DPadLeft, "dpad_left"),
    (Button::DPadRight, "dpad_right"),
];

/// Gamepad axes, in SDL's axis order. Sticks run -32768..=32767 with
/// positive X right and positive Y down; triggers run 0..=32767.
pub const AXES: [(Axis, &str); 6] = [
    (Axis::LeftX, "left_x"),
    (Axis::LeftY, "left_y"),
    (Axis::RightX, "right_x"),
    (Axis::RightY, "right_y"),
    (Axis::TriggerLeft, "left_trigger"),
    (Axis::TriggerRight, "right_trigger"),
];

/// The index in [`AXES`] of the first trigger.
const TRIGGERS: usize = 4;

/// SDL's gamepad value for a virtual joystick's raw trigger axis. A virtual
/// joystick's axes are raw joystick axes, -32768..=32767; SDL's gamepad
/// mapping rescales a trigger from that range to 0..=32767 in single
/// precision (`HandleJoystickAxis` for events and `SDL_GetGamepadAxis`, which
/// the adapter polls, in SDL 3.4's `SDL_gamepad.c`), so a raw 0 reads as a
/// half-pressed trigger.
fn trigger_value(raw: i16) -> i16 {
    let normalized = (i32::from(raw) + 32768) as f32 / 65535.0;
    (normalized * 32767.0) as i16
}

/// A raw axis value that SDL maps to the trigger value `value` (0..=32767):
/// the lowest near the linear estimate. Every value has one.
fn trigger_raw(value: i16) -> i16 {
    // Roughly two raw values per trigger value.
    let estimate = (i32::from(value) * 2 - 32768).clamp(-32768, 32767);
    (estimate - 4..=estimate + 4)
        .filter_map(|raw| i16::try_from(raw).ok())
        .find(|&raw| trigger_value(raw) == value)
        .expect("every trigger value has a raw value")
}

/// A complete pad state: every button and axis, in SDL's gamepad ranges.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PadState {
    pub buttons: [bool; BUTTONS.len()],
    pub axes: [i16; AXES.len()],
}

/// A pad state as a request gives it: buttons held by name, axes by name.
/// Anything not named is released or centered.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct PadInput {
    buttons: Vec<String>,
    left_x: i16,
    left_y: i16,
    right_x: i16,
    right_y: i16,
    left_trigger: i16,
    right_trigger: i16,
}

impl TryFrom<PadInput> for PadState {
    type Error = String;

    fn try_from(input: PadInput) -> Result<Self, String> {
        let mut state = Self::default();
        for name in &input.buttons {
            let index = BUTTONS
                .iter()
                .position(|(_, known)| known == name)
                .ok_or_else(|| format!("unknown button `{name}`"))?;
            state.buttons[index] = true;
        }
        for (name, value) in [
            ("left_trigger", input.left_trigger),
            ("right_trigger", input.right_trigger),
        ] {
            if value < 0 {
                return Err(format!("{name} is {value}; triggers run 0 to 32767"));
            }
        }
        state.axes = [
            input.left_x,
            input.left_y,
            input.right_x,
            input.right_y,
            input.left_trigger,
            input.right_trigger,
        ];
        Ok(state)
    }
}

/// A pad state as JSON, in the request's form.
fn state_json(pressed: impl Fn(Button) -> bool, axis: impl Fn(Axis) -> i16) -> Value {
    let mut object = serde_json::Map::new();
    let held: Vec<&str> = BUTTONS
        .iter()
        .filter(|(button, _)| pressed(*button))
        .map(|(_, name)| *name)
        .collect();
    object.insert("buttons".into(), json!(held));
    for (axis_id, name) in AXES {
        object.insert(name.into(), json!(axis(axis_id)));
    }
    Value::Object(object)
}

impl PadState {
    fn to_json(self) -> Value {
        let button = |b: Button| {
            BUTTONS
                .iter()
                .position(|(known, _)| *known == b)
                .is_some_and(|i| self.buttons[i])
        };
        let axis = |a: Axis| {
            AXES.iter()
                .position(|(known, _)| *known == a)
                .map_or(0, |i| self.axes[i])
        };
        state_json(button, axis)
    }
}

/// A controller port's state as JSON: `null` for an empty port.
pub fn port_json(state: Option<ControllerState>) -> Value {
    state.map_or(Value::Null, |state| {
        json!({
            "buttons": format!("0x{:04x}", state.buttons),
            "x": state.x,
            "y": state.y,
        })
    })
}

#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Command {
    Hello {
        token: String,
    },
    Attach {
        pad: String,
        #[serde(default)]
        port: Option<u8>,
    },
    Detach {
        pad: String,
    },
    Set {
        pads: BTreeMap<String, PadInput>,
    },
    Release,
    Reset {
        session: String,
        timeline: u64,
        request: u64,
    },
    Checkpoint(CheckpointRequest),
    Restore(CheckpointRequest),
    Step {
        fields: u64,
    },
    StepAt(StepRequest),
    Observe {
        #[serde(default)]
        state_digest: bool,
        #[serde(default)]
        scanout_digest: bool,
        #[serde(default)]
        save_digests: bool,
    },
    ReadMemory {
        address: u32,
        length: usize,
    },
    Screenshot {
        path: PathBuf,
    },
    Quit,
}

/// Retain the reply channel, without any attached pads, until the exit
/// writes and output finalization have completed.
pub struct Quit {
    id: Value,
    client: Box<Client>,
}

impl Quit {
    pub fn complete(
        mut self,
        files: Value,
        cartridge_save_busy: bool,
        eeprom_activity: Option<EepromActivity>,
        failures: &[String],
    ) {
        let mut reply = if failures.is_empty() {
            json!({ "id": self.id, "ok": true })
        } else {
            failure(self.id, failures.join("\n"))
        };
        reply["files"] = files;
        reply["cartridge_save_busy"] = json!(cartridge_save_busy);
        reply["eeprom_activity"] = eeprom_json(eeprom_activity);
        self.client.send(reply);
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckpointRequest {
    session: String,
    timeline: u64,
    field: u64,
    revision: u64,
    request: u64,
}

/// A validated timeline replacement awaiting the adapter's normal path.
#[derive(Debug, PartialEq, Eq)]
pub struct Transition {
    id: Value,
    request: u64,
    pub restore: bool,
}

/// What the adapter does next.
pub enum Next {
    /// Replace the timeline before serving any more requests.
    Transition(Transition),
    /// Run one field of the current step.
    Run,
    /// Pump SDL events, then serve again: a request waits for them.
    Pump,
    /// Nothing to do: wait briefly, pump events and serve again.
    Idle,
    /// The client asked the adapter to quit.
    Quit(Quit),
}

/// The last new image the window presented.
#[derive(Clone, Copy, Debug)]
pub struct Image {
    /// Counts presented images from 1.
    pub serial: u64,
    /// The field whose request presented it.
    pub field: u64,
}

/// The adapter's state that requests observe.
pub struct View<'a> {
    pub gamepads: Option<&'a mut Gamepads>,
    pub keyboard_controller: bool,
    pub session: &'a CartridgeSession,
    pub pending_write: bool,
    #[cfg(feature = "native-cpu")]
    pub native: Option<&'a pinch64_core::NativeCpu>,
    /// The next field to run.
    pub field: u64,
    pub timeline: u64,
    pub image: Option<Image>,
    /// New scanout from the last request, independent of the retained image.
    pub scanout: Option<(u16, u16, &'a [u32])>,
    /// Whether the window has keyboard focus. Without it SDL ignores gamepad
    /// input unless background events are allowed.
    pub focus: bool,
    pub halted: Option<String>,
    pub audio: AudioView<'a>,
    pub last_polls: Option<&'a Polls>,
    /// Each file the session writes, with its last write's error, built
    /// only when a request reports it.
    pub files: &'a dyn Fn() -> Value,
    /// Save the presented image as BMP.
    pub screenshot: &'a mut dyn FnMut(&Path) -> Result<(), String>,
}

impl View<'_> {
    fn rsp_engine(&self) -> &'static str {
        if self.session.native_rsp() {
            "native"
        } else {
            "reference"
        }
    }

    fn engine(&self) -> &'static str {
        #[cfg(feature = "native-cpu")]
        if self.native.is_some() {
            return "native";
        }
        "reference"
    }
}

/// Read the current attachment on each request. A reset can replace the
/// device and a failed rebuild can leave only a retained presentation frame.
#[cfg(feature = "rdp")]
fn renderer_status(session: &CartridgeSession) -> Value {
    let Some(device) = session.renderer_device() else {
        let status = if session.renderer_recovery_pending() {
            "recovery_pending"
        } else {
            "unavailable"
        };
        return json!({ "status": status });
    };
    json!({
        "status": "attached",
        "backend": "parallel-rdp-vulkan",
        "rdram_imported": device.rdram_imported,
        "profile": device.profile,
        "device": {
            "name": device.device_name,
            "api_version": device.api_version,
            "vendor_id": device.vendor_id,
            "device_id": device.device_id,
            "device_type": device.device_type,
            "driver_id": device.driver_id,
            "driver_version": device.driver_version,
        },
    })
}

#[cfg(not(feature = "rdp"))]
fn renderer_status(_: &CartridgeSession) -> Value {
    json!({ "status": "not_built" })
}

/// Audio as `observe` reports it, by stage.
pub struct AudioView<'a> {
    /// The last request that ran and the guest PCM it produced.
    pub last: Option<(u64, &'a GuestAudio)>,
    /// Guest PCM frames produced since the adapter started.
    pub total_frames: u64,
    /// Host delivery, measured only when a request reports it.
    pub host: &'a dyn Fn() -> HostAudio,
}

/// One request's guest PCM, as the AI captured it, before any host
/// processing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GuestAudio {
    /// `(frames, clock_hz, clocks_per_sample)` for each rate the guest used,
    /// in order.
    pub segments: Vec<(usize, u32, u16)>,
    /// The capture lost frames (see [`AudioBatch::incomplete`]).
    pub incomplete: bool,
}

impl GuestAudio {
    pub fn new(batches: &[AudioBatch]) -> Self {
        Self {
            segments: batches
                .iter()
                .filter(|batch| !batch.samples.is_empty())
                .map(|batch| (batch.samples.len(), batch.clock_hz, batch.clocks_per_sample))
                .collect(),
            incomplete: batches.iter().any(|batch| batch.incomplete),
        }
    }

    pub fn frames(&self) -> usize {
        self.segments.iter().map(|&(frames, ..)| frames).sum()
    }

    fn to_json(&self) -> Value {
        let segments: Vec<Value> = self
            .segments
            .iter()
            .map(|&(frames, clock_hz, clocks_per_sample)| {
                json!({
                    "frames": frames,
                    "clock_hz": clock_hz,
                    "clocks_per_sample": clocks_per_sample,
                })
            })
            .collect();
        json!({
            "frames": self.frames(),
            "segments": segments,
            "incomplete": self.incomplete,
        })
    }
}

fn eeprom_json(activity: Option<EepromActivity>) -> Value {
    activity.map_or(Value::Null, |counts| {
        json!({
            "writes_accepted": counts.writes_accepted,
            "writes_busy": counts.writes_busy,
            "reads_busy": counts.reads_busy,
        })
    })
}

fn host_audio_json(audio: HostAudio) -> Value {
    json!({
        "output": audio.output,
        "rate": audio.rate,
        "queued_frames": audio.queued_frames,
        "target_frames": audio.target_frames,
        "max_frames": audio.max_frames,
        "written_frames": audio.written_frames,
        "silence_frames": audio.silence_frames,
        "underruns": audio.underruns,
        "resume_underruns": audio.resume_underruns,
        "dropped_frames": audio.dropped_frames,
        "failed_writes": audio.failed_writes,
        "playback_devices": audio.playback_devices,
        "devices_removed": audio.devices_removed,
        "outputs_lost": audio.outputs_lost,
    })
}

/// Last reply per port issued during one field request. Reading the
/// observation never drives the device or consumes the pending DMA.
#[derive(serde::Serialize)]
pub struct Polls {
    field: u64,
    ports: [Value; gamepad::PORTS],
}

impl Polls {
    pub fn capture(session: &CartridgeSession, field: u64, start: u64) -> Self {
        let ports = std::array::from_fn(|port| match session.machine().last_cartridge_poll(port) {
            Some((time, bytes)) if time.ticks() >= start => {
                json!({ "guest_ticks": time.ticks(), "bytes": bytes })
            }
            _ => Value::Null,
        });
        Self { field, ports }
    }
}

#[derive(serde::Serialize)]
pub struct Pacing {
    pub period_ns: u128,
    pub delay_ns: u128,
    pub late_ns: u128,
    pub rebased: bool,
    pub resumed: bool,
}

/// One field a step ran.
pub struct FieldRun<'a> {
    pub polls: &'a Polls,
    /// Guest period and pre-sleep pacing decision, if another request can run.
    pub pacing: Option<Pacing>,
    pub audio_pressure: Option<pinch64_sdl::AudioPressure>,
    /// The adapter will finish the session after this request.
    pub last: bool,
    pub timeline: u64,
    pub field: u64,
    /// `field`, `no_field` or `halted`.
    pub outcome: &'static str,
    pub halt: Option<String>,
    /// Each port as the field received it, including an absent controller 1.
    pub ports: [Option<ControllerState>; gamepad::PORTS],
    /// A new image this field's request presented.
    pub image: Option<u64>,
    /// The guest PCM this field's request produced.
    pub audio: GuestAudio,
    pub cartridge_save_busy: bool,
    pub eeprom_activity: Option<EepromActivity>,
    /// Each file the session writes, after this field's writes.
    pub files: Value,
}

struct Pad {
    name: String,
    /// The handle the setters use; the connection detaches the pad when
    /// dropped.
    joystick: Joystick,
    _connection: VirtualJoystickConnection,
    state: PadState,
}

/// A request that waits for the next event pump.
enum Waiting {
    Attach {
        id: Value,
        pad: String,
        port: Option<usize>,
    },
    Detach {
        id: Value,
        pad: String,
        port: Option<usize>,
    },
}

#[derive(Debug, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct StepRequest {
    session: String,
    timeline: u64,
    field: u64,
    request: u64,
    fields: u64,
}

#[derive(serde::Serialize)]
struct StepReceipt {
    #[serde(flatten)]
    start: StepRequest,
    stop: String,
    ran: u64,
    next_field: u64,
}

struct Step {
    guard: Option<StepRequest>,
    id: Value,
    remaining: u64,
    fields: Vec<Value>,
}

impl Step {
    // Publish the compact receipt before attempting to send the potentially
    // large field list. Disconnect and failed sends must not lose progress.
    fn record(&mut self, last: &mut Option<StepReceipt>, stop: &str) -> bool {
        let Some(start) = self.guard.take() else {
            return false;
        };
        let ran = self.fields.len() as u64;
        *last = Some(StepReceipt {
            next_field: start.field + ran,
            start,
            ran,
            stop: stop.to_owned(),
        });
        true
    }
}

struct Client {
    stream: TcpStream,
    /// Bytes received; those before `start` are consumed.
    input: Vec<u8>,
    start: usize,
    connected: Instant,
    hello: bool,
    pads: Vec<Pad>,
    waiting: Option<Waiting>,
    step: Option<Step>,
}

/// The listening socket and the control file that names it. Open it before
/// creating any other output file, so that a session given another session's
/// control file refuses before it truncates anything.
pub struct Endpoint {
    listener: TcpListener,
    file: PathBuf,
    token: String,
}

pub struct Control {
    endpoint: Endpoint,
    joysticks: JoystickSubsystem,
    identity: Value,
    session: String,
    last_step: Option<StepReceipt>,
    last_reset: Option<Value>,
    last_restore: Option<Value>,
    // Independent of F5/F7. Keep the renderer and machine snapshot off
    // the adapter loop's stack and expose only its capture receipt.
    slot: Option<Box<CartridgeSnapshot>>,
    revision: u64,
    checkpoint: Option<Value>,
    client: Option<Client>,
}

/// A hard-to-guess token: SipHash with the standard library's randomly
/// keyed hasher. It keeps other local users' processes from driving the
/// session by accident; it is not a security boundary.
fn token() -> String {
    use std::hash::BuildHasher as _;
    let state = std::collections::hash_map::RandomState::new();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let parts = [
        state.hash_one((nanos, std::process::id(), 0u8)),
        state.hash_one((nanos, std::process::id(), 1u8)),
    ];
    format!("{:016x}{:016x}", parts[0], parts[1])
}

impl Endpoint {
    /// Listen on a loopback port and write `{"address", "token", "pid",
    /// "protocol"}` to `file`, which must not exist: another session may own
    /// it.
    pub fn open(file: &Path) -> Result<Self, String> {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .map_err(|e| format!("cannot listen for a control client: {e}"))?;
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("cannot listen for a control client: {e}"))?;
        let address = listener
            .local_addr()
            .map_err(|e| format!("cannot listen for a control client: {e}"))?;
        let token = token();
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut out = options.open(file).map_err(|e| {
            if e.kind() == ErrorKind::AlreadyExists {
                format!(
                    "{} already exists: another session may own it; remove it or choose another --control file",
                    file.display()
                )
            } else {
                format!("cannot create {}: {e}", file.display())
            }
        })?;
        let contents = json!({
            "address": address.to_string(),
            "token": token,
            "pid": std::process::id(),
            "protocol": PROTOCOL,
        });
        writeln!(out, "{contents}")
            .and_then(|()| out.sync_all())
            .map_err(|e| {
                // Not ours to keep: a retry would find it and refuse.
                let _ = std::fs::remove_file(file);
                format!("cannot write {}: {e}", file.display())
            })?;
        diagnostic!("control: listening on {address} (see {})", file.display());
        Ok(Self {
            listener,
            file: file.to_path_buf(),
            token,
        })
    }
}

/// Remove the control file, unless it no longer names this session.
impl Drop for Endpoint {
    fn drop(&mut self) {
        if std::fs::read_to_string(&self.file).is_ok_and(|text| text.contains(&self.token)) {
            let _ = std::fs::remove_file(&self.file);
        }
    }
}

impl Control {
    /// Serve clients on `endpoint`, with SDL's joystick subsystem for
    /// virtual pads. `identity` goes into `hello`'s reply.
    pub fn new(endpoint: Endpoint, joysticks: JoystickSubsystem, identity: Value) -> Self {
        Self {
            endpoint,
            joysticks,
            identity,
            // A public run identifier, independent of the endpoint token.
            session: token(),
            last_step: None,
            last_reset: None,
            last_restore: None,
            slot: None,
            revision: 0,
            checkpoint: None,
            client: None,
        }
    }

    /// Accept a client, read its requests and answer those that can be
    /// answered now. Call once per adapter loop, after pumping events.
    pub fn serve(&mut self, view: &mut View<'_>) -> Next {
        // A client that disconnected frees the session before the next one
        // is accepted.
        if let Some(client) = self.client.as_mut()
            && !client.read()
        {
            diagnostic!("control: the client disconnected");
            self.disconnect(view.gamepads.as_deref_mut(), "disconnected");
            // Its pads leave SDL at the next event pump.
            return Next::Pump;
        }
        if let Some(client) = self.client.as_mut()
            && !client.hello
            && client.connected.elapsed() > HELLO_TIMEOUT
            // A request already received is answered first.
            && !client.input[client.start..].contains(&b'\n')
        {
            client.send(failure(Value::Null, "no `hello` in time".into()));
            self.disconnect(view.gamepads.as_deref_mut(), "no hello");
        }
        self.accept();
        let Some(client) = self.client.as_mut() else {
            return Next::Idle;
        };
        if let Some(waiting) = client.waiting.take() {
            let before = client.pads.len();
            let reply = client.resolve(waiting, view.gamepads.as_deref());
            client.send(reply);
            if client.pads.len() < before {
                // A refused attach dropped its SDL connection. Consume the
                // removal before answering a pipelined port observation.
                return Next::Pump;
            }
        }
        if let Some(step) = &client.step {
            // A keyboard reset or load can intervene on any event pump,
            // including the one immediately after accepting the command.
            if step
                .guard
                .as_ref()
                .is_some_and(|start| start.timeline != view.timeline)
            {
                client.finish_step(
                    "timeline_changed",
                    view.field,
                    (view.files)(),
                    &mut self.last_step,
                );
                return Next::Pump;
            }
            return Next::Run;
        }
        let next = loop {
            let Some(client) = self.client.as_mut() else {
                return Next::Pump;
            };
            if client.waiting.is_some() || client.step.is_some() {
                break Next::Pump;
            }
            let line = match client.line() {
                None => break Next::Idle,
                Some(Ok(line)) => line,
                Some(Err(e)) => {
                    client.send(failure(Value::Null, e));
                    // The connection's framing is lost.
                    self.disconnect(view.gamepads.as_deref_mut(), "a request line too long");
                    return Next::Pump;
                }
            };
            match self.request(&line, view) {
                Next::Idle => {}
                next => break next,
            }
        };
        if let Some(client) = self.client.as_mut() {
            client.apply();
        }
        next
    }

    fn accept(&mut self) {
        loop {
            let stream = match self.endpoint.listener.accept() {
                Ok((stream, _)) => stream,
                Err(e) if e.kind() == ErrorKind::WouldBlock => return,
                Err(e) => {
                    diagnostic!("control: cannot accept a client: {e}");
                    return;
                }
            };
            let mut client = Client {
                stream,
                input: Vec::new(),
                start: 0,
                connected: Instant::now(),
                hello: false,
                pads: Vec::new(),
                waiting: None,
                step: None,
            };
            if client.stream.set_nonblocking(true).is_err() {
                continue;
            }
            if self.client.is_some() {
                client.send(failure(
                    Value::Null,
                    "busy: another client controls this session".into(),
                ));
                continue;
            }
            diagnostic!("control: a client connected");
            self.client = Some(client);
        }
    }

    /// Run one request line. Returns what the adapter does next; a request
    /// that waits for the event pump leaves `waiting` set.
    fn request(&mut self, line: &str, view: &mut View<'_>) -> Next {
        let client = self.client.as_mut().expect("serving a client");
        let mut request: Value = match serde_json::from_str(line) {
            Ok(request) => request,
            Err(e) => {
                client.send(failure(Value::Null, format!("not JSON: {e}")));
                return Next::Idle;
            }
        };
        let id = request
            .as_object_mut()
            .and_then(|object| object.remove("id"))
            .unwrap_or(Value::Null);
        let command: Command = match serde_json::from_value(request) {
            Ok(command) => command,
            Err(e) => {
                client.send(failure(id, format!("bad request: {e}")));
                return Next::Idle;
            }
        };
        if !client.hello && !matches!(command, Command::Hello { .. }) {
            client.send(failure(
                id,
                "send `hello` with the session token first".into(),
            ));
            self.disconnect(view.gamepads.as_deref_mut(), "no hello");
            return Next::Pump;
        }
        let restoring = matches!(command, Command::Restore(_));
        let mut next = Next::Idle;
        let result = match command {
            Command::Hello { .. } if client.hello => Err("`hello` was already accepted".into()),
            Command::Hello { token } => {
                if token != self.endpoint.token {
                    client.send(failure(id, "wrong token".into()));
                    self.disconnect(view.gamepads.as_deref_mut(), "a wrong token");
                    return Next::Pump;
                }
                client.hello = true;
                let mut reply = self.identity.clone();
                reply["protocol"] = json!(PROTOCOL);
                reply["session"] = json!(self.session);
                reply["field"] = json!(view.field);
                reply["timeline"] = json!(view.timeline);
                reply["step_at"] = json!(true);
                reply["max_step"] = json!(MAX_STEP);
                reply["checkpoints"] = json!(true);
                reply["state_digest"] = json!(true);
                reply["scanout_digest"] = json!(true);
                reply["save_digests"] = json!(true);
                reply["controller_polls"] = json!(true);
                reply["quit_completion"] = json!(true);
                reply["timing_contract"] = json!("exact");
                reply["engine"] = json!(view.engine());
                reply["rsp_engine"] = json!(view.rsp_engine());
                reply["renderer"] = renderer_status(view.session);
                reply["keyboard_controller"] = json!(view.keyboard_controller);
                reply["ports"] = ports_json(view.gamepads.as_deref(), &client.pads);
                reply["focus"] = json!(view.focus);
                Ok(reply)
            }
            Command::Attach { pad, port } => {
                let port = match port {
                    None => Ok(None),
                    Some(port @ 1..=4) => Ok(Some(usize::from(port) - 1)),
                    Some(port) => Err(format!("port {port} is not 1 to 4")),
                };
                port.and_then(|port| {
                    if view.gamepads.is_none() {
                        return Err("SDL gamepads are unavailable in this session".into());
                    }
                    client.attach(&self.joysticks, &pad)?;
                    client.waiting = Some(Waiting::Attach {
                        id: id.clone(),
                        pad,
                        port,
                    });
                    Ok(Value::Null)
                })
            }
            Command::Detach { pad } => client.find(&pad).map(|index| {
                let port = client.port(index, view.gamepads.as_deref());
                if let (Some(port), Some(gamepads)) = (port, view.gamepads.as_deref_mut()) {
                    gamepads.rumble(port, false);
                }
                client.pads.remove(index);
                client.waiting = Some(Waiting::Detach {
                    id: id.clone(),
                    pad,
                    port,
                });
                Value::Null
            }),
            Command::Set { pads } => client.set(pads).map(|()| json!({})),
            Command::Release => {
                for pad in &mut client.pads {
                    pad.state = PadState::default();
                }
                Ok(json!({}))
            }
            Command::Step { fields } => client.start_step(&id, fields, None),
            Command::StepAt(start) => {
                if start.session != self.session {
                    Err("step_at names a different session".into())
                } else if start.timeline != view.timeline || start.field != view.field {
                    Err(format!(
                        "expected current timeline {} and field {}",
                        view.timeline, view.field
                    ))
                } else if self
                    .last_step
                    .as_ref()
                    .is_some_and(|last| start.request <= last.start.request)
                {
                    Err("step_at needs a newer request number".into())
                } else if start.field.checked_add(start.fields).is_none() {
                    Err("step_at field range overflows".into())
                } else {
                    client.start_step(&id, start.fields, Some(start))
                }
            }
            Command::Reset {
                session,
                timeline,
                request,
            } => {
                if session != self.session {
                    Err("reset names a different session".into())
                } else if timeline != view.timeline {
                    Err(format!("reset needs current timeline {}", view.timeline))
                } else {
                    return Next::Transition(Transition {
                        id,
                        request,
                        restore: false,
                    });
                }
            }
            Command::Checkpoint(boundary) | Command::Restore(boundary) => {
                if boundary.session != self.session {
                    Err("checkpoint names a different session".into())
                } else if boundary.timeline != view.timeline {
                    Err(format!("expected current timeline {}", view.timeline))
                } else if boundary.field != view.field {
                    Err(format!("expected current field {}", view.field))
                } else if boundary.revision != self.revision {
                    Err(format!(
                        "expected current checkpoint revision {}",
                        self.revision
                    ))
                } else if restoring {
                    if self.slot.is_none() {
                        Err("no checkpoint in this session".into())
                    } else if view.pending_write {
                        Err("restore refused while a save write is pending".into())
                    } else {
                        return Next::Transition(Transition {
                            id,
                            request: boundary.request,
                            restore: true,
                        });
                    }
                } else if let Some(snapshot) = view.session.snapshot() {
                    self.slot = Some(Box::new(snapshot));
                    self.revision += 1;
                    self.checkpoint = Some(json!({
                        "session": self.session, "request": boundary.request,
                        "timeline": view.timeline, "field": view.field,
                        "revision": self.revision,
                        "guest_ticks": view.session.machine().observe_cpu().time.ticks(),
                    }));
                    Ok(json!({ "checkpoint": self.checkpoint }))
                } else {
                    Err("checkpoint unavailable at this renderer boundary".into())
                }
            }
            Command::Observe {
                state_digest,
                scanout_digest,
                save_digests,
            } => {
                let mut reply = observe(view, &client.pads);
                if state_digest || scanout_digest || save_digests {
                    // Pump SDL between pipelined digests so a paused
                    // window keeps processing events.
                    next = Next::Pump;
                }
                if scanout_digest {
                    reply["scanout_digest"] = json!(view.scanout.map(|(width, height, pixels)| {
                        pinch64_host::trace_video(width, height, pixels)
                    }));
                    reply["scanout_capture_stage"] = json!("renderer_scanout");
                    // The last completed request ran the field before the next one.
                    reply["scanout_field"] = json!(view.scanout.is_some().then(|| view.field - 1));
                }
                if save_digests {
                    reply["save_digests"] = mounted_save_digests(view.session);
                }
                if state_digest {
                    reply["state_digest"] = json!(hex(&view.session.machine().state_digest()));
                }
                reply["session"] = json!(self.session);
                reply["last_step"] = json!(self.last_step);
                reply["last_reset"] = json!(self.last_reset);
                reply["checkpoint"] = json!(self.checkpoint);
                reply["last_restore"] = json!(self.last_restore);
                Ok(reply)
            }
            Command::ReadMemory { address, length } => {
                if !(1..=MAX_MEMORY).contains(&length) {
                    Err(format!("length is {length}; read 1 to {MAX_MEMORY} bytes"))
                } else {
                    view.session
                        .machine()
                        .observe_bytes(PhysicalAddress(address), length)
                        .map(|bytes| {
                            json!({ "address": address, "bytes": hex(bytes), "field": view.field, "timeline": view.timeline })
                        })
                        .ok_or_else(|| format!("{length} bytes at {address:#x} are not observable"))
                }
            }
            Command::Screenshot { path } => match view.image {
                _ if !path.is_absolute() => Err(format!(
                    "{}: give an absolute path; the adapter's working directory is not the client's",
                    path.display()
                )),
                None => Err("no image has been presented on this timeline".into()),
                Some(image) => (view.screenshot)(&path).map(|()| {
                    json!({
                        "path": path,
                        "capture_stage": "presented_window",
                        "image": image.serial,
                        "image_field": image.field,
                        "timeline": view.timeline,
                        "field": view.field,
                    })
                }),
            },
            Command::Quit => {
                let client = self
                    .disconnect(view.gamepads.as_deref_mut(), "quit")
                    .expect("a quit request has a client");
                return Next::Quit(Quit {
                    id,
                    client: Box::new(client),
                });
            }
        };
        match result {
            // Answered when the pump or the step completes.
            Ok(Value::Null) => {}
            Ok(mut reply) => {
                reply["id"] = id;
                reply["ok"] = json!(true);
                client.send(reply);
            }
            Err(e) => client.send(failure(id, e)),
        }
        next
    }

    pub fn checkpoint(&self) -> &CartridgeSnapshot {
        self.slot.as_deref().expect("validated restore")
    }

    /// Keep the receipt even if the client goes away before reading it.
    pub fn transition_completed(
        &mut self,
        action: Transition,
        session: &CartridgeSession,
        field: u64,
        timeline: u64,
        applied: bool,
    ) {
        if !applied {
            if let Some(client) = self.client.as_mut() {
                client.send(failure(
                    action.id,
                    "checkpoint restore failed. Check renderer and halt status before retrying"
                        .into(),
                ));
            }
            return;
        }
        let mut receipt = json!({
            "session": self.session,
            "request": action.request,
            "field": field,
            "timeline": timeline,
            "guest_ticks": session.machine().observe_cpu().time.ticks(),
            "halted": session.halted().map(|halt| format!("{halt:?}")),
        });
        let name = if action.restore {
            receipt["revision"] = json!(self.revision);
            self.last_restore = Some(receipt.clone());
            "restore"
        } else {
            self.last_reset = Some(receipt.clone());
            "reset"
        };
        if let Some(client) = self.client.as_mut() {
            client.send(json!({ "id": action.id, "ok": true, (name): receipt }));
        }
    }

    /// The SDL state of the client's pads, read just before a field samples
    /// its input.
    pub fn readings(&self, gamepads: Option<&Gamepads>) -> Value {
        let Some(client) = &self.client else {
            return json!({});
        };
        let mut readings = serde_json::Map::new();
        for (index, pad) in client.pads.iter().enumerate() {
            let port = client.port(index, gamepads);
            let sdl = port
                .and_then(|port| gamepads?.pad(port))
                .map(|sdl| state_json(|button| sdl.button(button), |axis| sdl.axis(axis)));
            readings.insert(
                pad.name.clone(),
                json!({ "port": port.map(|port| port + 1), "sdl": sdl }),
            );
        }
        Value::Object(readings)
    }

    /// Record a field the step ran; finish the step after its last field or
    /// a halt.
    pub fn field_run(
        &mut self,
        run: FieldRun<'_>,
        readings: Value,
        gamepads: Option<&Gamepads>,
        focus: bool,
    ) {
        let Some(client) = self.client.as_mut() else {
            return;
        };
        let Some(step) = client.step.as_mut() else {
            return;
        };
        let files = run.files;
        let ports = run.ports.map(port_json);
        let rumble: Vec<Value> = (0..gamepad::PORTS)
            .map(|port| rumble_json(gamepads, port))
            .collect();
        step.fields.push(json!({
            "field": run.field,
            "timeline": run.timeline,
            "outcome": run.outcome,
            "halt": run.halt,
            "image": run.image,
            "audio": run.audio.to_json(),
            "pads": readings,
            "ports": ports,
            "polls": run.polls.ports,
            "pacing": run.pacing,
            "audio_pressure": run.audio_pressure.map(|sample| json!({
                "queued_frames": sample.queued_frames,
                "period_frames": sample.period_frames,
                "imminent": sample.imminent,
            })),
            "rumble": rumble,
            "focus": focus,
            "cartridge_save_busy": run.cartridge_save_busy,
            "eeprom_activity": eeprom_json(run.eeprom_activity),
            "files": files,
        }));
        step.remaining -= 1;
        // Even when the step also ends here, finish() must report the
        // frame limit and include the results of the exit writes.
        if run.last {
            return;
        }
        let stop = if run.halt.is_some() {
            Some("halted")
        } else if step.remaining == 0 {
            Some("fields")
        } else {
            None
        };
        if let Some(stop) = stop {
            client.finish_step(stop, run.field + 1, files, &mut self.last_step);
        }
    }

    /// The run is ending (`frames` or `quit`): answer a step in progress
    /// with that stop reason and the `files` after the exit writes, and
    /// clean up the client's pads.
    pub fn finish(
        &mut self,
        stop: &str,
        next_field: u64,
        files: Value,
        gamepads: Option<&mut Gamepads>,
    ) {
        if let Some(client) = self.client.as_mut() {
            client.finish_step(stop, next_field, files, &mut self.last_step);
        }
        self.disconnect(gamepads, stop);
    }

    /// Release, stop and detach the client's pads and return the connection.
    fn disconnect(&mut self, gamepads: Option<&mut Gamepads>, why: &str) -> Option<Client> {
        let mut client = self.client.take()?;
        if let Some(mut step) = client.step.take() {
            step.record(&mut self.last_step, "cancelled");
            client.send(failure(step.id, format!("the step was cancelled: {why}")));
        }
        if let Some(Waiting::Attach { id, .. } | Waiting::Detach { id, .. }) = client.waiting.take()
        {
            client.send(failure(id, format!("cancelled: {why}")));
        }
        let ports: Vec<usize> = (0..client.pads.len())
            .filter_map(|index| client.port(index, gamepads.as_deref()))
            .collect();
        if let Some(gamepads) = gamepads {
            for port in ports {
                gamepads.rumble(port, false);
            }
        }
        for pad in &mut client.pads {
            pad.state = PadState::default();
        }
        client.apply();
        let count = client.pads.len();
        client.pads.clear();
        if count > 0 {
            diagnostic!("control: detached {count} virtual pad(s) ({why})");
        }
        Some(client)
    }
}

fn failure(id: Value, error: String) -> Value {
    json!({ "id": id, "ok": false, "error": error })
}

fn rumble_json(gamepads: Option<&Gamepads>, port: usize) -> Value {
    match gamepads {
        Some(gamepads) if gamepads.pad(port).is_some() => {
            let (on, refused) = gamepads.rumble_state(port);
            json!({ "on": on, "refused": refused })
        }
        _ => Value::Null,
    }
}

/// Each port's pad, whoever owns it: its SDL name, OS path and state, and
/// for the client's own pads, its name.
fn ports_json(gamepads: Option<&Gamepads>, pads: &[Pad]) -> Value {
    let ports: Vec<Value> = (0..gamepad::PORTS)
        .map(|port| {
            let Some(sdl) = gamepads.and_then(|gamepads| gamepads.pad(port)) else {
                return json!({
                    "port": port + 1,
                    "device": null,
                    "path": null,
                    "pad": null,
                    "sdl": null,
                    "rumble": null,
                });
            };
            let id = sdl.id().ok();
            let owned = pads
                .iter()
                .find(|pad| Some(pad.joystick.id()) == id)
                .map(|pad| pad.name.clone());
            json!({
                "port": port + 1,
                "device": sdl.name(),
                // The OS device node, such as /dev/input/event12, so a tool
                // that made an OS-level pad can tell which port has it.
                "path": sdl.path(),
                "pad": owned,
                "sdl": state_json(|button| sdl.button(button), |axis| sdl.axis(axis)),
                "rumble": rumble_json(gamepads, port),
            })
        })
        .collect();
    json!(ports)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The guest can be back at a checkpoint while the adapter's files
/// still contain later progress. Read only the mounted media here.
fn mounted_save_digests(session: &CartridgeSession) -> Value {
    let cards: [Option<String>; gamepad::PORTS] = std::array::from_fn(|port| {
        let card = if port == 0 {
            session.controller_pak()
        } else {
            session.extra_controller_pak(port)
        };
        card.map(|bytes| pinch64_host::sha256_hex(bytes))
    });
    json!({
        "cartridge": session.save().map(pinch64_host::sha256_hex),
        "controller_paks": cards,
    })
}

fn observe(view: &View<'_>, pads: &[Pad]) -> Value {
    let gamepads = view.gamepads.as_deref();
    let owned: serde_json::Map<String, Value> = pads
        .iter()
        .map(|pad| {
            let port = gamepads.and_then(|gamepads| gamepads.port_of(pad.joystick.id()));
            let sdl = port
                .and_then(|port| gamepads?.pad(port))
                .map(|sdl| state_json(|button| sdl.button(button), |axis| sdl.axis(axis)));
            (
                pad.name.clone(),
                json!({
                    "port": port.map(|port| port + 1),
                    "requested": pad.state.to_json(),
                    "sdl": sdl,
                }),
            )
        })
        .collect();
    let observation = json!({
        "ok": true,
        "field": view.field,
        "timeline": view.timeline,
        "guest_ticks": view.session.machine().observe_cpu().time.ticks(),
        "timing_contract": "exact",
        "engine": view.engine(),
        "rsp_engine": view.rsp_engine(),
        "renderer": renderer_status(view.session),
        "focus": view.focus,
        "halted": view.halted,
        "image": view.image.map(|image| image.serial),
        "image_field": view.image.map(|image| image.field),
        "keyboard_controller": view.keyboard_controller,
        "ports": ports_json(gamepads, pads),
        "last_polls": view.last_polls,
        "pads": owned,
        "audio": {
            "guest": {
                "field": view.audio.last.map(|(field, _)| field),
                "last": view.audio.last.map(|(_, audio)| audio.to_json()),
                "total_frames": view.audio.total_frames,
            },
            "host": host_audio_json((view.audio.host)()),
        },
        "cartridge_save_busy": view.session.machine().cartridge_save_busy(),
        "eeprom_activity": eeprom_json(view.session.machine().eeprom_activity()),
        "files": (view.files)(),
    });
    #[cfg(feature = "native-cpu")]
    if let Some(engine) = view.native {
        let mut observation = observation;
        observation["execution"] = native_execution(engine);
        return observation;
    }
    observation
}

#[cfg(feature = "native-cpu")]
pub(crate) fn native_execution(engine: &pinch64_core::NativeCpu) -> Value {
    let stats = engine.stats();
    json!({
        "engine": "native",
        "entries": stats.entries,
        "zero_retirement_entries": stats.zero_retirement_entries,
        "native_retired": stats.retired,
        "reference_retired": stats.reference_retired,
        "compiled_regions": stats.compiled_regions,
        "compilation_ns": stats.compilation_ns as u64,
        "side_exits": stats.side_exits,
        // Keep the original top-level counter for existing control clients.
        "compile_failure": stats.compile_failure,
        "changed_code": stats.changed_code,
        "fallback": {
            "unsupported_region": stats.unsupported_region,
            "instruction_view": stats.instruction_view,
            "data_guard": stats.data_guard,
            "observation_boundary": stats.observation_boundary,
            "compile_failure": stats.compile_failure,
        },
    })
}

impl Client {
    /// Read what the client sent, up to two request lines' worth beyond
    /// what is unconsumed. Returns false once it disconnected.
    fn read(&mut self) -> bool {
        self.input.drain(..self.start);
        self.start = 0;
        let mut buffer = [0; 4096];
        while self.input.len() <= 2 * MAX_LINE {
            match self.stream.read(&mut buffer) {
                Ok(0) => return false,
                Ok(count) => self.input.extend_from_slice(&buffer[..count]),
                Err(e) if e.kind() == ErrorKind::WouldBlock => return true,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(_) => return false,
            }
        }
        true
    }

    /// The next complete, non-blank request line, if any.
    fn line(&mut self) -> Option<Result<String, String>> {
        let too_long = || Err(format!("a request line is longer than {MAX_LINE} bytes"));
        loop {
            let rest = &self.input[self.start..];
            let Some(end) = rest.iter().position(|&b| b == b'\n') else {
                return (rest.len() > MAX_LINE).then(too_long);
            };
            if end > MAX_LINE {
                return Some(too_long());
            }
            let text = String::from_utf8_lossy(&rest[..end]).trim().to_owned();
            self.start += end + 1;
            if !text.is_empty() {
                return Some(Ok(text));
            }
        }
    }

    /// Write one reply line. A client that stops reading is dropped at its
    /// next read.
    fn send(&mut self, reply: Value) {
        let mut line = reply.to_string();
        line.push('\n');
        let _ = self.stream.set_nonblocking(false);
        let _ = self.stream.set_write_timeout(Some(WRITE_TIMEOUT));
        if self.stream.write_all(line.as_bytes()).is_err() {
            let _ = self.stream.shutdown(std::net::Shutdown::Both);
        }
        let _ = self.stream.set_nonblocking(true);
    }

    fn find(&self, name: &str) -> Result<usize, String> {
        self.pads
            .iter()
            .position(|pad| pad.name == name)
            .ok_or_else(|| format!("no pad `{name}` is attached"))
    }

    fn port(&self, index: usize, gamepads: Option<&Gamepads>) -> Option<usize> {
        gamepads?.port_of(self.pads[index].joystick.id())
    }

    fn attach(&mut self, joysticks: &JoystickSubsystem, name: &str) -> Result<(), String> {
        let valid = !name.is_empty()
            && name.len() <= 32
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
        if !valid {
            return Err(format!(
                "pad name `{name}`: use 1 to 32 letters, digits, `_` or `-`"
            ));
        }
        if self.find(name).is_ok() {
            return Err(format!("pad `{name}` is already attached"));
        }
        let connection = joysticks
            .attach_virtual_joystick(
                VirtualJoystickDescription::new()
                    .name(DEVICE)
                    .joystick_type(JoystickType::Gamepad)
                    .with_buttons(BUTTONS.map(|(button, _)| button))
                    .with_axes(AXES.map(|(axis, _)| axis)),
            )
            .map_err(|e| format!("SDL cannot attach a virtual gamepad: {e}"))?;
        let joystick = joysticks
            .open(connection.id())
            .map_err(|e| format!("SDL cannot open the virtual gamepad: {e}"))?;
        self.pads.push(Pad {
            name: name.to_owned(),
            joystick,
            _connection: connection,
            state: PadState::default(),
        });
        Ok(())
    }

    /// Answer a request that waited for the event pump.
    fn resolve(&mut self, waiting: Waiting, gamepads: Option<&Gamepads>) -> Value {
        match waiting {
            Waiting::Attach { id, pad, port } => {
                let index = self.find(&pad).expect("attached above");
                let actual = self.port(index, gamepads);
                let refused = match (actual, port) {
                    (None, _)
                        if (0..gamepad::PORTS).all(|port| {
                            gamepads.is_some_and(|gamepads| gamepads.pad(port).is_some())
                        }) =>
                    {
                        Some("all four controller ports have a gamepad, so it is not used".to_owned())
                    }
                    (None, _) => Some(
                        "SDL did not open it as a gamepad (check SDL_GAMECONTROLLER_IGNORE_DEVICES and SDL_GAMECONTROLLER_IGNORE_DEVICES_EXCEPT)"
                            .to_owned(),
                    ),
                    (Some(actual), Some(wanted)) if actual != wanted => {
                        let why = match gamepads.and_then(|gamepads| gamepads.pad(wanted)) {
                            Some(other) => format!(
                                "controller {} already has {}",
                                wanted + 1,
                                other.name().unwrap_or_else(|| "a gamepad".into())
                            ),
                            None => "pads take the lowest free port".to_owned(),
                        };
                        Some(format!(
                            "it would be controller {}, not {}: {why}",
                            actual + 1,
                            wanted + 1,
                        ))
                    }
                    _ => None,
                };
                match refused {
                    Some(why) => {
                        self.pads.remove(index);
                        failure(id, format!("pad `{pad}` was detached: {why}"))
                    }
                    None => json!({
                        "id": id,
                        "ok": true,
                        "pad": pad,
                        "port": actual.map(|port| port + 1),
                        "device": DEVICE,
                    }),
                }
            }
            Waiting::Detach { id, pad, port } => json!({
                "id": id,
                "ok": true,
                "pad": pad,
                "port": port.map(|port| port + 1),
            }),
        }
    }

    /// Replace the named pads' states; all or none.
    fn set(&mut self, pads: BTreeMap<String, PadInput>) -> Result<(), String> {
        let mut states = Vec::new();
        for (name, input) in pads {
            let index = self.find(&name)?;
            let state = PadState::try_from(input).map_err(|e| format!("pad `{name}`: {e}"))?;
            states.push((index, state));
        }
        for (index, state) in states {
            self.pads[index].state = state;
        }
        Ok(())
    }

    /// Hand every pad's state to SDL. It reaches the pad's polled state at
    /// the next event pump.
    fn apply(&self) {
        for pad in &self.pads {
            for (index, held) in pad.state.buttons.iter().enumerate() {
                let _ = pad.joystick.set_virtual_button(index as u32, *held);
            }
            for (index, value) in pad.state.axes.iter().enumerate() {
                let raw = if index >= TRIGGERS {
                    trigger_raw(*value)
                } else {
                    *value
                };
                let _ = pad.joystick.set_virtual_axis(index as u32, raw);
            }
        }
    }

    fn start_step(
        &mut self,
        id: &Value,
        fields: u64,
        guard: Option<StepRequest>,
    ) -> Result<Value, String> {
        if !(1..=MAX_STEP).contains(&fields) {
            return Err(format!("fields is {fields}; a step runs 1 to {MAX_STEP}"));
        }
        self.step = Some(Step {
            guard,
            id: id.clone(),
            remaining: fields,
            fields: Vec::new(),
        });
        Ok(Value::Null)
    }

    fn finish_step(
        &mut self,
        stop: &str,
        next_field: u64,
        files: Value,
        last: &mut Option<StepReceipt>,
    ) {
        let Some(mut step) = self.step.take() else {
            return;
        };
        let ran = step.fields.len();
        let guarded = step.record(last, stop);
        let mut reply = json!({
            "id": step.id,
            "ok": true,
            "stop": stop,
            "ran": ran,
            "next_field": next_field,
            "fields": step.fields,
            "files": files,
        });
        if guarded {
            reply["step"] = json!(last);
        }
        self.send(reply);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn button_and_axis_order_is_sdls() {
        for (index, (button, _)) in BUTTONS.iter().enumerate() {
            assert_eq!(button.to_ll().0 as usize, index);
        }
        for (index, (axis, _)) in AXES.iter().enumerate() {
            assert_eq!(axis.to_ll().0 as usize, index);
        }
    }

    #[test]
    fn every_trigger_value_has_a_raw_axis_value() {
        assert_eq!(trigger_raw(0), -32768);
        assert_eq!(
            trigger_value(0),
            16383,
            "a centered raw axis is half pressed"
        );
        assert_eq!(trigger_value(i16::MAX), i16::MAX);
        for value in 0..=i16::MAX {
            assert_eq!(trigger_value(trigger_raw(value)), value);
        }
    }

    #[test]
    fn a_pad_state_is_complete_and_validated() {
        let input: PadInput = serde_json::from_str(
            r#"{"buttons":["south","dpad_left"],"left_y":-32768,"right_trigger":32767}"#,
        )
        .unwrap();
        let state = PadState::try_from(input).unwrap();
        assert!(state.buttons[0] && state.buttons[13]);
        assert_eq!(state.buttons.iter().filter(|held| **held).count(), 2);
        assert_eq!(state.axes, [0, -32768, 0, 0, 0, 32767]);
        let neutral: PadInput = serde_json::from_str("{}").unwrap();
        assert_eq!(PadState::try_from(neutral).unwrap(), PadState::default());
        for bad in [r#"{"buttons":["a"]}"#, r#"{"left_trigger":-1}"#] {
            let input: PadInput = serde_json::from_str(bad).unwrap();
            assert!(PadState::try_from(input).is_err(), "{bad}");
        }
        for bad in [r#"{"left_x":32768}"#, r#"{"lx":1}"#] {
            assert!(serde_json::from_str::<PadInput>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn requests_name_their_operation_and_refuse_unknown_fields() {
        let step: Command = serde_json::from_str(r#"{"op":"step","fields":3}"#).unwrap();
        assert!(matches!(step, Command::Step { fields: 3 }));
        assert!(serde_json::from_str::<Command>(r#"{"op":"step","fields":3,"x":1}"#).is_err());
        assert!(serde_json::from_str::<Command>(r#"{"op":"jump"}"#).is_err());
        let attach: Command = serde_json::from_str(r#"{"op":"attach","pad":"p1"}"#).unwrap();
        assert!(matches!(attach, Command::Attach { port: None, .. }));
    }
}
