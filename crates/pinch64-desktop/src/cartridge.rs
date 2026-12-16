// SPDX-License-Identifier: GPL-3.0-or-later

//! `--cartridge`: boot a cartridge image through `pinch64-host`'s cartridge
//! session and own its save, cartridge clock, Controller Pak and Game Boy
//! save files.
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
//! SHA-256, so it replays on any dump byte order. After `start boot` it lists
//! the selected hardware (`expansion-pak` and/or `buffered-eeprom`), then
//! `save SHA256` for a save file read at boot, the clock when present and
//! `pak SHA256` for each that was read (a new all-zero Pak included), or
//! `rumble` for a Rumble Pak, or `transfer SHA256 [gbsave SHA256]` for a
//! Transfer Pak's Game Boy ROM and save, then the same after `port P` for
//! controllers 2–4 (`--port-controller-pak`, `--port-rumble-pak`,
//! `--port-transfer-pak`). A Game Boy save file follows
//! [`host::game_boy_save`]: a RAM change is written at the end of its field,
//! and a clock that counted on at exit.
//!
//! With a Rumble Pak, that controller's gamepad vibrates while the guest runs
//! the motor, and stops when the guest halts, a key resets or loads a state,
//! or the run ends.

use crate::{Options, Reported, VIEW, control, load_script, open_gamepads, script, timeline_left};
use pinch64_host::{
    self as host, Accessory, CONTROLLER_PAK_BYTES, CartridgeField, CartridgeSession,
    CartridgeSnapshot, LaunchHardware, Pacer, pace_for, write_state,
};
use pinch64_sdl::{Sound, diagnostic, gamepad, input};
use sdl3::event::Event;
use sdl3::keyboard::Scancode;
use sdl3::pixels::{Color, PixelFormat};
use sdl3::render::{FRect, ScaleMode};
use sdl3::sys::render::SDL_RendererLogicalPresentation;
use std::borrow::Cow;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Committed bytes as last written to (or read from) their file: the
/// cartridge save, a Controller Pak or a Game Boy save.
struct SaveFile<'a> {
    what: &'static str,
    /// The file's name in control replies.
    key: &'static str,
    /// The option that names the file.
    option: &'static str,
    path: Option<&'a Path>,
    persisted: Option<Vec<u8>>,
    unsaved_reported: bool,
    /// The last write's error, until a write succeeds; reported once.
    error: Option<String>,
    /// For a Game Boy save with a clock, the RAM bytes before the clock
    /// footer: a field's end writes the file only when they change, and
    /// the footer, which changes as guest time passes, goes with them and
    /// at exit.
    steady: Option<usize>,
    /// The bytes of the file being written, as this session last read or
    /// wrote them (`None`: absent).
    on_disk: Option<Vec<u8>>,
    /// Check our last publication at exit, even after a clean final field.
    /// A file only read at boot remains the user's input.
    published: bool,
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

struct SaveTarget {
    path: PathBuf,
    matches_baseline: bool,
    #[cfg(target_os = "linux")]
    _lock: host::SaveLock,
    #[cfg(windows)]
    _lock: std::fs::File,
}

impl<'a> SaveFile<'a> {
    /// A file that held `existing` at boot (`None`: absent), whose session
    /// starts from `starting` when it did not exist. A Game Boy save sets
    /// both itself: it compares the raw bytes it read but keeps them in the
    /// form Pinch64 writes.
    fn new(
        what: &'static str,
        key: &'static str,
        option: &'static str,
        path: Option<&'a Path>,
        existing: Option<Vec<u8>>,
        starting: Option<Vec<u8>>,
    ) -> Self {
        Self {
            what,
            key,
            option,
            path,
            persisted: existing.clone().or(starting),
            unsaved_reported: false,
            error: None,
            steady: None,
            on_disk: existing,
            published: false,
            diverted: None,
            reserved: Vec::new(),
        }
    }

    /// The file to write: the `--save`, Controller Pak or Game Boy save file, or, once another program
    /// changed or created that file since this session last read or wrote
    /// it, a `.conflict` file beside it, so that file's contents are not
    /// replaced. The `.conflict` file is checked the same way and diverted
    /// again if it is changed.
    fn target(&mut self, path: &'a Path) -> Result<SaveTarget, String> {
        loop {
            let target = self.diverted.clone().unwrap_or_else(|| path.to_path_buf());
            // Reserve the directory write_state will actually replace in.
            // A dangling link must stay pending: its referent could appear
            // in another directory between comparison and publication.
            #[cfg(windows)]
            let target = match std::fs::symlink_metadata(&target) {
                Ok(metadata) if metadata.is_symlink() => std::fs::canonicalize(&target)
                    .map_err(|e| format!("cannot resolve {}: {e}", target.display()))?,
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(format!("cannot inspect {}: {e}", target.display()));
                }
                _ => target,
            };
            #[cfg(any(target_os = "linux", windows))]
            let lock = host::lock_save_target(&target).map_err(|error| {
                format!(
                    "cannot write the {} to {}: cannot lock destination: {error}",
                    self.what,
                    target.display()
                )
            })?;
            // Compare the same inode we locked. A directory lock means
            // the file was absent at the first-publication check.
            #[cfg(target_os = "linux")]
            let current = compare_save(lock.file(), self.on_disk.as_deref());
            #[cfg(not(target_os = "linux"))]
            let current = match std::fs::File::open(&target) {
                Ok(file) => compare_save(&file, self.on_disk.as_deref()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(SaveComparison::Missing),
                Err(e) => Err(e),
            };
            let current = current.map_err(|e| format!("cannot read {}: {e}", target.display()))?;
            // A file removed by another program is simply written again.
            if current != SaveComparison::Changed {
                return Ok(SaveTarget {
                    path: target,
                    matches_baseline: current == SaveComparison::Same || self.on_disk.is_none(),
                    #[cfg(any(target_os = "linux", windows))]
                    _lock: lock,
                });
            }
            let diverted = conflict_path(path, &self.reserved)?;
            diagnostic!(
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

/// The write time that ends a Game Boy clock footer and a cartridge clock
/// file.
const WRITE_TIME_BYTES: usize = 8;
/// A cartridge clock file's blocks 0 and 1, which only the guest changes.
/// Its time block and write time change as time passes.
const CLOCK_STEADY_BYTES: usize = 16;

impl SaveFile<'_> {
    /// Write `current`, the session's committed bytes, if they changed.
    /// Without a file (the save and a Game Boy save can have none) a change
    /// is reported once and kept only in memory; a Game Boy clock that only
    /// counted on is not reported.
    fn sync(&mut self, current: Option<&[u8]>, at_exit: bool) -> Result<(), String> {
        let Some(current) = current else {
            return Ok(());
        };
        let compared = match self.steady {
            Some(steady) if !at_exit => steady,
            // The footer ends with its write time, which alone is no change.
            Some(_) => current.len().saturating_sub(WRITE_TIME_BYTES),
            None => current.len(),
        };
        let persisted = self
            .persisted
            .as_deref()
            .and_then(|bytes| bytes.get(..compared));
        let unchanged = persisted == current.get(..compared);
        if unchanged && self.error.is_none() && !(at_exit && self.published) {
            return Ok(());
        }
        match self.path {
            Some(path) => {
                let target = self
                    .target(path)
                    .inspect_err(|e| self.error = Some(e.clone()))?;
                // A failed attempt may have stopped before comparing bytes.
                // A guest revert clears the error only after confirming the
                // same baseline. Diversion clears persisted for the new name.
                if unchanged && self.persisted.is_some() && target.matches_baseline {
                    self.error = None;
                    return Ok(());
                }
                let written = write_state(&target.path, current);
                // The file now holds these bytes, even when only the directory
                // sync after the replacement failed.
                if !matches!(written, Err(host::WriteStateError::BeforeReplacement(_))) {
                    self.on_disk = Some(current.to_vec());
                    self.published = true;
                }
                if let Err(e) = written {
                    if matches!(e, host::WriteStateError::DirectorySync(_)) {
                        self.persisted = None;
                    }
                    let e = format!(
                        "cannot write the {} to {}: {e}",
                        self.what,
                        target.path.display()
                    );
                    self.error = Some(e.clone());
                    return Err(e);
                }
                self.persisted = Some(current.to_vec());
                self.error = None;
            }
            None if !self.unsaved_reported => {
                // Only a RAM change is reported: a Game Boy clock counts on
                // by itself, and one the guest sets, or a clock-only
                // cartridge's, goes unreported.
                let guest = self.steady.unwrap_or(current.len());
                if self
                    .persisted
                    .as_deref()
                    .and_then(|bytes| bytes.get(..guest))
                    != current.get(..guest)
                {
                    self.unsaved_reported = true;
                    diagnostic!(
                        "the guest changed its {}; without {} it is not kept",
                        self.what,
                        self.option
                    );
                }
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
        match self.sync(current, false) {
            Ok(()) if failing => diagnostic!("the {} is up to date again", self.what),
            Ok(()) => {}
            Err(e) if !failing => {
                diagnostic!("{e}; the session continues and retries at each field");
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
/// then the cartridge clock file, then Controller Pak and Game Boy save files
/// in port order, including when an earlier write fails.
struct SaveFiles<'a> {
    save: SaveFile<'a>,
    /// For a cartridge with a Joybus clock, its clock file.
    clock: Option<SaveFile<'a>>,
    paks: [Option<SaveFile<'a>>; gamepad::PORTS],
    /// Whether each port's file is a Game Boy save rather than a Controller
    /// Pak.
    game_boy: [bool; gamepad::PORTS],
}

impl<'a> SaveFiles<'a> {
    fn all(&self) -> impl Iterator<Item = &SaveFile<'a>> {
        std::iter::once(&self.save)
            .chain(&self.clock)
            .chain(self.paks.iter().flatten())
    }

    fn with_contents<'s>(
        &mut self,
        session: &'s CartridgeSession,
    ) -> impl Iterator<Item = (&mut SaveFile<'a>, Option<Cow<'s, [u8]>>)> {
        let game_boy = self.game_boy;
        // Every Game Boy clock footer of one pass carries the same time.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        let clock = self.clock.as_mut().map(|file| {
            let contents = session
                .cartridge_clock_file(now)
                .map(|bytes| Cow::Owned(bytes.to_vec()));
            (file, contents)
        });
        std::iter::once((&mut self.save, session.save().map(Cow::Borrowed)))
            .chain(clock)
            .chain(
                self.paks
                    .iter_mut()
                    .enumerate()
                    .filter_map(move |(port, file)| {
                        let contents = if game_boy[port] {
                            session.game_boy_save_file(port, now).map(Cow::Owned)
                        } else {
                            match port {
                                0 => session.controller_pak(),
                                _ => session.extra_controller_pak(port),
                            }
                            .map(|pak| Cow::Borrowed(pak.as_slice()))
                        };
                        file.as_mut().map(|file| (file, contents))
                    }),
            )
    }

    fn sync_field(&mut self, session: &CartridgeSession) {
        for (file, contents) in self.with_contents(session) {
            file.sync_field(contents.as_deref());
        }
    }

    /// Attempt every remaining write at exit, retaining all failures.
    fn finish(&mut self, session: &CartridgeSession) -> Vec<String> {
        let failures = self
            .with_contents(session)
            .filter_map(|(file, contents)| file.sync(contents.as_deref(), true).err())
            .collect();
        // Repeated at exit, so a script that reads the file is not misled.
        for file in self.all() {
            if let (Some(path), Some(diverted), None) = (file.path, &file.diverted, &file.error) {
                diagnostic!(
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
        self.all().filter_map(|file| file.diverted.as_deref())
    }

    fn pending_write(&self) -> Option<&str> {
        self.all().find_map(|file| file.error.as_deref())
    }

    fn status(&self) -> serde_json::Value {
        self.all().filter_map(SaveFile::status).collect()
    }
}

/// What the command line puts in one controller's Pak slot.
#[derive(Clone, Copy)]
enum PortPak<'a> {
    Controller(&'a Path),
    Rumble,
    /// A Transfer Pak with this Game Boy ROM and, if given, save file.
    Transfer {
        rom: &'a Path,
        save: Option<&'a Path>,
    },
}

/// Normalize the port-1 flags and repeated port flags into controller order.
fn port_paks(options: &Options) -> Result<[Option<PortPak<'_>>; gamepad::PORTS], String> {
    let mut paks = [None; gamepad::PORTS];
    paks[0] = match options.controller_pak.as_deref() {
        Some(path) => Some(PortPak::Controller(path)),
        None if options.rumble_pak => Some(PortPak::Rumble),
        None => options
            .transfer_pak
            .as_deref()
            .map(|rom| PortPak::Transfer {
                rom,
                save: options.game_boy_save.as_deref(),
            }),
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
        )
        .chain(
            options
                .port_transfer_pak
                .iter()
                .map(|(port, rom)| (*port, PortPak::Transfer { rom, save: None })),
        );
    for (port, pak) in named {
        if paks[port - 1].replace(pak).is_some() {
            return Err(format!("controller {port} is given more than one Pak"));
        }
    }
    for (port, path) in &options.port_game_boy_save {
        match &mut paks[port - 1] {
            Some(PortPak::Transfer {
                save: save @ None, ..
            }) => *save = Some(path),
            Some(PortPak::Transfer { .. }) => {
                return Err(format!(
                    "controller {port} is given more than one Game Boy save"
                ));
            }
            _ => {
                return Err(format!(
                    "--port-game-boy-save {port} needs --port-transfer-pak {port}"
                ));
            }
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

const PORT_GAME_BOY_SAVE_OPTIONS: [&str; gamepad::PORTS] = [
    "--game-boy-save",
    "--port-game-boy-save 2",
    "--port-game-boy-save 3",
    "--port-game-boy-save 4",
];

/// Game Boy save files in control replies, in port order.
const PORT_GAME_BOY_KEYS: [&str; gamepad::PORTS] = [
    "game_boy_save_1",
    "game_boy_save_2",
    "game_boy_save_3",
    "game_boy_save_4",
];

/// Names of Game Boy save files in reports, in port order.
const PORT_GAME_BOY_NAMES: [&str; gamepad::PORTS] = [
    "Game Boy save",
    "Game Boy save of controller 2",
    "Game Boy save of controller 3",
    "Game Boy save of controller 4",
];

/// A Transfer Pak's cartridge from its ROM and save files, and its
/// start-line identity.
fn read_game_boy(
    rom_path: &Path,
    save_path: Option<&Path>,
) -> Result<(host::GameBoyCartridge, script::Pak, Option<Vec<u8>>), String> {
    let rom =
        std::fs::read(rom_path).map_err(|e| format!("cannot read {}: {e}", rom_path.display()))?;
    let existing = save_path.map(read_existing).transpose()?.flatten();
    let start = script::Pak::Transfer {
        rom: host::sha256_hex(&rom),
        save: existing.as_deref().map(host::sha256_hex),
    };
    let cartridge = host::game_boy_save::mount(rom.into(), existing.as_deref()).map_err(|e| {
        let source = match (save_path, &existing) {
            (Some(path), Some(_)) => format!("{} with {}", rom_path.display(), path.display()),
            _ => rom_path.display().to_string(),
        };
        format!("cannot insert the Game Boy cartridge {source}: {e}")
    })?;
    Ok((cartridge, start, existing))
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
    fn prepare(options: &'a Options, startup: &mut Startup) -> Result<Self, String> {
        let ports = port_paks(options)?;
        let mut outputs = Vec::new();
        if let Some(save) = &options.save {
            outputs.push(("--save", save.as_path()));
        }
        if let Some(clock) = &options.clock {
            outputs.push(("--clock", clock.as_path()));
        }
        for (index, pak) in ports.iter().enumerate() {
            match pak {
                Some(PortPak::Controller(path)) => outputs.push((PORT_PAK_OPTIONS[index], *path)),
                Some(PortPak::Transfer {
                    save: Some(path), ..
                }) => outputs.push((PORT_GAME_BOY_SAVE_OPTIONS[index], *path)),
                _ => {}
            }
        }
        outputs.extend(options.diagnostic_outputs());
        let mut protected_paths = options.read_only_files();
        startup.stage = "paths";
        host::check_output_paths(&protected_paths, &outputs)?;
        protected_paths.extend(outputs);
        startup.stage = "content";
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
        startup.stage = "media";
        let existing = options
            .save
            .as_deref()
            .map(read_existing)
            .transpose()?
            .flatten();
        let mut files: [Option<SaveFile<'a>>; gamepad::PORTS] = Default::default();
        let mut accessories: [Option<Accessory>; gamepad::PORTS] = Default::default();
        let mut starts: [Option<script::Pak>; gamepad::PORTS] = Default::default();
        let mut game_boy = [false; gamepad::PORTS];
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
                        PORT_PAK_OPTIONS[port],
                        Some(path),
                        existing,
                        Some(pak.to_vec()),
                    ));
                    (Some(Accessory::ControllerPak(pak)), Some(start))
                }
                Some(PortPak::Rumble) => (Some(Accessory::RumblePak), Some(script::Pak::Rumble)),
                Some(PortPak::Transfer { rom, save }) => {
                    let (cartridge, start, existing) = read_game_boy(rom, save)?;
                    // The file as read, in the form Pinch64 writes it: a
                    // missing file is the cartridge's new save, and a file
                    // without a clock footer or with unused MBC2 bits is
                    // rewritten only once its RAM or clock changes.
                    let persisted = host::game_boy_save::file(&cartridge, Default::default(), 0);
                    let clock = cartridge.clock_at(Default::default()).is_some();
                    game_boy[port] = true;
                    files[port] = persisted.is_some().then(|| SaveFile {
                        persisted,
                        // The raw bytes, which another program's change is
                        // told apart from.
                        on_disk: existing,
                        steady: clock.then(|| host::game_boy_save::ram_len(&cartridge)),
                        ..SaveFile::new(
                            PORT_GAME_BOY_NAMES[port],
                            PORT_GAME_BOY_KEYS[port],
                            PORT_GAME_BOY_SAVE_OPTIONS[port],
                            save,
                            None,
                            None,
                        )
                    });
                    (Some(Accessory::TransferPak(Some(cartridge))), Some(start))
                }
                None => (None, None),
            };
        }
        // The host API still separates the always-connected first port from
        // ports 2–4. Keep that distinction at launch, not in file ownership.
        let [accessory, extras @ ..] = accessories;
        let clock_existing = options
            .clock
            .as_deref()
            .map(read_existing)
            .transpose()?
            .flatten();
        startup.stage = "boot";
        let mut session = CartridgeSession::boot_image(
            image,
            existing.clone().map(Vec::into_boxed_slice),
            LaunchHardware {
                expansion_pak: options.expansion_pak,
                eeprom_mode: if options.buffered_eeprom {
                    pinch64_core::EepromMode::Buffered
                } else {
                    pinch64_core::EepromMode::Timed
                },
                ..LaunchHardware::default()
            },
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
        // A clock counts from its file, or from local time, corrected for
        // the time now. A replay later swaps in its recorded clock.
        let clock_file = if session.cartridge_clock().is_some() {
            let clock = host::cartridge_clock::mount(
                clock_existing.as_deref(),
                Some(host::cartridge_clock::WallClock::now()),
            )
            .map_err(|e| {
                let path = options
                    .clock
                    .as_deref()
                    .expect("a read clock file has a path");
                format!("cannot use {}: {e}", path.display())
            })?;
            assert!(
                session.set_cartridge_clock(clock),
                "a booted session that has not run accepts a whole-second clock"
            );
            // A missing file is written at the end of the first field, so
            // the clock keeps counting from this launch. Without a file only
            // a block the guest writes is reported as not kept.
            let mounted = options
                .clock
                .is_none()
                .then(|| session.cartridge_clock_file(0).map(|bytes| bytes.to_vec()))
                .flatten();
            Some(SaveFile {
                steady: Some(CLOCK_STEADY_BYTES),
                ..SaveFile::new(
                    "cartridge clock",
                    "clock",
                    "--clock",
                    options.clock.as_deref(),
                    clock_existing,
                    mounted,
                )
            })
        } else if options.clock.is_some() {
            return Err(format!(
                "{} has no cartridge clock; omit --clock",
                options.program.display()
            ));
        } else {
            None
        };
        let cartridge_id = session
            .cartridge_sha256()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let [pak, ports @ ..] = starts;
        // An existing file is the board's starting contents; a new board
        // does not add a save-file identity to a recording.
        let start = script::Start::Boot {
            expansion_pak: session.hardware().expansion_pak,
            eeprom_mode: session.hardware().eeprom_mode,
            save: existing.as_deref().map(host::sha256_hex),
            clock: session
                .cartridge_clock()
                .map(|clock| script::Start::clock_blocks(&clock)),
            pak,
            ports,
        };
        let mut files = SaveFiles {
            save: SaveFile::new(
                "save",
                "save",
                "--save",
                options.save.as_deref(),
                existing,
                session.save().map(<[u8]>::to_vec),
            ),
            clock: clock_file,
            paks: files,
            game_boy,
        };
        for file in std::iter::once(&mut files.save)
            .chain(&mut files.clock)
            .chain(files.paks.iter_mut().flatten())
        {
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

/// The endpoint is reserved before host initialization. Only report readiness
/// once the event loop can service it. Never include paths or endpoint data.
struct Startup {
    stage: &'static str,
    pending: bool,
}

impl Startup {
    fn report(&mut self, outcome: &str) -> Result<(), String> {
        if !std::mem::take(&mut self.pending) {
            return Ok(());
        }
        let status = serde_json::json!({
            "format": "pinch64-desktop-startup",
            "version": 1,
            "outcome": outcome,
            "stage": self.stage,
            "requests_attempted": 0,
        });
        let mut out = std::io::stdout().lock();
        writeln!(out, "{status}")
            .and_then(|()| out.flush())
            .map_err(|e| format!("cannot report desktop startup: {e}"))
    }
}

pub fn run(options: &Options) -> Result<(), String> {
    let mut startup = Startup {
        stage: "configuration",
        pending: options.startup_json,
    };
    let result = run_session(options, &mut startup);
    if result.is_err()
        && let Err(error) = startup.report("error")
    {
        diagnostic!("{error}");
    }
    result
}

fn run_session(options: &Options, startup: &mut Startup) -> Result<(), String> {
    let use_native = options.engine == Some(crate::CartridgeEngine::Native);
    #[cfg(not(feature = "native-cpu"))]
    if use_native {
        return Err("--engine native requires a build with the native-cpu feature".into());
    }
    if options.require_native_retirement && !use_native {
        return Err("--require-native-retirement requires --engine native".into());
    }
    #[cfg(feature = "native-cpu")]
    let mut native = use_native.then(pinch64_core::NativeCpu::default);

    let Launch {
        mut session,
        mut files,
        cartridge_id,
        mut start,
        protected_paths,
    } = Launch::prepare(options, startup)?;
    let script = options
        .input
        .as_deref()
        .map(|path| load_script(path, &cartridge_id, &mut start))
        .transpose()?;
    // A replay boots with the clock its recording started from. Without a
    // clock file that clock is the baseline a guest block write is told
    // apart from.
    if let Some(clock) = start.boot_clock()
        && session.cartridge_clock() != Some(clock)
    {
        assert!(
            session.set_cartridge_clock(clock),
            "a booted session that has not run accepts a whole-second clock"
        );
        if let Some(file) = files.clock.as_mut().filter(|file| file.path.is_none()) {
            file.persisted = Some(host::cartridge_clock::file(&clock, 0).to_vec());
        }
    }
    let script_end = script.as_ref().and_then(script::Script::end);
    let mut recorder = script::Recorder::new(&cartridge_id, &start);
    // Before any other output file: a control file that exists belongs to
    // another session, and this one must refuse before it truncates anything.
    startup.stage = "endpoint";
    let mut endpoint = options
        .control
        .as_deref()
        .map(control::Endpoint::open)
        .transpose()?;
    startup.stage = "trace";
    let mut trace = match &options.trace {
        Some(path) => Some(std::io::BufWriter::new(
            host::create_output_stream(path)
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
        diagnostic!(
            "{} has no recognized save board; {} is not used",
            options.program.display(),
            path.display()
        );
    }
    #[cfg(feature = "rdp")]
    let renderer = if session.hardware().expansion_pak {
        pinch64_host::Renderer::with_expansion_pak()
    } else {
        pinch64_host::Renderer::new()
    };
    #[cfg(feature = "rdp")]
    match renderer {
        Ok(renderer) => {
            assert!(
                session.attach_renderer(renderer),
                "a fresh session has not used the RDP"
            );
        }
        Err(e) => diagnostic!("no RDP renderer ({e}); a guest that draws will stop"),
    }
    #[cfg(not(feature = "rdp"))]
    diagnostic!("built without the rdp feature: a guest that draws will stop");

    startup.stage = "video";
    let sdl = sdl3::init().map_err(|e| e.to_string())?;
    let video = sdl.video().map_err(|e| e.to_string())?;
    let window = video
        .window(
            "Pinch64 (cartridge)",
            VIEW.0 * options.scale,
            VIEW.1 * options.scale,
        )
        .resizable()
        .build()
        .map_err(|e| e.to_string())?;
    let mut canvas = sdl3::render::create_renderer(window, None).map_err(|e| e.to_string())?;
    canvas
        .set_logical_size(VIEW.0, VIEW.1, SDL_RendererLogicalPresentation::LETTERBOX)
        .map_err(|e| e.to_string())?;
    let creator = canvas.texture_creator();
    let mut texture = None;
    let mut pixels: Vec<u32> = Vec::new();
    startup.stage = "audio";
    let mut sound = Sound::with_dump(&sdl, options.audio_dump.as_deref())?;
    startup.stage = "control";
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
    let mut output = TimelineOutput::default();
    // Why the loop ended, for a control client's step in progress.
    let mut stop = "quit";
    let mut quit = None;
    let mut reported_no_pad_rumble = [false; gamepad::PORTS];
    let mut reported_eeprom_contention = false;
    let mut pump = sdl.event_pump().map_err(|e| e.to_string())?;
    let mut pacer = Pacer::new(60.0);
    let mut paused = control.is_some();
    let mut slot = None;
    let mut reported = Reported::default();
    let mut run = 0u64;
    let mut screenshot_taken = false;
    let mut guest_frames = 0u64;

    startup.report("ready")?;

    // The fields run in a closure so that the save and Pak are written below
    // whichever way they end, an error exit included.
    let looped = (|| -> Result<(), String> {
        let mut pending: Option<control::Transition> = None;
        'fields: loop {
            loop {
                // Apply the validated request before pumping another keyboard event.
                let outcome = if let Some(action) = &pending {
                    if action.restore {
                        let checkpoint = control.as_ref().expect("control restore").checkpoint();
                        load_checkpoint(&mut session, checkpoint)
                    } else {
                        command(Scancode::F1, &mut session, &mut slot, files.pending_write())
                    }
                } else {
                    let Some(event) = pump.poll_event() else {
                        break;
                    };
                    if let Some(gamepads) = gamepads.as_mut() {
                        gamepads.event(&event);
                    }
                    sound.event(&event);
                    let key = match event {
                        Event::Quit { .. }
                        | Event::KeyDown {
                            scancode: Some(Scancode::Escape),
                            ..
                        } => break 'fields,
                        Event::KeyDown {
                            scancode: Some(key),
                            repeat: false,
                            ..
                        } => key,
                        _ => continue,
                    };
                    command(key, &mut session, &mut slot, files.pending_write())
                };
                match outcome {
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
                                diagnostic!(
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
                        output.replace_timeline();
                        paused = control.is_some();
                        texture = None;
                        // A paused control client may not request another field.
                        draw(&mut canvas, None)?;
                        canvas.present();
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
                            diagnostic!("{note} before field {run}");
                        }
                    }
                }
                if let Some(action) = pending.take() {
                    control
                        .as_mut()
                        .expect("transition came from control")
                        .transition_completed(
                            action,
                            &session,
                            run,
                            output.generation,
                            outcome == CommandOutcome::TimelineChanged,
                        );
                }
            }
            // An empty recording: it ends where this run starts.
            if script_end.is_some_and(|end| run >= end) {
                diagnostic!("the input script ends before field {run}: no field was run");
                ended = true;
                break;
            }
            let focus = keyboard_focus.focused_window_id().is_some();
            if let Some(control) = control.as_mut() {
                let mut screenshot = |path: &Path| -> Result<(), String> {
                    // A diverted save is protected like the session's other files.
                    let mut protected = protected_paths.clone();
                    protected.extend(files.diverted().map(|path| ("a diverted save file", path)));
                    host::check_output_paths(&protected, &[("screenshot", path)])?;
                    draw(&mut canvas, texture.as_ref().map(|(target, _)| target))?;
                    let shot = canvas.read_pixels(None).map_err(|e| e.to_string())?;
                    crate::save_screenshot(path, &shot)
                };
                let next = control.serve(&mut control::View {
                    gamepads: gamepads.as_mut(),
                    keyboard_controller: !options.control_gamepads_only,
                    session: &session,
                    pending_write: files.pending_write().is_some(),
                    #[cfg(feature = "native-cpu")]
                    native: native.as_ref(),
                    field: run,
                    timeline: output.generation,
                    image: output.image,
                    scanout: output.scanout.map(|(w, h)| (w, h, pixels.as_slice())),
                    focus,
                    halted: session.halted().map(|halt| format!("{halt:?}")),
                    last_polls: output.last_polls.as_ref(),
                    audio: control::AudioView {
                        last: output
                            .last_audio
                            .as_ref()
                            .map(|(field, audio)| (*field, audio)),
                        total_frames: guest_frames,
                        host: &|| sound.host_audio(),
                    },
                    files: &|| files.status(),
                    screenshot: &mut screenshot,
                });
                match next {
                    control::Next::Run => {}
                    control::Next::Transition(action) => {
                        pending = Some(action);
                        continue 'fields;
                    }
                    control::Next::Pump => continue 'fields,
                    control::Next::Idle => {
                        paused = true;
                        std::thread::sleep(Duration::from_millis(2));
                        continue 'fields;
                    }
                    control::Next::Quit(request) => {
                        quit = Some(request);
                        break 'fields;
                    }
                }
            }
            // Time waiting for a control client is not guest execution lag.
            // Keep the running schedule across back-to-back queued requests.
            let resumed = std::mem::take(&mut paused);
            if resumed {
                sound.resumed();
                pacer = Pacer::new(60.0);
            }
            let readings = control
                .as_ref()
                .map(|control| control.readings(gamepads.as_ref()));
            let pads = gamepads
                .as_ref()
                .map_or([None; gamepad::PORTS], gamepad::Gamepads::states);
            let ports = if options.control_gamepads_only {
                // --control excludes scripts. Use the same live SDL states
                // on all four ports, including absence on the first.
                pads
            } else {
                let held = pump.keyboard_state();
                let keyboard = input::controller(|key| held.is_scancode_pressed(key));
                gamepad::field_input(
                    script.as_ref().map(|script| script.ports_at(run)),
                    keyboard,
                    pads,
                )
            };
            if replayable {
                recorder.record(run, ports);
            }
            let before = session.machine().observe_cpu().time.ticks();
            #[cfg(feature = "native-cpu")]
            let outcome = if let Some(engine) = native.as_mut() {
                session.run_native_field_with_ports(ports, engine)
            } else {
                session.run_field_with_ports(ports)
            };
            #[cfg(not(feature = "native-cpu"))]
            let outcome = session.run_field_with_ports(ports);
            let eeprom_activity = session.machine().eeprom_activity();
            if !reported_eeprom_contention
                && eeprom_activity.is_some_and(|a| a.writes_busy != 0 || a.reads_busy != 0)
            {
                reported_eeprom_contention = true;
                diagnostic!(
                    "EEPROM contention: the game accessed a busy save chip. Progress may be incomplete unless the game retries."
                );
            }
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
                    diagnostic!(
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
                    diagnostic!("the guest VI is blank: no field started this request");
                }
                CartridgeField::NoField => {}
                CartridgeField::Halted(halt) if !reported.halt => {
                    reported.halt = true;
                    diagnostic!("guest stopped: {halt:?} (F1 resets)");
                }
                CartridgeField::Halted(_) => {}
            }
            let elapsed = session.machine().observe_cpu().time.ticks() - before;
            files.sync_field(&session);
            // One batch per AI rate the guest used this request, in order.
            let batches = session.take_audio();
            let mut audio_pressure = None;
            for (index, batch) in batches.iter().enumerate() {
                if batch.incomplete && !reported.audio_gap {
                    reported.audio_gap = true;
                    diagnostic!("guest audio capture was incomplete: delivering what was captured");
                }
                if index == 0 && control.is_some() && started && !resumed && !options.no_pacing {
                    audio_pressure =
                        sound.play_with_pressure(&sdl, batch, Some(pace_for(elapsed)))?;
                } else {
                    sound.play(&sdl, batch)?;
                }
            }
            if batches.is_empty() {
                sound.guest_silent();
            }
            let guest_audio = control::GuestAudio::new(&batches);
            guest_frames += guest_audio.frames() as u64;
            // The request's new scanout, for trace and control: only a request that
            // reached a field start has one, whatever the window still shows.
            output.scanout = None;
            if let Some((size, rgba)) = frame(&session) {
                pixels.clear();
                pixels
                    .extend(rgba.iter().map(|&[r, g, b, _]| {
                        u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b)
                    }));
                if started {
                    let narrow =
                        |side: u32| u16::try_from(side).expect("a VI scanout side fits u16");
                    output.scanout = Some((narrow(size.0), narrow(size.1)));
                    output.new_image(run);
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
                    output
                        .scanout
                        .map(|(width, height)| (width, height, pixels.as_slice())),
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
                diagnostic!("the input script ends before field {run}");
            }
            ended |= at_end;
            let last = at_end || options.frames.is_some_and(|limit| run >= limit);
            if last && let Some(path) = &options.screenshot {
                let shot = canvas.read_pixels(None).map_err(|e| e.to_string())?;
                crate::save_screenshot(path, &shot)?;
                screenshot_taken = true;
            }
            canvas.present();
            // Schedule at completion of the host work. Reporting a field may
            // take part of the wait, especially when sending a step reply.
            let schedule = (!last && !options.no_pacing).then(|| {
                let period = pace_for(elapsed);
                let now = Instant::now();
                (now, period, pacer.advance_at(period, now))
            });
            if let (Some(control), Some(readings)) = (control.as_mut(), readings) {
                let polls =
                    output
                        .last_polls
                        .insert(control::Polls::capture(&session, run - 1, before));
                control.field_run(
                    control::FieldRun {
                        polls,
                        audio_pressure,
                        pacing: schedule.map(|(_, period, decision)| control::Pacing {
                            period_ns: period.as_nanos(),
                            delay_ns: decision.delay.as_nanos(),
                            late_ns: decision.late.as_nanos(),
                            rebased: decision.rebased,
                            resumed,
                        }),
                        last,
                        field: run - 1,
                        timeline: output.generation,
                        outcome: outcome_name,
                        halt: field_halt,
                        ports,
                        image: output
                            .image
                            .filter(|image| started && image.field == run - 1)
                            .map(|image| image.serial),
                        audio: guest_audio.clone(),
                        cartridge_save_busy: session.machine().cartridge_save_busy(),
                        eeprom_activity,
                        files: files.status(),
                    },
                    readings,
                    gamepads.as_ref(),
                    focus,
                );
            }
            output.last_audio = Some((run - 1, guest_audio));
            if last {
                stop = "frames";
                break;
            }
            if let Some((at, _, decision)) = schedule {
                let remaining = decision.delay.saturating_sub(at.elapsed());
                if !remaining.is_zero() {
                    std::thread::sleep(remaining);
                }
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
    let cartridge_save_busy = session.machine().cartridge_save_busy();
    if cartridge_save_busy {
        diagnostic!("ending with an unfinished cartridge save; only completed writes can be saved");
    }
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
        && let Err(e) =
            crate::write_recording(path, &recorder.finish(recorded_until.unwrap_or(run)))
    {
        failures.push(format!("cannot write {}: {e}", path.display()));
    }
    #[cfg(feature = "native-cpu")]
    if let Some(engine) = native.as_ref() {
        diagnostic!("Native CPU {}", control::native_execution(engine));
        let stats = engine.stats();
        if options.require_native_retirement
            && (stats.retired == 0 || stats.entries <= stats.zero_retirement_entries)
        {
            failures.push(format!(
                "--require-native-retirement: expected generated work, got {} native retirements in {} entries ({} with zero retirements)",
                stats.retired, stats.entries, stats.zero_retirement_entries
            ));
        }
    }
    if let Some(request) = quit {
        drop(control);
        request.complete(
            files.status(),
            cartridge_save_busy,
            session.machine().eeprom_activity(),
            &failures,
        );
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
        diagnostic!("{note}");
    }
    Ok(())
}

/// Report all but the last of `failures`, which is returned.
fn last_failure(mut failures: Vec<String>) -> String {
    let returned = failures.pop().expect("at least one failure");
    for e in failures {
        diagnostic!("{e}");
    }
    returned
}

/// Only observations from the current timeline may be served to a client.
/// Field numbers, image serials and audio totals span the adapter's lifetime.
#[derive(Default)]
struct TimelineOutput {
    generation: u64,
    serial: u64,
    image: Option<control::Image>,
    /// Size of the last request's new pixels, even if the texture lives longer.
    scanout: Option<(u16, u16)>,
    last_audio: Option<(u64, control::GuestAudio)>,
    last_polls: Option<control::Polls>,
}

impl TimelineOutput {
    fn replace_timeline(&mut self) {
        self.generation += 1;
        self.image = None;
        self.scanout = None;
        self.last_audio = None;
        self.last_polls = None;
    }

    fn new_image(&mut self, field: u64) {
        self.serial += 1;
        self.image = Some(control::Image {
            serial: self.serial,
            field,
        });
    }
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

#[derive(Debug, PartialEq, Eq)]
enum SaveComparison {
    Missing,
    Same,
    Changed,
}

fn compare_save(file: &std::fs::File, baseline: Option<&[u8]>) -> std::io::Result<SaveComparison> {
    let metadata = file.metadata()?;
    #[cfg(target_os = "linux")]
    if metadata.is_dir() {
        return Ok(SaveComparison::Missing);
    }
    if !metadata.is_file() {
        return Err(std::io::Error::other("expected a regular save file"));
    }
    let Some(bytes) = baseline else {
        return Ok(SaveComparison::Changed);
    };
    if metadata.len() != bytes.len() as u64 {
        return Ok(SaveComparison::Changed);
    }
    // Even if an external writer grows the file after the size check,
    // only one byte beyond our own media is needed to detect a mismatch.
    let mut current = Vec::new();
    file.take(bytes.len() as u64 + 1)
        .read_to_end(&mut current)?;
    Ok(if current == bytes {
        SaveComparison::Same
    } else {
        SaveComparison::Changed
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
    pending_write: Option<&str>,
) -> CommandOutcome {
    match key {
        Scancode::F1 => {
            session.reset();
            CommandOutcome::TimelineChanged
        }
        Scancode::F5 => {
            match session.snapshot() {
                Some(snapshot) => *slot = Some(snapshot),
                None => diagnostic!("no state while an RDP submission awaits the renderer"),
            }
            CommandOutcome::Unchanged
        }
        // The slot holds only this session's states, taken with the renderer
        // choice it keeps for its whole run.
        Scancode::F7 => {
            #[cfg(feature = "rdp")]
            match session.recover_renderer() {
                Ok(true) => {
                    diagnostic!("renderer recovered. Press F7 again to load the saved state.");
                    return CommandOutcome::RendererInterrupted;
                }
                Ok(false) => {}
                Err(error) => {
                    diagnostic!("could not recover the current renderer: {error}");
                    return CommandOutcome::Unchanged;
                }
            }
            let Some(snapshot) = slot else {
                return CommandOutcome::Unchanged;
            };
            // Renderer recovery above keeps the live media. Loading an
            // older state would discard the bytes awaiting field retry.
            if let Some(error) = pending_write {
                diagnostic!(
                    "state not loaded while a write is pending: {error}. \
                     Resolve the error and let the session retry before pressing F7 again."
                );
                return CommandOutcome::Unchanged;
            }
            load_checkpoint(session, snapshot)
        }
        _ => CommandOutcome::Unchanged,
    }
}

fn load_checkpoint(session: &mut CartridgeSession, snapshot: &CartridgeSnapshot) -> CommandOutcome {
    match session.restore(snapshot) {
        Ok(()) => CommandOutcome::TimelineChanged,
        Err(error) => {
            diagnostic!("could not load the saved state: {error}");
            #[cfg(feature = "rdp")]
            if matches!(error, host::RestoreError::Renderer { .. }) {
                if session.renderer_recovery_pending() {
                    diagnostic!("press F7 to rebuild the current session's renderer");
                }
                return CommandOutcome::RendererInterrupted;
            }
            CommandOutcome::Unchanged
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeline_replacement_retires_output_without_reusing_image_serials() {
        let mut output = TimelineOutput::default();
        output.new_image(4);
        output.last_audio = Some((4, control::GuestAudio::default()));
        output.replace_timeline();
        assert!(output.image.is_none());
        assert!(output.last_audio.is_none());
        output.replace_timeline();
        assert_eq!(output.generation, 2);
        output.new_image(5);
        let image = output.image.unwrap();
        assert_eq!((image.serial, image.field), (2, 5));
    }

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
            command(Scancode::F7, &mut session, &mut slot, None),
            CommandOutcome::Unchanged
        );
        assert_eq!(session.machine().state_digest(), before);
        assert!(slot.is_some());
    }

    #[test]
    fn a_longer_replacement_is_a_conflict_without_reading_its_contents() {
        use std::io::Seek as _;

        // Use a small existing file. The position catches an unbounded read
        // without requiring a large allocation or an address space limit.
        let mut file = std::fs::File::open("Cargo.toml").unwrap();
        assert_eq!(
            compare_save(&file, Some(&[0xff; 4])).unwrap(),
            SaveComparison::Changed
        );
        assert_eq!(file.stream_position().unwrap(), 0);
    }

    #[cfg(any(target_os = "linux", windows))]
    #[test]
    fn overlapping_save_writers_preserve_the_first_publication() {
        let dir = std::env::temp_dir().join(format!("pinch64-save-writers-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();

        for (name, baseline) in [("missing.sav", None), ("existing.sav", Some(b"boot"))] {
            let path = dir.join(name);
            if let Some(bytes) = baseline {
                std::fs::write(&path, bytes).unwrap();
            }
            let session = || {
                SaveFile::new(
                    "save",
                    "save",
                    "--save",
                    Some(&path),
                    baseline.map(|bytes| bytes.to_vec()),
                    None,
                )
            };
            let (mut first, mut second) = (session(), session());
            let target = first.target(&path).unwrap();
            assert_eq!(target.path, path);
            assert!(target.matches_baseline);

            let error = second.sync(Some(b"next"), false).unwrap_err();
            assert!(error.contains("cannot lock destination"), "{name}: {error}");
            assert!(second.diverted.is_none());

            write_state(&target.path, b"kept").unwrap();
            drop(target);
            let conflict = path.with_added_extension("conflict");
            assert!(!conflict.exists());

            second.sync(Some(b"next"), false).unwrap();
            assert_eq!(second.diverted.as_deref(), Some(conflict.as_path()));
            assert_eq!(std::fs::read(&path).unwrap(), b"kept");
            assert_eq!(std::fs::read(&conflict).unwrap(), b"next");
        }

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn failed_last_port_write_blocks_f7_until_the_same_card_is_saved() {
        let image = include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64");
        let mut session = CartridgeSession::boot(image.to_vec(), None).unwrap();
        let card = |byte| {
            Some(Accessory::ControllerPak(Box::new(
                [byte; CONTROLLER_PAK_BYTES],
            )))
        };
        assert!(session.set_extra_accessory(3, card(0x11)));
        let mut slot = session.snapshot();
        assert!(session.set_extra_accessory(3, card(0x22)));

        let dir = std::env::temp_dir().join(format!("pinch64-f7-pak-{}", std::process::id()));
        let path = dir.join("four.mpk");
        let blocked = path.with_added_extension("partial");
        std::fs::create_dir(&dir).unwrap();
        std::fs::create_dir(&blocked).unwrap();
        let mut files = SaveFiles {
            save: SaveFile::new("save", "save", "--save", None, None, None),
            clock: None,
            paks: Default::default(),
            game_boy: [false; gamepad::PORTS],
        };
        files.paks[3] = Some(SaveFile::new(
            "Controller Pak",
            "controller_pak_4",
            "--port-controller-pak",
            Some(&path),
            None,
            None,
        ));
        files.sync_field(&session);
        assert!(files.pending_write().is_some());
        let before = session.machine().state_digest();
        assert_eq!(
            command(Scancode::F7, &mut session, &mut slot, files.pending_write()),
            CommandOutcome::Unchanged
        );
        assert_eq!(session.machine().state_digest(), before);
        std::fs::remove_dir(blocked).unwrap();
        files.sync_field(&session);
        assert_eq!(std::fs::read(&path).unwrap(), [0x22; CONTROLLER_PAK_BYTES]);
        assert_eq!(
            command(Scancode::F7, &mut session, &mut slot, files.pending_write()),
            CommandOutcome::TimelineChanged
        );
        assert_eq!(session.extra_controller_pak(3).unwrap()[0], 0x11);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn a_game_boy_clock_alone_is_written_at_exit_and_not_for_its_write_time() {
        let dir = std::env::temp_dir().join(format!("pinch64-gb-sync-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cart.sav");
        // Four RAM bytes, a clock (the two copies of five registers, here
        // shortened to 40 arbitrary bytes) and an 8-byte write time.
        let file = |ram: u8, clock: u8, time: u8| {
            let mut bytes = vec![ram; 4];
            bytes.extend([clock; 40]);
            bytes.extend([time; WRITE_TIME_BYTES]);
            bytes
        };
        let mut save = SaveFile {
            what: "Game Boy save",
            key: "game_boy_save_1",
            option: "--game-boy-save",
            path: Some(&path),
            persisted: Some(file(0, 0, 0)),
            unsaved_reported: false,
            error: None,
            steady: Some(4),
            on_disk: None,
            published: false,
            diverted: None,
            reserved: Vec::new(),
        };
        let written = || std::fs::read(&path).ok();
        // At a field's end only a RAM change writes.
        save.sync(Some(&file(0, 1, 1)), false).unwrap();
        assert_eq!(written(), None);
        save.sync(Some(&file(1, 1, 1)), false).unwrap();
        assert_eq!(written(), Some(file(1, 1, 1)));
        // At exit a new write time alone is no change, and a clock is.
        save.sync(Some(&file(1, 1, 2)), true).unwrap();
        assert_eq!(written(), Some(file(1, 1, 1)));
        save.sync(Some(&file(1, 2, 2)), true).unwrap();
        assert_eq!(written(), Some(file(1, 2, 2)));
        // Without a known file (as after a failed directory sync) the next
        // sync writes again.
        save.persisted = None;
        save.sync(Some(&file(1, 2, 3)), false).unwrap();
        assert_eq!(written(), Some(file(1, 2, 3)));
        // The session's own writes are never taken for another program's.
        assert_eq!(save.diverted, None);
        // Without a file, a clock change alone is not reported.
        save.path = None;
        save.sync(Some(&file(1, 3, 3)), true).unwrap();
        assert!(!save.unsaved_reported);
        save.sync(Some(&file(2, 3, 3)), false).unwrap();
        assert!(save.unsaved_reported);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_unconfirmed_replacement_stays_in_the_control_report() {
        let save = SaveFile {
            what: "save",
            key: "save",
            option: "--save",
            path: Some(Path::new("progress.sav")),
            persisted: None,
            unsaved_reported: false,
            error: Some("directory sync failed".into()),
            steady: None,
            on_disk: None,
            published: false,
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
