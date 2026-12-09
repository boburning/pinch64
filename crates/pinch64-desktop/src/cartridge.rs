// SPDX-License-Identifier: GPL-3.0-or-later

//! `--cartridge`: boot a cartridge image through `pinch64-host`'s cartridge
//! session and own its save file and Controller Pak file.
//!
//! The session runs the guest's own IPL3 and one VI field per request. This
//! module only supplies input, pacing by guest time, audio, the window and
//! the single writer of the save file. With the `rdp` feature a paraLLEl-RDP
//! renderer draws guest RDP work and each field's scanout; without it, or
//! without a usable Vulkan device, a guest that draws stops with an explicit
//! report.
//!
//! `--input`, `--record` and `--trace` work as for the diagnostic, with one
//! field per request, except that scripts and recordings cover all four
//! controllers. With `--control`, an agent drives virtual gamepads and steps
//! the session ([`crate::control`]). A recording names the cartridge by its canonical
//! SHA-256, so it replays on any dump byte order, and its start by the save
//! and Controller Pak files read at boot: `start boot`, then `save SHA256` and
//! `pak SHA256` for each that was read (a new all-zero Pak included), or
//! `rumble` for a Rumble Pak, then `port P pak SHA256` or `port P rumble` for
//! controllers 2–4 (`--port-controller-pak`, `--port-rumble-pak`).
//!
//! With a Rumble Pak, that controller's gamepad vibrates while the guest runs
//! the motor, and stops when the guest halts, a key resets or loads a state,
//! or the run ends.

use crate::{
    Options, Pacer, Reported, Sound, VIEW, control, gamepad, input, load_script, open_gamepads,
    script, timeline_left, write_state,
};
use pinch64_host::{
    self as host, Accessory, CONTROLLER_PAK_BYTES, CartridgeField, CartridgeSession,
    CartridgeSnapshot, GUEST_TICKS_PER_SECOND, LaunchHardware,
};
use sdl3::event::Event;
use sdl3::keyboard::Scancode;
use sdl3::pixels::{Color, PixelFormat};
use sdl3::render::{FRect, ScaleMode};
use sdl3::sys::render::SDL_RendererLogicalPresentation;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Committed bytes as last written to (or read from) their file: the
/// cartridge save or the Controller Pak.
struct SaveFile<'a> {
    what: &'static str,
    /// The file's name in control replies.
    key: &'static str,
    path: Option<&'a Path>,
    persisted: Option<Vec<u8>>,
    unsaved_reported: bool,
    /// The last write's error, until a write succeeds; reported once.
    error: Option<String>,
    /// The file as this session last read or wrote it (`None`: absent).
    known: Option<FileIdentity>,
    /// Where the session writes instead, once another program changed the
    /// file.
    diverted: Option<PathBuf>,
}

/// What tells a file's contents apart without reading them: replacing or
/// rewriting the file changes at least one of these on common file systems.
/// A coarse modification time can hide a rewrite of the same length within
/// its granularity.
#[derive(Clone, Debug, PartialEq)]
struct FileIdentity {
    len: u64,
    modified: Option<std::time::SystemTime>,
    #[cfg(unix)]
    inode: (u64, u64),
}

impl FileIdentity {
    /// The identity of the file `path` names, through links, or `None` if
    /// it does not exist.
    fn of(path: &Path) -> std::io::Result<Option<Self>> {
        let metadata = match std::fs::metadata(path) {
            Ok(metadata) => metadata,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt as _;
        Ok(Some(Self {
            len: metadata.len(),
            modified: metadata.modified().ok(),
            #[cfg(unix)]
            inode: (metadata.dev(), metadata.ino()),
        }))
    }
}

/// The first of `FILE.conflict`, `FILE.conflict-2`, … that does not exist,
/// so an earlier session's diverted save is kept.
fn conflict_path(path: &Path) -> PathBuf {
    (1..)
        .map(|n| match n {
            1 => path.with_added_extension("conflict"),
            n => path.with_added_extension(format!("conflict-{n}")),
        })
        .find(|candidate| std::fs::symlink_metadata(candidate).is_err())
        .expect("some name is free")
}

impl<'a> SaveFile<'a> {
    /// A file holding `persisted`, as read at boot (or the board's starting
    /// bytes for a file that does not exist yet).
    fn new(
        what: &'static str,
        key: &'static str,
        path: Option<&'a Path>,
        persisted: Option<Vec<u8>>,
    ) -> Self {
        Self {
            what,
            key,
            path,
            persisted,
            unsaved_reported: false,
            error: None,
            known: path.and_then(|path| FileIdentity::of(path).ok().flatten()),
            diverted: None,
        }
    }

    /// The file to write: the `--save` or Pak file, or, once another program
    /// changed or created that file since this session last read or wrote
    /// it, a `.conflict` file beside it, so neither its contents nor the
    /// session's are lost.
    fn target(&mut self, path: &'a Path) -> Result<PathBuf, String> {
        if let Some(diverted) = &self.diverted {
            return Ok(diverted.clone());
        }
        let current = FileIdentity::of(path).map_err(|e| {
            format!(
                "cannot check the {} file {}: {e}",
                self.what,
                path.display()
            )
        })?;
        // A file removed by another program is simply written again.
        if current.is_none() || current == self.known {
            return Ok(path.to_path_buf());
        }
        let diverted = conflict_path(path);
        eprintln!(
            "{} was changed by another program while this session used it; it is left as it \
             is, and the session's {} goes to {} (restart to use the changed file)",
            path.display(),
            self.what,
            diverted.display()
        );
        self.diverted = Some(diverted.clone());
        Ok(diverted)
    }
}

impl SaveFile<'_> {
    /// Write `current`, the session's committed bytes, if they changed.
    /// Without a file (only the save can have none) a change is reported once
    /// and kept only in memory.
    fn sync(&mut self, current: Option<&[u8]>) -> Result<(), String> {
        let Some(current) = current else {
            return Ok(());
        };
        if self.persisted.as_deref() == Some(current) {
            // The file holds these bytes, even if a write of others failed.
            self.error = None;
            return Ok(());
        }
        match self.path {
            Some(path) => {
                let written = self.target(path).and_then(|target| {
                    write_state(&target, current).map_err(|e| {
                        format!(
                            "cannot write the {} to {}: {e}",
                            self.what,
                            target.display()
                        )
                    })
                });
                if let Err(e) = written {
                    self.error = Some(e.clone());
                    return Err(e);
                }
                if self.diverted.is_none() {
                    self.known = FileIdentity::of(path).ok().flatten();
                }
                self.persisted = Some(current.to_vec());
                self.error = None;
            }
            None if !self.unsaved_reported => {
                self.unsaved_reported = true;
                eprintln!("the guest changed its save; without --save it is not kept");
            }
            None => {}
        }
        Ok(())
    }

    /// [`Self::sync`] at the end of a field. A failed write is reported once
    /// and retried at the end of each later field, so a transient failure
    /// (a full disk, a removed volume) does not end the session and lose the
    /// guest's progress. The file keeps its last committed contents. The
    /// write at exit still fails the session if it cannot be made.
    fn sync_field(&mut self, current: Option<&[u8]>) {
        let failing = self.error.is_some();
        match self.sync(current) {
            Ok(()) if failing => eprintln!("the {} is up to date again", self.what),
            Ok(()) => {}
            Err(e) if !failing => {
                eprintln!("{e}; the session continues and retries at each field");
            }
            Err(_) => {}
        }
    }

    /// The file's state for a control client, if the session writes one: a
    /// save without a board has no bytes and is never written.
    fn status(&self) -> Option<serde_json::Value> {
        let path = self.path.filter(|_| self.persisted.is_some())?;
        Some(serde_json::json!({
            "file": self.key,
            // As displayed: a path need not be UTF-8.
            "path": path.display().to_string(),
            "error": self.error,
            "conflict": self.diverted.as_ref().map(|path| path.display().to_string()),
        }))
    }
}

/// The state of every file the session writes, for a control client: the
/// save, then the Controller Paks by port.
fn files_json(save: &SaveFile, pak: &SaveFile, ports: &[Option<SaveFile>]) -> serde_json::Value {
    [save, pak]
        .into_iter()
        .chain(ports.iter().flatten())
        .filter_map(SaveFile::status)
        .collect()
}

/// What the command line puts in controllers 2–4's Pak slots.
#[derive(Clone)]
enum PortPak {
    Controller(PathBuf),
    Rumble,
}

/// The Paks the command line names for controllers 2–4, by port index 1–3.
fn port_paks(options: &Options) -> Result<[Option<PortPak>; 3], String> {
    let mut paks: [Option<PortPak>; 3] = Default::default();
    let named = options
        .port_controller_pak
        .iter()
        .map(|(port, path)| (*port, PortPak::Controller(path.clone())))
        .chain(
            options
                .port_rumble_pak
                .iter()
                .map(|&port| (usize::from(port), PortPak::Rumble)),
        );
    for (port, pak) in named {
        if paks[port - 2].replace(pak).is_some() {
            return Err(format!("controller {port} is given more than one Pak"));
        }
    }
    Ok(paks)
}

/// Every file the run writes, with the option that names it, for refusing
/// two options that name one file.
fn written_files<'a>(
    options: &'a Options,
    ports: &'a [Option<PortPak>; 3],
) -> Vec<(String, &'a Path)> {
    let mut files = Vec::new();
    if let Some(save) = &options.save {
        files.push(("--save".to_owned(), save.as_path()));
    }
    if let Some(pak) = &options.controller_pak {
        files.push(("--controller-pak".to_owned(), pak.as_path()));
    }
    for (index, pak) in ports.iter().enumerate() {
        if let Some(PortPak::Controller(path)) = pak {
            files.push((
                format!("--port-controller-pak {}", index + 2),
                path.as_path(),
            ));
        }
    }
    files
}

/// A Controller Pak file: its bytes as read, `None` if it does not exist,
/// and the Pak they make, a new all-zero one for a missing file.
type PakFile = (Option<Vec<u8>>, Box<[u8; CONTROLLER_PAK_BYTES]>);

fn read_pak(path: &Path) -> Result<PakFile, String> {
    let existing = read_existing(path)?;
    let pak = match &existing {
        Some(bytes) => <Box<[u8; CONTROLLER_PAK_BYTES]>>::try_from(
            bytes.clone().into_boxed_slice(),
        )
        .map_err(|bytes| {
            format!(
                "{} holds {} bytes; a Controller Pak holds {CONTROLLER_PAK_BYTES}",
                path.display(),
                bytes.len()
            )
        })?,
        None => Box::new([0; CONTROLLER_PAK_BYTES]),
    };
    Ok((existing, pak))
}

/// Controllers 2–4's Pak files in control replies.
const PORT_PAK_KEYS: [&str; 3] = ["controller_pak_2", "controller_pak_3", "controller_pak_4"];

/// Names of controllers 2–4's Pak files in reports.
const PORT_PAK_NAMES: [&str; 3] = [
    "Controller Pak of controller 2",
    "Controller Pak of controller 3",
    "Controller Pak of controller 4",
];

pub fn run(options: &Options) -> Result<(), String> {
    let image = std::fs::read(&options.program)
        .map_err(|e| format!("cannot read {}: {e}", options.program.display()))?;
    let ports = port_paks(options)?;
    let files = written_files(options, &ports);
    for (index, (option, path)) in files.iter().enumerate() {
        if let Some((other, _)) = files[..index]
            .iter()
            .find(|(_, earlier)| resolved(earlier) == resolved(path))
        {
            return Err(format!(
                "{other} and {option} both name {}: each needs its own file",
                path.display()
            ));
        }
    }
    let existing = options
        .save
        .as_deref()
        .map(read_existing)
        .transpose()?
        .flatten();
    // `--controller-pak` inserts a Pak; a missing file is a new, all-zero one.
    let (pak_existing, pak) = match &options.controller_pak {
        Some(path) => {
            let (existing, pak) = read_pak(path)?;
            (Some(existing), Some(pak))
        }
        None => (None, None),
    };
    // The same for controllers 2–4: what each file held, and the accessory.
    let mut port_existing: [Option<Option<Vec<u8>>>; 3] = Default::default();
    let mut port_accessories: [Option<Accessory>; 3] = Default::default();
    let mut port_starts: [Option<script::Pak>; 3] = Default::default();
    for (index, pak) in ports.iter().enumerate() {
        (port_accessories[index], port_starts[index]) = match pak {
            Some(PortPak::Controller(path)) => {
                let (existing, pak) = read_pak(path)?;
                port_existing[index] = Some(existing);
                let start = script::Pak::Controller(host::sha256_hex(pak.as_slice()));
                (Some(Accessory::ControllerPak(pak)), Some(start))
            }
            Some(PortPak::Rumble) => (Some(Accessory::RumblePak), Some(script::Pak::Rumble)),
            None => (None, None),
        };
    }
    let start_pak = match &pak {
        Some(bytes) => Some(script::Pak::Controller(host::sha256_hex(bytes.as_slice()))),
        None if options.rumble_pak => Some(script::Pak::Rumble),
        None => None,
    };
    let accessory = match pak {
        Some(pak) => Some(Accessory::ControllerPak(pak)),
        None if options.rumble_pak => Some(Accessory::RumblePak),
        None => None,
    };
    let save_bytes = existing.clone().map(Vec::into_boxed_slice);
    let mut session = CartridgeSession::boot_with_accessory(
        image,
        save_bytes,
        LaunchHardware::default(),
        accessory,
    )
    .map_err(|e| format!("cannot boot {}: {e}", options.program.display()))?;
    for (index, accessory) in port_accessories.into_iter().enumerate() {
        if accessory.is_some() {
            assert!(
                session.set_extra_accessory(index + 1, accessory),
                "a booted session that has not run is at a finished tick"
            );
        }
    }
    let cartridge_id: String = session
        .cartridge_sha256()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    // Boot refuses a save file for an image without a save board, so an
    // existing file is always the board's starting contents.
    let start = script::Start::Boot {
        save: existing.as_deref().map(host::sha256_hex),
        pak: start_pak,
        ports: port_starts,
    };
    let script = options
        .input
        .as_deref()
        .map(|path| load_script(path, &cartridge_id, &start))
        .transpose()?;
    let script_end = script.as_ref().and_then(script::Script::end);
    let mut recorder = script::Recorder::new(&cartridge_id, &start);
    // Before any other output file: a control file that exists belongs to
    // another session, and this one must refuse before it truncates anything.
    let mut endpoint = options
        .control
        .as_deref()
        .map(control::Endpoint::open)
        .transpose()?;
    let mut trace = match &options.trace {
        Some(path) => Some(std::io::BufWriter::new(
            std::fs::File::create(path)
                .map_err(|e| format!("cannot create {}: {e}", path.display()))?,
        )),
        None => None,
    };
    // A reset or state load from the keyboard leaves the recorded timeline.
    let mut replayable = true;
    let mut recorded_until = None;
    // The run stopped where a replayed recording ends.
    let mut ended = false;
    // A new save file is written at the first change, not at boot, so an
    // existing file always holds what the guest last committed.
    let mut save = SaveFile::new(
        "save",
        "save",
        options.save.as_deref(),
        existing.or_else(|| session.save().map(<[u8]>::to_vec)),
    );
    // A new Pak file is written at the first change, as a new save file is.
    let mut pak_file = SaveFile::new(
        "Controller Pak",
        "controller_pak_1",
        options.controller_pak.as_deref(),
        pak_existing
            .flatten()
            .or_else(|| session.controller_pak().map(|pak| pak.to_vec())),
    );
    let mut port_files: [Option<SaveFile>; 3] = Default::default();
    for (index, file) in port_files.iter_mut().enumerate() {
        if let Some(PortPak::Controller(path)) = &ports[index] {
            *file = Some(SaveFile::new(
                PORT_PAK_NAMES[index],
                PORT_PAK_KEYS[index],
                Some(path.as_path()),
                port_existing[index].take().flatten().or_else(|| {
                    session
                        .extra_controller_pak(index + 1)
                        .map(|pak| pak.to_vec())
                }),
            ));
        }
    }
    if let Some(path) = &options.save
        && session.save().is_none()
    {
        eprintln!(
            "{} has no recognized save board; {} is not used",
            options.program.display(),
            path.display()
        );
    }
    #[cfg(feature = "rdp")]
    match pinch64_host::Renderer::new() {
        Ok(renderer) => {
            assert!(
                session.attach_renderer(renderer),
                "a fresh session has not used the RDP"
            );
        }
        Err(e) => eprintln!("no RDP renderer ({e}); a guest that draws will stop"),
    }
    #[cfg(not(feature = "rdp"))]
    eprintln!("built without the rdp feature: a guest that draws will stop");

    let sdl = sdl3::init().map_err(|e| e.to_string())?;
    let video = sdl.video().map_err(|e| e.to_string())?;
    let audio = sdl
        .audio()
        .inspect_err(|e| eprintln!("no audio output ({e}); continuing without sound"))
        .ok();
    let window = video
        .window(
            "Pinch64 (cartridge)",
            VIEW.0 * options.scale,
            VIEW.1 * options.scale,
        )
        .resizable()
        .build()
        .map_err(|e| e.to_string())?;
    let mut canvas = window.into_canvas();
    canvas
        .set_logical_size(VIEW.0, VIEW.1, SDL_RendererLogicalPresentation::LETTERBOX)
        .map_err(|e| e.to_string())?;
    let creator = canvas.texture_creator();
    let mut texture = None;
    let mut pixels: Vec<u32> = Vec::new();
    let mut sound = Sound {
        reported: audio.is_none(),
        ..Sound::default()
    };
    if let Some(path) = &options.audio_dump {
        let file = std::fs::File::create(path)
            .map_err(|e| format!("cannot create {}: {e}", path.display()))?;
        sound.dump = Some(std::io::BufWriter::new(file));
    }
    let mut gamepads = open_gamepads(&sdl);
    let mut control = match &options.control {
        Some(_) => Some(control::Control::new(
            endpoint.take().expect("opened with --control"),
            sdl.joystick().map_err(|e| e.to_string())?,
            serde_json::json!({ "cartridge": cartridge_id, "start": start.to_string() }),
        )),
        None => None,
    };
    let keyboard_focus = sdl.keyboard();
    // The latest new image presented, and the last halt, for the control
    // client.
    let mut image: Option<control::Image> = None;
    let mut halt: Option<String> = None;
    // Why the loop ended, for a control client's step in progress.
    let mut stop = "quit";
    let mut reported_no_pad_rumble = [false; gamepad::PORTS];
    let mut pump = sdl.event_pump().map_err(|e| e.to_string())?;
    let mut pacer = Pacer::new(60.0);
    let mut slot = None;
    let mut reported = Reported::default();
    let mut run = 0u64;
    let mut screenshot_taken = false;
    // The last request's guest PCM, and all guest PCM frames, for the
    // control client.
    let mut last_audio: Option<(u64, control::GuestAudio)> = None;
    let mut guest_frames = 0u64;

    // The fields run in a closure so that the save and Pak are written below
    // whichever way they end, an error exit included.
    let looped = (|| -> Result<(), String> {
        'fields: loop {
            for event in pump.poll_iter() {
                if let Some(gamepads) = gamepads.as_mut() {
                    gamepads.event(&event);
                }
                sound.event(&event);
                match event {
                    Event::Quit { .. }
                    | Event::KeyDown {
                        scancode: Some(Scancode::Escape),
                        ..
                    } => break 'fields,
                    Event::KeyDown {
                        scancode: Some(key),
                        repeat: false,
                        ..
                    } if command(key, &mut session, &mut slot) => {
                        sound.clear();
                        // The next field's motor state decides, from the new timeline.
                        if let Some(gamepads) = gamepads.as_mut() {
                            gamepads.stop_rumble();
                        }
                        reported.halt = false;
                        halt = None;
                        if replayable
                            && let Some(note) = timeline_left(options, trace.is_some(), false)
                        {
                            replayable = false;
                            recorded_until = Some(run);
                            eprintln!("{note} before field {run}");
                        }
                    }
                    _ => {}
                }
            }
            // An empty recording: it ends where this run starts.
            if script_end.is_some_and(|end| run >= end) {
                eprintln!("the input script ends before field {run}: no field was run");
                ended = true;
                break;
            }
            let focus = keyboard_focus.focused_window_id().is_some();
            if let Some(control) = control.as_mut() {
                let mut screenshot = |path: &Path| -> Result<(), String> {
                    draw(&mut canvas, texture.as_ref().map(|(target, _)| target))?;
                    let shot = canvas.read_pixels(None).map_err(|e| e.to_string())?;
                    shot.save_bmp(path)
                        .map_err(|e| format!("cannot save {}: {e}", path.display()))
                };
                let next = control.serve(&mut control::View {
                    gamepads: gamepads.as_mut(),
                    session: &session,
                    field: run,
                    image,
                    focus,
                    halted: halt.clone(),
                    audio: control::AudioView {
                        last: last_audio.as_ref().map(|(field, audio)| (*field, audio)),
                        total_frames: guest_frames,
                        host: &|| sound.host_audio(),
                    },
                    files: &|| files_json(&save, &pak_file, &port_files),
                    screenshot: &mut screenshot,
                });
                match next {
                    control::Next::Run => {}
                    control::Next::Pump => continue 'fields,
                    control::Next::Idle => {
                        std::thread::sleep(Duration::from_millis(2));
                        continue 'fields;
                    }
                    control::Next::Quit => break 'fields,
                }
            }
            let readings = control
                .as_ref()
                .map(|control| control.readings(gamepads.as_ref()));
            let pads = gamepads
                .as_ref()
                .map_or([None; gamepad::PORTS], gamepad::Gamepads::states);
            let held = pump.keyboard_state();
            let keyboard = input::controller(|key| held.is_scancode_pressed(key));
            let (state, others) = gamepad::field_input(
                script
                    .as_ref()
                    .map(|script| (script.state_at(run), script.ports_at(run))),
                keyboard,
                pads,
            );
            if replayable {
                recorder.record(run, state, others);
            }
            let before = session.machine().observe_cpu().time.ticks();
            let outcome = session.run_field_with_controllers(state, others);
            let started = matches!(outcome, CartridgeField::Field);
            for (port, reported) in reported_no_pad_rumble.iter_mut().enumerate() {
                let rumble = match port {
                    0 => session.rumble(),
                    _ => session.extra_rumble(port),
                };
                let motor = motor_on(rumble, &outcome);
                let felt = gamepads
                    .as_mut()
                    .is_some_and(|gamepads| gamepads.rumble(port, motor));
                if motor && !felt && !std::mem::replace(reported, true) {
                    eprintln!(
                        "the Rumble Pak motor runs, but controller {} has no gamepad to vibrate",
                        port + 1
                    );
                }
            }
            let outcome_name = match &outcome {
                CartridgeField::Field => "field",
                CartridgeField::NoField => "no_field",
                CartridgeField::Halted(stopped) => {
                    halt = Some(format!("{stopped:?}"));
                    "halted"
                }
            };
            let field_halt = matches!(outcome, CartridgeField::Halted(_))
                .then(|| halt.clone())
                .flatten();
            match outcome {
                CartridgeField::Field => {}
                CartridgeField::NoField if !reported.video => {
                    reported.video = true;
                    eprintln!("the guest VI is blank: no field started this request");
                }
                CartridgeField::NoField => {}
                CartridgeField::Halted(halt) if !reported.halt => {
                    reported.halt = true;
                    eprintln!("guest stopped: {halt:?} (F1 resets)");
                }
                CartridgeField::Halted(_) => {}
            }
            let elapsed = session.machine().observe_cpu().time.ticks() - before;
            save.sync_field(session.save());
            pak_file.sync_field(session.controller_pak().map(|pak| pak.as_slice()));
            for (index, file) in port_files.iter_mut().enumerate() {
                if let Some(file) = file {
                    file.sync_field(
                        session
                            .extra_controller_pak(index + 1)
                            .map(|pak| pak.as_slice()),
                    );
                }
            }
            // One batch per AI rate the guest used this request, in order.
            let batches = session.take_audio();
            for batch in &batches {
                if batch.incomplete && !reported.audio_gap {
                    reported.audio_gap = true;
                    eprintln!("guest audio capture was incomplete: delivering what was captured");
                }
                sound.play(audio.as_ref(), batch)?;
            }
            if batches.is_empty() {
                sound.guest_silent();
            }
            let guest_audio = control::GuestAudio::new(&batches);
            guest_frames += guest_audio.frames() as u64;
            // The request's new scanout, for the trace: only a request that
            // reached a field start has one, whatever the window still shows.
            let mut scanout = None;
            if let Some((size, rgba)) = frame(&session) {
                pixels.clear();
                pixels
                    .extend(rgba.iter().map(|&[r, g, b, _]| {
                        u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b)
                    }));
                if started {
                    let narrow =
                        |side: u32| u16::try_from(side).expect("a VI scanout side fits u16");
                    scanout = Some((narrow(size.0), narrow(size.1)));
                    image = Some(control::Image {
                        serial: image.map_or(1, |image| image.serial + 1),
                        field: run,
                    });
                }
                if texture.as_ref().is_none_or(|(_, current)| *current != size) {
                    let mut created = creator
                        .create_texture_streaming(PixelFormat::XRGB8888, size.0, size.1)
                        .map_err(|e| e.to_string())?;
                    created.set_scale_mode(ScaleMode::Nearest);
                    texture = Some((created, size));
                }
                let (target, _) = texture.as_mut().expect("created above");
                let bytes: Vec<u8> = pixels.iter().flat_map(|p| p.to_ne_bytes()).collect();
                target
                    .update(None, &bytes, size.0 as usize * 4)
                    .map_err(|e| e.to_string())?;
            }
            draw(&mut canvas, texture.as_ref().map(|(target, _)| target))?;
            if let Some(trace) = trace.as_mut().filter(|_| replayable) {
                let line = host::trace_line(
                    run,
                    &session.machine().state_digest(),
                    scanout.map(|(width, height)| (width, height, pixels.as_slice())),
                    &batches
                        .iter()
                        .flat_map(|batch| batch.samples.iter().copied())
                        .collect::<Vec<_>>(),
                );
                writeln!(trace, "{line}").map_err(|e| format!("cannot write the trace: {e}"))?;
            }
            run += 1;
            // The run ends after --frames requests, or where a replayed recording
            // ends; either way the screenshot is of the last request run.
            let at_end = script_end.is_some_and(|end| run >= end);
            if at_end && !options.frames.is_some_and(|limit| run >= limit) {
                eprintln!("the input script ends before field {run}");
            }
            ended |= at_end;
            let last = at_end || options.frames.is_some_and(|limit| run >= limit);
            if last && let Some(path) = &options.screenshot {
                let shot = canvas.read_pixels(None).map_err(|e| e.to_string())?;
                shot.save_bmp(path)
                    .map_err(|e| format!("cannot save {}: {e}", path.display()))?;
                screenshot_taken = true;
            }
            canvas.present();
            if let (Some(control), Some(readings)) = (control.as_mut(), readings) {
                control.field_run(
                    control::FieldRun {
                        field: run - 1,
                        outcome: outcome_name,
                        halt: field_halt,
                        ports: (state, others),
                        image: image
                            .filter(|image| started && image.field == run - 1)
                            .map(|image| image.serial),
                        audio: guest_audio.clone(),
                        files: files_json(&save, &pak_file, &port_files),
                    },
                    readings,
                    gamepads.as_ref(),
                    focus,
                );
            }
            last_audio = Some((run - 1, guest_audio));
            if last {
                stop = "frames";
                break;
            }
            if !options.no_pacing {
                // Guest time, not a nominal rate: each request lasts as long as
                // the nominal ticks it retired, so PAL, NTSC and blank requests
                // all pace correctly.
                pacer.wait_for(pace_for(elapsed));
            }
        }
        Ok(())
    })();
    // The motors stop before the writes, which can block on stalled storage.
    if let Some(gamepads) = gamepads.as_mut() {
        gamepads.stop_rumble();
    }
    // Every file is tried, whichever fails, before a control client's
    // step is answered. A failed write does not change that answer; it
    // fails the session afterwards.
    let mut written = vec![
        save.sync(session.save()),
        pak_file.sync(session.controller_pak().map(|pak| pak.as_slice())),
    ];
    for (index, file) in port_files.iter_mut().enumerate() {
        if let Some(file) = file {
            written.push(
                file.sync(
                    session
                        .extra_controller_pak(index + 1)
                        .map(|pak| pak.as_slice()),
                ),
            );
        }
    }
    let mut failures: Vec<String> = written.into_iter().filter_map(Result::err).collect();
    match looped {
        // The step in progress is answered, and the trace and recording are
        // still written: a failed save write fails the session afterwards.
        Ok(()) => {
            if let Some(control) = control.as_mut() {
                let files = files_json(&save, &pak_file, &port_files);
                control.finish(stop, run, files, gamepads.as_mut());
            }
        }
        // An error that ended the fields is the one returned.
        Err(e) => {
            failures.push(e);
            return Err(last_failure(failures));
        }
    }
    if let Some(trace) = &mut trace
        && let Err(e) = trace.flush()
    {
        failures.push(format!("cannot write the trace: {e}"));
    }
    // After a failure the dump is still finished, without the play-out wait.
    let play_out = (options.frames.is_some() || ended) && failures.is_empty();
    if let Err(e) = sound.drain_if(play_out) {
        failures.push(e);
    }
    if let Some(path) = &options.record
        && let Err(e) = std::fs::write(path, recorder.finish(recorded_until.unwrap_or(run)))
    {
        failures.push(format!("cannot write {}: {e}", path.display()));
    }
    if !failures.is_empty() {
        return Err(last_failure(failures));
    }
    if options.screenshot.is_some() && !screenshot_taken {
        let note = if run == 0 {
            "no field was run: no screenshot was taken"
        } else {
            "no screenshot was taken: the run ended before --frames fields or the end of a replayed recording"
        };
        eprintln!("{note}");
    }
    Ok(())
}

/// Report all but the last of `failures`, which is returned.
fn last_failure(mut failures: Vec<String>) -> String {
    let returned = failures.pop().expect("at least one failure");
    for e in failures {
        eprintln!("{e}");
    }
    returned
}

/// Draw the latest image, letterboxed, into the canvas's back buffer.
fn draw(
    canvas: &mut sdl3::render::Canvas<sdl3::video::Window>,
    texture: Option<&sdl3::render::Texture>,
) -> Result<(), String> {
    canvas.set_draw_color(Color::BLACK);
    canvas.clear();
    if let Some(target) = texture {
        let view = FRect::new(0.0, 0.0, VIEW.0 as f32, VIEW.1 as f32);
        canvas.copy(target, None, view).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Whether a controller's pad vibrates after a request: while its Rumble Pak's
/// motor runs, and not once the guest halted, which no longer drives it.
fn motor_on(rumble: Option<bool>, outcome: &CartridgeField) -> bool {
    rumble == Some(true) && !matches!(outcome, CartridgeField::Halted(_))
}

/// Where `path` points: the canonical path, or for a file that does not exist
/// yet its canonical directory and name, so two spellings of one file match.
fn resolved(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| {
        let parent = path.parent().filter(|dir| !dir.as_os_str().is_empty());
        let dir = std::fs::canonicalize(parent.unwrap_or(Path::new(".")));
        match (dir, path.file_name()) {
            (Ok(dir), Some(name)) => dir.join(name),
            _ => path.to_path_buf(),
        }
    })
}

/// The bytes of `path`, or `None` if it does not exist.
fn read_existing(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot read {}: {e}", path.display())),
    }
}

/// Host wait for a request that retired `elapsed` guest ticks. A halted
/// session retires nothing; it still waits one nominal 60 Hz period, so the
/// window stays responsive without spinning a host core.
fn pace_for(elapsed: u64) -> Duration {
    if elapsed == 0 {
        return Duration::from_secs(1) / 60;
    }
    Duration::from_secs_f64(elapsed as f64 / GUEST_TICKS_PER_SECOND as f64)
}

/// A field image: its size and its RGBA8 pixels, top row first.
type Image<'a> = ((u32, u32), &'a [[u8; 4]]);

/// The renderer's image of the latest field start, if it has one.
#[cfg(feature = "rdp")]
fn frame(session: &CartridgeSession) -> Option<Image<'_>> {
    let frame = session.frame().filter(|frame| frame.width > 0)?;
    Some(((frame.width, frame.height), &frame.rgba))
}

#[cfg(not(feature = "rdp"))]
fn frame(_: &CartridgeSession) -> Option<Image<'_>> {
    None
}

/// F1 resets, keeping the committed save; F5/F7 save and load one in-memory
/// state, which includes the save board, so a load also restores its save.
/// Returns whether the guest timeline changed.
fn command(
    key: Scancode,
    session: &mut CartridgeSession,
    slot: &mut Option<CartridgeSnapshot>,
) -> bool {
    match key {
        Scancode::F1 => {
            session.reset();
            true
        }
        Scancode::F5 => {
            match session.snapshot() {
                Some(snapshot) => *slot = Some(snapshot),
                None => eprintln!("no state while an RDP submission awaits the renderer"),
            }
            false
        }
        // The slot holds only this session's states, taken with the renderer
        // choice it keeps for its whole run.
        Scancode::F7 => match slot {
            Some(snapshot) => {
                session
                    .restore(snapshot)
                    .expect("the slot holds this session's state");
                true
            }
            None => false,
        },
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_lasts_its_guest_time() {
        // One NTSC field is about 1.56 million ticks of 93.75 MHz: 16.7 ms.
        let field = pace_for(1_562_500);
        assert!((field.as_secs_f64() - 1.0 / 60.0).abs() < 1e-9, "{field:?}");
        assert_eq!(pace_for(93_750_000), Duration::from_secs(1));
    }

    #[test]
    fn only_a_running_motor_of_a_live_guest_vibrates() {
        for outcome in [CartridgeField::Field, CartridgeField::NoField] {
            assert!(motor_on(Some(true), &outcome));
            assert!(!motor_on(Some(false), &outcome));
            assert!(!motor_on(None, &outcome));
        }
        let halted = CartridgeField::Halted(host::Halt::Machine(
            pinch64_core::ExecutionExit::UnsupportedInstruction { word: 0 },
        ));
        assert!(!motor_on(Some(true), &halted));
    }

    #[test]
    fn a_halted_request_still_waits() {
        assert_eq!(pace_for(0), Duration::from_secs(1) / 60);
    }
    #[test]
    fn two_spellings_of_one_file_resolve_alike() {
        let dir = std::env::temp_dir().join(format!("pinch64-resolved-{}", std::process::id()));
        let sub = dir.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        // A file that does not exist yet: through `..` and directly.
        let missing = dir.join("new.pak");
        assert_eq!(
            resolved(&sub.join("..").join("new.pak")),
            resolved(&missing)
        );
        assert_ne!(resolved(&sub.join("new.pak")), resolved(&missing));
        // An existing file, and a link to it.
        let existing = dir.join("game.sav");
        std::fs::write(&existing, [0]).unwrap();
        assert_eq!(resolved(&sub.join("../game.sav")), resolved(&existing));
        #[cfg(unix)]
        {
            let link = sub.join("link.sav");
            std::os::unix::fs::symlink(&existing, &link).unwrap();
            assert_eq!(resolved(&link), resolved(&existing));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
