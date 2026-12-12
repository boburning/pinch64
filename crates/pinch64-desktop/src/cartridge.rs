// SPDX-License-Identifier: GPL-3.0-or-later

//! `--cartridge`: boot a cartridge image through `pinch64-host`'s cartridge
//! session and own its save and Controller Pak files.
//!
//! The session runs the guest's own IPL3 and one VI field per request. This
//! module only supplies input, pacing by guest time, audio, the window and
//! the single writer of those files. With the `rdp` feature a paraLLEl-RDP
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

use crate::{Options, Reported, VIEW, control, load_script, open_gamepads, script, timeline_left};
use pinch64_host::{
    self as host, Accessory, CONTROLLER_PAK_BYTES, CartridgeField, CartridgeSession,
    CartridgeSnapshot, LaunchHardware, Pacer, pace_for, write_state,
};
use pinch64_sdl::{Sound, gamepad, input};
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
    /// The bytes of the file being written, as this session last read or
    /// wrote them (`None`: absent).
    on_disk: Option<Vec<u8>>,
    /// Where the session writes instead, once another program changed the
    /// file.
    diverted: Option<PathBuf>,
    /// The session's other inputs and outputs, which a `.conflict` name
    /// must not alias: each path, and its name as resolved at boot.
    reserved: Vec<(PathBuf, PathBuf)>,
}

/// `path` as its directory resolves now: links and `..` in the directory
/// are followed, the name is kept. Errors if the directory cannot be
/// resolved.
fn resolved_name(path: &Path) -> std::io::Result<PathBuf> {
    let dir = match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    };
    let name = path
        .file_name()
        .ok_or_else(|| std::io::Error::other("the path names no file"))?;
    Ok(std::fs::canonicalize(dir)?.join(name))
}

/// How many `.conflict` names are tried before giving up.
const CONFLICT_NAMES: u32 = 1000;

/// The first of `FILE.conflict`, `FILE.conflict-2`, … that does not exist
/// and is none of the session's other files (`reserved`), so an earlier
/// session's diverted save is kept and no output written later replaces it.
/// A candidate matches a reserved file as `host::check_output_paths` would
/// match it now, or by the name that file resolved to at boot.
fn conflict_path(path: &Path, reserved: &[(PathBuf, PathBuf)]) -> Result<PathBuf, String> {
    for n in 1..=CONFLICT_NAMES {
        let candidate = match n {
            1 => path.with_added_extension("conflict"),
            n => path.with_added_extension(format!("conflict-{n}")),
        };
        let check = |e: std::io::Error| format!("cannot check {}: {e}", candidate.display());
        match std::fs::symlink_metadata(&candidate) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let named = resolved_name(&candidate).map_err(check)?;
                let mut taken = false;
                for (reserved, at_boot) in reserved {
                    taken |= host::same_path_name(at_boot, &named)
                        || host::output_aliases(reserved, &candidate)?;
                }
                if !taken {
                    return Ok(candidate);
                }
            }
            Err(e) => return Err(check(e)),
            Ok(_) => {}
        }
    }
    Err(format!(
        "no free name for a conflict file beside {} ({CONFLICT_NAMES} tried)",
        path.display()
    ))
}

impl<'a> SaveFile<'a> {
    /// A file that held `existing` at boot (`None`: absent), whose session
    /// starts from `starting` when it did not exist.
    fn new(
        what: &'static str,
        key: &'static str,
        path: Option<&'a Path>,
        existing: Option<Vec<u8>>,
        starting: Option<Vec<u8>>,
    ) -> Self {
        Self {
            what,
            key,
            path,
            persisted: existing.clone().or(starting),
            unsaved_reported: false,
            error: None,
            on_disk: existing,
            diverted: None,
            reserved: Vec::new(),
        }
    }

    /// The file to write: the `--save` or Pak file, or, once another program
    /// changed or created that file since this session last read or wrote
    /// it, a `.conflict` file beside it, so that file's contents are not
    /// replaced. The `.conflict` file is checked the same way and diverted
    /// again if it is changed.
    fn target(&mut self, path: &'a Path) -> Result<PathBuf, String> {
        loop {
            let target = self.diverted.clone().unwrap_or_else(|| path.to_path_buf());
            let current = read_existing(&target)?;
            // A file removed by another program is simply written again.
            if current.is_none() || current == self.on_disk {
                return Ok(target);
            }
            let diverted = conflict_path(path, &self.reserved)?;
            eprintln!(
                "{} was changed by another program while this session used it; it is left as \
                 it is, and the session's {} goes to {} (restart to use the changed file)",
                target.display(),
                self.what,
                diverted.display()
            );
            self.diverted = Some(diverted);
            self.on_disk = None;
            // The new file holds nothing yet: the next write always goes ahead.
            self.persisted = None;
        }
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
            self.error = None;
            return Ok(());
        }
        match self.path {
            Some(path) => {
                let target = self
                    .target(path)
                    .inspect_err(|e| self.error = Some(e.clone()))?;
                let written = write_state(&target, current);
                // The file now holds these bytes, even when only the directory
                // sync after the replacement failed.
                if !matches!(written, Err(host::WriteStateError::BeforeReplacement(_))) {
                    self.on_disk = Some(current.to_vec());
                }
                if let Err(e) = written {
                    if matches!(e, host::WriteStateError::DirectorySync(_)) {
                        self.persisted = None;
                    }
                    let e = format!(
                        "cannot write the {} to {}: {e}",
                        self.what,
                        target.display()
                    );
                    self.error = Some(e.clone());
                    return Err(e);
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
    /// guest's progress. A failed directory sync may leave the replacement
    /// visible, so the next attempt writes the desired bytes again. The write
    /// at exit still fails the session if it cannot be made.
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
        let path = self
            .path
            .filter(|_| self.persisted.is_some() || self.error.is_some())?;
        Some(serde_json::json!({
            "file": self.key,
            // As displayed: a path need not be UTF-8.
            "path": path.display().to_string(),
            "error": self.error,
            "conflict": self.diverted.as_ref().map(|path| path.display().to_string()),
        }))
    }
}

/// The session's persistent outputs. Every operation visits the save first,
/// then Controller Paks in port order, including when an earlier write fails.
struct SaveFiles<'a> {
    save: SaveFile<'a>,
    paks: [Option<SaveFile<'a>>; gamepad::PORTS],
}

impl<'a> SaveFiles<'a> {
    fn with_contents<'s>(
        &mut self,
        session: &'s CartridgeSession,
    ) -> impl Iterator<Item = (&mut SaveFile<'a>, Option<&'s [u8]>)> {
        std::iter::once((&mut self.save, session.save())).chain(
            self.paks
                .iter_mut()
                .enumerate()
                .filter_map(move |(port, file)| {
                    let contents = match port {
                        0 => session.controller_pak(),
                        _ => session.extra_controller_pak(port),
                    };
                    file.as_mut()
                        .map(|file| (file, contents.map(|pak| pak.as_slice())))
                }),
        )
    }

    fn sync_field(&mut self, session: &CartridgeSession) {
        for (file, contents) in self.with_contents(session) {
            file.sync_field(contents);
        }
    }

    /// Attempt every remaining write at exit, retaining all failures.
    fn finish(&mut self, session: &CartridgeSession) -> Vec<String> {
        let failures = self
            .with_contents(session)
            .filter_map(|(file, contents)| file.sync(contents).err())
            .collect();
        // Repeated at exit, so a script that reads the file is not misled.
        for file in std::iter::once(&self.save).chain(self.paks.iter().flatten()) {
            if let (Some(path), Some(diverted), None) = (file.path, &file.diverted, &file.error) {
                eprintln!(
                    "the session's {} is in {}, not {}, which another program changed",
                    file.what,
                    diverted.display(),
                    path.display()
                );
            }
        }
        failures
    }

    /// The `.conflict` files the session writes instead of its own.
    fn diverted(&self) -> impl Iterator<Item = &Path> {
        std::iter::once(&self.save)
            .chain(self.paks.iter().flatten())
            .filter_map(|file| file.diverted.as_deref())
    }

    fn status(&self) -> serde_json::Value {
        std::iter::once(&self.save)
            .chain(self.paks.iter().flatten())
            .filter_map(SaveFile::status)
            .collect()
    }
}

/// What the command line puts in one controller's Pak slot.
#[derive(Clone, Copy)]
enum PortPak<'a> {
    Controller(&'a Path),
    Rumble,
}

/// Normalize the port-1 flags and repeated port flags into controller order.
fn port_paks(options: &Options) -> Result<[Option<PortPak<'_>>; gamepad::PORTS], String> {
    let mut paks = [None; gamepad::PORTS];
    paks[0] = match options.controller_pak.as_deref() {
        Some(path) => Some(PortPak::Controller(path)),
        None if options.rumble_pak => Some(PortPak::Rumble),
        None => None,
    };
    let named = options
        .port_controller_pak
        .iter()
        .map(|(port, path)| (*port, PortPak::Controller(path.as_path())))
        .chain(
            options
                .port_rumble_pak
                .iter()
                .map(|&port| (usize::from(port), PortPak::Rumble)),
        );
    for (port, pak) in named {
        if paks[port - 1].replace(pak).is_some() {
            return Err(format!("controller {port} is given more than one Pak"));
        }
    }
    Ok(paks)
}

const PORT_PAK_OPTIONS: [&str; gamepad::PORTS] = [
    "--controller-pak",
    "--port-controller-pak 2",
    "--port-controller-pak 3",
    "--port-controller-pak 4",
];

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

/// Controller Pak files in control replies, in port order.
const PORT_PAK_KEYS: [&str; gamepad::PORTS] = [
    "controller_pak_1",
    "controller_pak_2",
    "controller_pak_3",
    "controller_pak_4",
];

/// Names of Controller Pak files in reports, in port order.
const PORT_PAK_NAMES: [&str; gamepad::PORTS] = [
    "Controller Pak",
    "Controller Pak of controller 2",
    "Controller Pak of controller 3",
    "Controller Pak of controller 4",
];

/// A booted guest and the input-file identities used by replay. Preparation
/// reads the supplied files but creates no output and runs no guest work.
struct Launch<'a> {
    session: CartridgeSession,
    files: SaveFiles<'a>,
    cartridge_id: String,
    start: script::Start,
    protected_paths: Vec<(&'static str, &'a Path)>,
}

impl<'a> Launch<'a> {
    fn prepare(options: &'a Options) -> Result<Self, String> {
        let ports = port_paks(options)?;
        let mut outputs = Vec::new();
        if let Some(save) = &options.save {
            outputs.push(("--save", save.as_path()));
        }
        for (index, pak) in ports.iter().enumerate() {
            if let Some(PortPak::Controller(path)) = pak {
                outputs.push((PORT_PAK_OPTIONS[index], *path));
            }
        }
        outputs.extend(options.diagnostic_outputs());
        let mut protected_paths = options.read_only_files();
        host::check_output_paths(&protected_paths, &outputs)?;
        protected_paths.extend(outputs);
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let content = host::content::open(&options.program, &cancel)
            .map_err(|e| format!("cannot open {}: {e}", options.program.display()))?;
        let image = match (content, options.archive_entry) {
            (host::content::Content::Ready(image), None) => image,
            (host::content::Content::Ready(_), Some(_)) => {
                return Err("--archive-entry is for ZIP files with multiple games".into());
            }
            (host::content::Content::Choose(archive), Some(number)) => archive
                .select(usize::try_from(number - 1).unwrap_or(usize::MAX), &cancel)
                .map_err(|e| format!("cannot open {}: {e}", options.program.display()))?,
            (host::content::Content::Choose(archive), None) => {
                let mut message = String::from("Choose a game with --archive-entry NUMBER:");
                for (row, label) in archive.labels().enumerate() {
                    use std::fmt::Write as _;
                    let _ = write!(message, "\n  {}. {label}", row + 1);
                }
                return Err(message);
            }
        };
        let existing = options
            .save
            .as_deref()
            .map(read_existing)
            .transpose()?
            .flatten();
        let mut files: [Option<SaveFile<'a>>; gamepad::PORTS] = Default::default();
        let mut accessories: [Option<Accessory>; gamepad::PORTS] = Default::default();
        let mut starts: [Option<script::Pak>; gamepad::PORTS] = Default::default();
        for (port, pak) in ports.into_iter().enumerate() {
            (accessories[port], starts[port]) = match pak {
                Some(PortPak::Controller(path)) => {
                    let (existing, pak) = read_pak(path)?;
                    let start = script::Pak::Controller(host::sha256_hex(pak.as_slice()));
                    // A missing file begins with the Pak's all-zero bytes.
                    // It is written only after the guest changes them.
                    files[port] = Some(SaveFile::new(
                        PORT_PAK_NAMES[port],
                        PORT_PAK_KEYS[port],
                        Some(path),
                        existing,
                        Some(pak.to_vec()),
                    ));
                    (Some(Accessory::ControllerPak(pak)), Some(start))
                }
                Some(PortPak::Rumble) => (Some(Accessory::RumblePak), Some(script::Pak::Rumble)),
                None => (None, None),
            };
        }
        // The host API still separates the always-connected first port from
        // ports 2–4. Keep that distinction at launch, not in file ownership.
        let [accessory, extras @ ..] = accessories;
        let mut session = CartridgeSession::boot_image(
            image,
            existing.clone().map(Vec::into_boxed_slice),
            LaunchHardware::default(),
            accessory,
        )
        .map_err(|e| format!("cannot boot {}: {e}", options.program.display()))?;
        for (index, accessory) in extras.into_iter().enumerate() {
            if accessory.is_some() {
                assert!(
                    session.set_extra_accessory(index + 1, accessory),
                    "a booted session that has not run is at a finished tick"
                );
            }
        }
        let cartridge_id = session
            .cartridge_sha256()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let [pak, ports @ ..] = starts;
        // An existing file is the board's starting contents; a new board
        // does not add a save-file identity to a recording.
        let start = script::Start::Boot {
            save: existing.as_deref().map(host::sha256_hex),
            pak,
            ports,
        };
        let mut files = SaveFiles {
            save: SaveFile::new(
                "save",
                "save",
                options.save.as_deref(),
                existing,
                session.save().map(<[u8]>::to_vec),
            ),
            paks: files,
        };
        for file in std::iter::once(&mut files.save).chain(files.paks.iter_mut().flatten()) {
            file.reserved = protected_paths
                .iter()
                .map(|(_, path)| {
                    let at_boot = resolved_name(path).unwrap_or_else(|_| path.to_path_buf());
                    (path.to_path_buf(), at_boot)
                })
                .collect();
        }
        Ok(Self {
            session,
            files,
            cartridge_id,
            start,
            protected_paths,
        })
    }
}

pub fn run(options: &Options) -> Result<(), String> {
    let use_native = options.engine == Some(crate::CartridgeEngine::Native);
    #[cfg(not(feature = "native-cpu"))]
    if use_native {
        return Err("--engine native requires a build with the native-cpu feature".into());
    }
    #[cfg(feature = "native-cpu")]
    let mut native = use_native.then(pinch64_core::NativeCpu::default);

    let Launch {
        mut session,
        mut files,
        cartridge_id,
        start,
        protected_paths,
    } = Launch::prepare(options)?;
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
    // Keyboard timeline changes and renderer reconstruction end capture.
    let mut replayable = true;
    let mut recorded_until = None;
    // The run stopped where a replayed recording ends.
    let mut ended = false;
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
    let mut sound = Sound::with_dump(audio.as_ref(), options.audio_dump.as_deref())?;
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
    // The latest new image presented, for the control client.
    let mut image: Option<control::Image> = None;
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
                    } => match command(key, &mut session, &mut slot) {
                        CommandOutcome::Unchanged => {}
                        #[cfg(feature = "rdp")]
                        CommandOutcome::RendererInterrupted => {
                            reported.halt = false;
                            if session.halted().is_some()
                                && let Some(gamepads) = gamepads.as_mut()
                            {
                                gamepads.stop_rumble();
                            }
                            if replayable {
                                replayable = false;
                                recorded_until = Some(run);
                                if options.record.is_some() || trace.is_some() {
                                    eprintln!(
                                        "renderer reconstruction before field {run}. Replay capture stops here."
                                    );
                                }
                            }
                        }
                        CommandOutcome::TimelineChanged => {
                            #[cfg(feature = "native-cpu")]
                            if let Some(engine) = native.as_mut() {
                                *engine = pinch64_core::NativeCpu::default();
                            }
                            sound.clear();
                            // The next field's motor state decides, from the new timeline.
                            if let Some(gamepads) = gamepads.as_mut() {
                                gamepads.stop_rumble();
                            }
                            reported.halt = false;
                            if replayable
                                && let Some(note) = timeline_left(options, trace.is_some(), false)
                            {
                                replayable = false;
                                recorded_until = Some(run);
                                eprintln!("{note} before field {run}");
                            }
                        }
                    },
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
                    // A diverted save is protected like the session's other files.
                    let mut protected = protected_paths.clone();
                    protected.extend(files.diverted().map(|path| ("the diverted save", path)));
                    host::check_output_paths(&protected, &[("screenshot", path)])?;
                    draw(&mut canvas, texture.as_ref().map(|(target, _)| target))?;
                    let shot = canvas.read_pixels(None).map_err(|e| e.to_string())?;
                    shot.save_bmp(path)
                        .map_err(|e| format!("cannot save {}: {e}", path.display()))
                };
                let next = control.serve(&mut control::View {
                    gamepads: gamepads.as_mut(),
                    session: &session,
                    #[cfg(feature = "native-cpu")]
                    native: native.as_ref(),
                    field: run,
                    image,
                    focus,
                    halted: session.halted().map(|halt| format!("{halt:?}")),
                    audio: control::AudioView {
                        last: last_audio.as_ref().map(|(field, audio)| (*field, audio)),
                        total_frames: guest_frames,
                        host: &|| sound.host_audio(),
                    },
                    files: &|| files.status(),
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
            #[cfg(feature = "native-cpu")]
            let outcome = if let Some(engine) = native.as_mut() {
                session.run_native_field_with_controllers(state, others, engine)
            } else {
                session.run_field_with_controllers(state, others)
            };
            #[cfg(not(feature = "native-cpu"))]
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
            let (outcome_name, field_halt) = match &outcome {
                CartridgeField::Field => ("field", None),
                CartridgeField::NoField => ("no_field", None),
                CartridgeField::Halted(stopped) => ("halted", Some(format!("{stopped:?}"))),
            };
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
            files.sync_field(&session);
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
                        files: files.status(),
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
    let mut failures = files.finish(&session);
    match looped {
        // The step in progress is answered, and the trace and recording are
        // still written: a failed save write fails the session afterwards.
        Ok(()) => {
            if let Some(control) = control.as_mut() {
                control.finish(stop, run, files.status(), gamepads.as_mut());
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
    #[cfg(feature = "native-cpu")]
    if let Some(engine) = native.as_ref() {
        eprintln!("Native CPU {}", control::native_execution(engine));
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

/// The bytes of `path`, or `None` if it does not exist.
fn read_existing(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot read {}: {e}", path.display())),
    }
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

#[derive(Debug, Eq, PartialEq)]
enum CommandOutcome {
    Unchanged,
    #[cfg(feature = "rdp")]
    RendererInterrupted,
    TimelineChanged,
}

/// F1 resets, keeping the committed save. F5/F7 save and load one in-memory
/// state, including its save board. F7 first recovers a stopped renderer if owed.
fn command(
    key: Scancode,
    session: &mut CartridgeSession,
    slot: &mut Option<CartridgeSnapshot>,
) -> CommandOutcome {
    match key {
        Scancode::F1 => {
            session.reset();
            CommandOutcome::TimelineChanged
        }
        Scancode::F5 => {
            match session.snapshot() {
                Some(snapshot) => *slot = Some(snapshot),
                None => eprintln!("no state while an RDP submission awaits the renderer"),
            }
            CommandOutcome::Unchanged
        }
        // The slot holds only this session's states, taken with the renderer
        // choice it keeps for its whole run.
        Scancode::F7 => {
            #[cfg(feature = "rdp")]
            match session.recover_renderer() {
                Ok(true) => {
                    eprintln!("renderer recovered. Press F7 again to load the saved state.");
                    return CommandOutcome::RendererInterrupted;
                }
                Ok(false) => {}
                Err(error) => {
                    eprintln!("could not recover the current renderer: {error}");
                    return CommandOutcome::Unchanged;
                }
            }
            let Some(snapshot) = slot else {
                return CommandOutcome::Unchanged;
            };
            match session.restore(snapshot) {
                Ok(()) => CommandOutcome::TimelineChanged,
                Err(error) => {
                    eprintln!("could not load the saved state: {error}");
                    #[cfg(feature = "rdp")]
                    if matches!(error, host::RestoreError::Renderer { .. }) {
                        if session.renderer_recovery_pending() {
                            eprintln!("press F7 to rebuild the current session's renderer");
                        }
                        return CommandOutcome::RendererInterrupted;
                    }
                    CommandOutcome::Unchanged
                }
            }
        }
        _ => CommandOutcome::Unchanged,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refused_f7_leaves_the_current_timeline_in_place() {
        let image = include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64");
        let mut session = CartridgeSession::boot(image.to_vec(), None).unwrap();
        let other = CartridgeSession::boot_with_hardware(
            image.to_vec(),
            None,
            LaunchHardware {
                expansion_pak: true,
                ..LaunchHardware::default()
            },
        )
        .unwrap();
        let mut slot = Some(other.snapshot().unwrap());
        let before = session.machine().state_digest();

        assert_eq!(
            command(Scancode::F7, &mut session, &mut slot),
            CommandOutcome::Unchanged
        );
        assert_eq!(session.machine().state_digest(), before);
        assert!(slot.is_some());
    }

    #[test]
    fn an_unconfirmed_replacement_stays_in_the_control_report() {
        let save = SaveFile {
            what: "save",
            key: "save",
            path: Some(Path::new("progress.sav")),
            persisted: None,
            unsaved_reported: false,
            error: Some("directory sync failed".into()),
            on_disk: None,
            diverted: None,
            reserved: Vec::new(),
        };
        assert_eq!(
            save.status().unwrap(),
            serde_json::json!({
                "file": "save",
                "path": "progress.sav",
                "error": "directory sync failed",
                "conflict": null
            })
        );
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
}
