// SPDX-License-Identifier: GPL-3.0-or-later

//! Cold-boot accessories, scripted Pak changes between requests and explicit final card exports.
//! Each port gets an independent copy. Nothing is written back to an input file.

use crate::result::lower_hex;
use pinch64_host::movie::{PakEvent, PakSlot};
use pinch64_host::script::Pak;
use pinch64_host::{
    Accessory, CONTROLLER_PAK_BYTES, CartridgeSession, GameBoyCartridge, game_boy_save, sha256_hex,
};
use std::path::{Path, PathBuf};

/// The largest Game Boy ROM a supported mapper addresses (MBC5, 8 MiB).
const GAME_BOY_ROM_LIMIT: u64 = 8 << 20;

/// The accessory in each controller port at boot.
pub type PortAccessories = [Option<Accessory>; 4];
/// Transfer identities verified before boot.
pub type Transfers = [Option<Pak>; 4];

#[derive(clap::Args)]
pub struct PakOptions {
    /// Mount a copy of an existing 32 KiB Controller Pak on port 1. Guest
    /// writes affect the copy only.
    #[arg(long, value_name = "FILE")]
    controller_pak: Option<PathBuf>,
    /// Mount a Rumble Pak on port 1 and report its final guest motor state
    /// and which requests ended with the motor on.
    #[arg(long, conflicts_with = "controller_pak")]
    rumble_pak: bool,
    /// Keep ordinary controllers instead of automatic voice, mouse and
    /// Transfer Pak selection. Explicit choices and movie devices still apply.
    #[arg(long, conflicts_with = "movie")]
    pub(super) no_auto_devices: bool,
    /// Leave controller 1's slot empty at boot, even for an exact image
    /// with automatic rumble or Transfer Pak. Other ports are unaffected.
    #[arg(long, conflicts_with_all = ["controller_pak", "rumble_pak"])]
    pub(super) no_pak: bool,
    /// Mount an independent copy of an existing 32 KiB Controller Pak on
    /// port 2, 3 or 4. Repeatable.
    #[arg(long, value_name = "PORT=FILE", value_parser = extra_port_file)]
    port_controller_pak: Vec<(usize, PathBuf)>,
    /// Mount a Rumble Pak on port 2, 3 or 4. Repeatable.
    #[arg(long, value_name = "PORT", value_parser = clap::value_parser!(u8).range(2..=4))]
    port_rumble_pak: Vec<u8>,
    /// Mount a Bio Sensor on port PORT (1–4) whose synthetic pulse beats
    /// BPM times a minute of guest time from power-on; 0 never beats.
    /// Repeatable. A --movie-out movie names each sensor and its rate, and
    /// --movie fits them; traces do not record it.
    #[arg(long, value_name = "PORT=BPM", value_parser = bio_sensor, conflicts_with_all = ["movie", "verify_trace"])]
    bio_sensor: Vec<(usize, u16)>,
    /// Plug a Pokémon Snap Station's console link into controller port 4,
    /// as at the kiosk. The port answers as a controller at rest with the
    /// station in its Pak slot, so the input script cannot name port 4.
    /// When the game asks the station to reset the console (step 0x5a),
    /// the run resets it before the next request, keeping the station and
    /// the cartridge save. Movies and traces do not record it, and
    /// diagnostics kept in the machine cannot span the reset.
    #[arg(long, conflicts_with_all = ["movie", "movie_out", "verify_trace", "poll_input"])]
    snap_station: bool,
    /// Write each photo the game shows the Snap Station as a binary PPM
    /// (P6) image in this existing directory, named `photo-NN.ppm` from
    /// 01: the field that ends a quarter second after the game shows it,
    /// within the station's half-second hold. Existing files are never
    /// replaced.
    #[arg(long, value_name = "DIR", requires_all = ["snap_station", "render"])]
    snap_station_out: Option<PathBuf>,
    /// Insert a Transfer Pak in controller PORT (1–4) holding the Game Boy
    /// or Game Boy Color cartridge of GB_ROM (ROM-only, MBC1, MBC2, MBC3
    /// with or without its timer, MBC5, or the Game Boy Camera with its
    /// saved photos but no live capture). Its RAM starts at zero and a
    /// timer at day 0 unless --game-boy-save gives a save. Repeatable.
    /// Declared starts and movies name the ROM and save by SHA-256.
    /// PORT=none inserts an empty Transfer Pak (transfer none).
    /// Give a ROM file named none as ./none.
    #[arg(long, value_name = "PORT=GB_ROM|none", value_parser = transfer_slot)]
    transfer_pak: Vec<(usize, Option<PathBuf>)>,
    /// Start the Game Boy cartridge in controller PORT's Transfer Pak from
    /// a copy of this save file: its RAM and, for an MBC3 timer, a clock
    /// footer in the layout BGB and SameBoy use. A file of RAM alone starts
    /// the timer at day 0. The file is never written. Repeatable.
    #[arg(long, value_name = "PORT=FILE", value_parser = port_file)]
    game_boy_save: Vec<(usize, PathBuf)>,
    /// Write the final save of the Game Boy cartridge in controller PORT's
    /// Transfer Pak to a new file, in the --game-boy-save layout, with the
    /// clock as guest time left it. Existing files are never replaced.
    #[arg(long, value_name = "PORT=FILE", value_parser = port_file)]
    game_boy_save_out: Vec<(usize, PathBuf)>,
    /// Export the final raw Controller Pak on port 1–4 to a new file.
    /// Repeat once per mounted card. Existing files are never replaced.
    #[arg(long, value_name = "PORT=FILE", value_parser = port_file)]
    pak_out: Vec<(usize, PathBuf)>,
    /// Before request N, counted from 0 like script fields, change the Pak
    /// in port PORT: `none` removes it, `rumble` inserts a Rumble Pak and
    /// FILE inserts a copy of an existing 32 KiB Controller Pak. Inserting
    /// needs an empty slot, so a swap is a removal and a later insertion.
    /// While the guest has serial work in flight a change waits for the
    /// next request, as a hand would, and the port's later changes move
    /// back by the same delay. Repeatable, at most once per port and N;
    /// N must be less than --fields. After a refusal the port's later
    /// changes are skipped.
    /// Write a card named `none` or `rumble` as `./none` or `./rumble`.
    /// Each change reports the request it took effect before; a refused
    /// change, or one not made by the end, fails the run. Excludes
    /// --pak-out for a changed port.
    #[arg(long, value_name = "N:PORT=none|rumble|FILE", value_parser = pak_change)]
    pak_change: Vec<PlannedChange>,
}

#[derive(Clone)]
pub struct PlannedChange {
    before: u32,
    port: usize,
    target: Target,
}

#[derive(Clone)]
enum Target {
    None,
    Rumble,
    Card(PathBuf),
}

fn pak_change(text: &str) -> Result<PlannedChange, String> {
    let (before, rest) = text
        .split_once(':')
        .ok_or("expected N:PORT=none|rumble|FILE")?;
    let before = before
        .parse()
        .map_err(|_| "expected a request number N from 0")?;
    let (port, target) = port_file(rest)?;
    let target = match target.to_str() {
        Some("none") => Target::None,
        Some("rumble") => Target::Rumble,
        _ => Target::Card(target),
    };
    Ok(PlannedChange {
        before,
        port,
        target,
    })
}

/// A change with its card loaded, ready to apply.
pub struct Change {
    planned: u32,
    before: u32,
    done: bool,
    /// An attempt found the guest's serial work in flight. A busy change
    /// is retried before every later request until it is made or refused,
    /// so if it is still pending at the end, its last attempt was busy.
    busy: bool,
    port: usize,
    card: Option<Box<[u8; CONTROLLER_PAK_BYTES]>>,
    rumble: bool,
    /// The request the change took effect before, once made.
    made: Option<u32>,
}

/// What one change did, for the report.
#[derive(serde::Serialize)]
pub struct ChangeReport {
    pub planned: u32,
    pub request: u32,
    pub port: usize,
    pub change: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inserted_sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub removed_sha256: Option<String>,
    pub outcome: &'static str,
}

pub(crate) fn port_file(text: &str) -> Result<(usize, PathBuf), String> {
    let (port, file) = text
        .split_once('=')
        .filter(|(_, file)| !file.is_empty())
        .ok_or("expected PORT=FILE with a nonempty file name")?;
    let index = match port {
        "1" => 0,
        "2" => 1,
        "3" => 2,
        "4" => 3,
        _ => return Err("expected a controller port from 1 to 4".into()),
    };
    Ok((index, file.into()))
}

/// `PORT=GB_ROM`, or `PORT=none` for a Transfer Pak with no cartridge.
fn transfer_slot(text: &str) -> Result<(usize, Option<PathBuf>), String> {
    let (port, rom) = port_file(text)?;
    Ok((port, (rom.as_os_str() != "none").then_some(rom)))
}

fn bio_sensor(text: &str) -> Result<(usize, u16), String> {
    let (port, rate) = port_file(text).map_err(|_| "expected PORT=BPM with a port from 1 to 4")?;
    let rate = rate
        .to_str()
        .and_then(|rate| rate.parse().ok())
        .ok_or("expected a whole number of beats per minute")?;
    Ok((port, rate))
}

pub(crate) fn extra_port_file(text: &str) -> Result<(usize, PathBuf), String> {
    match port_file(text)? {
        (0, _) => Err("use --controller-pak FILE for port 1".into()),
        other => Ok(other),
    }
}

impl PakOptions {
    pub fn outputs(&self) -> impl Iterator<Item = (&'static str, &Path)> {
        self.pak_out
            .iter()
            .map(|(_, path)| ("--pak-out", path.as_path()))
            .chain(
                self.game_boy_save_out
                    .iter()
                    .map(|(_, path)| ("--game-boy-save-out", path.as_path())),
            )
    }

    // Include every card we can load in the output alias check.
    fn cards(&self) -> impl Iterator<Item = (usize, &Path)> {
        self.controller_pak
            .iter()
            .map(|path| (0, path.as_path()))
            .chain(
                self.port_controller_pak
                    .iter()
                    .map(|(index, path)| (*index, path.as_path())),
            )
    }

    fn change_cards(&self) -> impl Iterator<Item = &Path> {
        self.pak_change
            .iter()
            .filter_map(|change| match &change.target {
                Target::Card(path) => Some(path.as_path()),
                Target::None | Target::Rumble => None,
            })
    }

    pub fn files(&self) -> impl Iterator<Item = (&'static str, &Path)> {
        self.cards()
            .map(|(index, path)| {
                let name = if index == 0 {
                    "--controller-pak"
                } else {
                    "--port-controller-pak"
                };
                (name, path)
            })
            .chain(self.change_cards().map(|path| ("--pak-change", path)))
            .chain(
                self.transfer_pak
                    .iter()
                    .filter_map(|(_, path)| Some(("--transfer-pak", path.as_deref()?))),
            )
            .chain(
                self.game_boy_save
                    .iter()
                    .map(|(_, path)| ("--game-boy-save", path.as_path())),
            )
    }

    /// Load the planned changes in request order, keeping the given order
    /// for one request.
    pub fn changes(&self) -> Result<Vec<Change>, String> {
        for &(port, _) in &self.pak_out {
            if self.pak_change.iter().any(|change| change.port == port) {
                return Err(format!(
                    "--pak-out {} cannot follow a --pak-change on that port",
                    port + 1
                ));
            }
        }
        let mut changes = self
            .pak_change
            .iter()
            .map(|planned| {
                let card = match &planned.target {
                    Target::Card(path) => Some(read_card(path)?),
                    Target::None | Target::Rumble => None,
                };
                Ok(Change {
                    made: None,
                    done: false,
                    busy: false,
                    planned: planned.before,
                    before: planned.before,
                    port: planned.port,
                    card,
                    rumble: matches!(planned.target, Target::Rumble),
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        changes.sort_by_key(|change| (change.before, change.port));
        for pair in changes.windows(2) {
            if pair[0].before == pair[1].before && pair[0].port == pair[1].port {
                return Err(format!(
                    "--pak-change {}:{} is given twice; a port makes one change per request",
                    pair[0].before,
                    pair[0].port + 1
                ));
            }
        }
        Ok(changes)
    }

    /// Whether a Bio Sensor is mounted, which a declared start cannot name.
    pub fn has_bio_sensor(&self) -> bool {
        !self.bio_sensor.is_empty()
    }

    /// Whether the Snap Station is plugged into port 4.
    pub fn has_snap_station(&self) -> bool {
        self.snap_station
    }

    /// The directory for the Snap Station's photos.
    pub fn snap_station_out(&self) -> Option<&Path> {
        self.snap_station_out.as_deref()
    }

    /// The latest request a change names, to check against --fields.
    pub fn last_change(&self) -> Option<u32> {
        self.pak_change.iter().map(|change| change.before).max()
    }

    /// A scripted insertion can depend on an initially empty slot.
    pub fn auto_rumble(&self, declared: bool) -> bool {
        !self.no_pak && (declared || !self.pak_change.iter().any(|change| change.port == 0))
    }

    pub(super) fn changes_port(&self, port: usize) -> bool {
        self.pak_change.iter().any(|change| change.port == port)
    }

    /// Read boot accessories and verify recorded restart media.
    pub fn read(
        &self,
        start: Option<&pinch64_host::script::Start>,
    ) -> Result<(PortAccessories, Transfers), String> {
        let mut paks = [None, None, None, None];
        let mut transfers = Transfers::default();
        if self.rumble_pak {
            paks[0] = Some(Accessory::RumblePak);
        }
        for &port in &self.port_rumble_pak {
            let slot = &mut paks[usize::from(port - 1)];
            if slot.replace(Accessory::RumblePak).is_some() {
                return Err(format!("more than one Pak for port {port}"));
            }
        }
        for &(port, beats_per_minute) in &self.bio_sensor {
            let slot = &mut paks[port];
            if slot
                .replace(Accessory::BioSensor { beats_per_minute })
                .is_some()
            {
                return Err(format!("more than one Pak for port {}", port + 1));
            }
        }
        if self.snap_station {
            if paks[3].is_some() {
                return Err("more than one Pak for port 4: it holds the Snap Station".into());
            }
            if self.pak_change.iter().any(|change| change.port == 3) {
                return Err(
                    "--pak-change cannot change port 4, which holds the Snap Station".into(),
                );
            }
            paks[3] = Some(Accessory::SnapStation {
                step: 0,
                photos_shown: 0,
            });
        }
        for (port, rom) in &self.transfer_pak {
            if paks[*port].is_some() {
                return Err(format!("more than one Pak for port {}", port + 1));
            }
            if self.pak_change.iter().any(|change| change.port == *port) {
                return Err(format!(
                    "--pak-change cannot change port {}, which holds a Transfer Pak",
                    port + 1
                ));
            }
            let Some(rom) = rom else {
                transfers[*port] = Some(Pak::EmptyTransfer);
                paks[*port] = Some(Accessory::TransferPak(None));
                continue;
            };
            let (cartridge, identity) =
                self.game_boy(*port, rom, start.and_then(|s| s.accessory(*port)))?;
            transfers[*port] = Some(identity);
            let saved = self.game_boy_save_out.iter().any(|(at, _)| at == port);
            if saved && game_boy_save::file(&cartridge, Default::default(), 0).is_none() {
                return Err(format!(
                    "--game-boy-save-out {}: the Game Boy cartridge keeps no save",
                    port + 1
                ));
            }
            paks[*port] = Some(Accessory::TransferPak(Some(cartridge)));
        }
        for (option, list) in [
            ("--game-boy-save", &self.game_boy_save),
            ("--game-boy-save-out", &self.game_boy_save_out),
        ] {
            let mut seen = [false; 4];
            for (port, _) in list {
                if !self
                    .transfer_pak
                    .iter()
                    .any(|(mounted, rom)| mounted == port && rom.is_some())
                {
                    return Err(format!(
                        "{option} {} needs a Game Boy cartridge: --transfer-pak {}=GB_ROM",
                        port + 1,
                        port + 1
                    ));
                }
                if std::mem::replace(&mut seen[*port], true) {
                    return Err(format!("more than one {option} for port {}", port + 1));
                }
            }
        }
        for (port, path) in self.cards() {
            if paks[port].is_some() {
                return Err(format!("more than one Pak for port {}", port + 1));
            }
            paks[port] = Some(Accessory::ControllerPak(read_card(path)?));
        }
        let mut requested = [false; 4];
        for &(port, _) in &self.pak_out {
            if std::mem::replace(&mut requested[port], true) {
                return Err(format!("more than one --pak-out for port {}", port + 1));
            }
            if !matches!(paks[port], Some(Accessory::ControllerPak(_))) {
                return Err(format!(
                    "--pak-out requires a Controller Pak on port {}",
                    port + 1
                ));
            }
        }
        Ok((paks, transfers))
    }

    /// The Game Boy cartridge of `rom` for `port`, with its save if one is
    /// given, and the corresponding start declaration.
    fn game_boy(
        &self,
        port: usize,
        rom: &Path,
        declared: Option<&Pak>,
    ) -> Result<(GameBoyCartridge, Pak), String> {
        let bytes = crate::case::read_bounded(rom, GAME_BOY_ROM_LIMIT, "Game Boy ROM")
            .map_err(|e| e.to_string())?;
        let save = self
            .game_boy_save
            .iter()
            .find(|(at, _)| *at == port)
            .map(|(_, path)| {
                pinch64_host::save_file::check_external_path(path)?;
                crate::case::read_bounded(
                    path,
                    game_boy_save::MAX_SAVE_BYTES as u64,
                    "Game Boy save",
                )
                .map_err(|e| e.to_string())
            })
            .transpose()?;
        if let Some(pak @ Pak::TransferRestart { .. }) = declared {
            let cartridge = game_boy_save::mount_recorded(bytes.into(), save.as_deref(), pak)
                .map_err(|e| format!("Transfer Pak in port {}: {e}", port + 1))?;
            return Ok((cartridge, pak.clone()));
        }
        let cartridge = game_boy_save::mount(bytes.into(), save.as_deref()).map_err(|e| {
            format!(
                "cannot insert the Game Boy cartridge {} in port {}: {e}",
                rom.display(),
                port + 1
            )
        })?;
        let pak = Pak::Transfer {
            rom: lower_hex(cartridge.rom_sha256()),
            save: save.as_deref().map(sha256_hex),
        };
        Ok((cartridge, pak))
    }

    pub fn export(
        &self,
        session: &CartridgeSession,
        problems: &mut Vec<String>,
    ) -> [Option<bool>; 4] {
        let mut written = [None; 4];
        // Other emulators advance a timer by the wall time since the file
        // was written, so give the time of writing.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        for (port, path) in &self.game_boy_save_out {
            let result = session
                .game_boy_save_file(*port, now)
                .ok_or_else(|| "the Game Boy cartridge keeps no save".to_owned())
                .and_then(|bytes| {
                    pinch64_host::create_owned_state(path, &bytes).map_err(|e| e.to_string())
                });
            written[*port] = Some(result.is_ok());
            if let Err(error) = result {
                problems.push(format!(
                    "--game-boy-save-out {}={}: {error}",
                    port + 1,
                    path.display()
                ));
            }
        }
        for (port, path) in &self.pak_out {
            // `changes` refuses --pak-out for a port with a --pak-change, so
            // this card was mounted at boot and is still in the slot.
            let bytes = card(session, *port).expect("validated Controller Pak");
            let result = pinch64_host::create_owned_state(path, bytes);
            written[*port] = Some(result.is_ok());
            if let Err(error) = result {
                problems.push(format!(
                    "--pak-out {}={}: {error}",
                    port + 1,
                    path.display()
                ));
            }
        }
        written
    }
}

pub(crate) fn read_card(path: &Path) -> Result<Box<[u8; CONTROLLER_PAK_BYTES]>, String> {
    pinch64_host::save_file::check_external_path(path)?;
    let data = crate::case::read_bounded(path, CONTROLLER_PAK_BYTES as u64, "Controller Pak")
        .map_err(|e| e.to_string())?;
    data.into_boxed_slice()
        .try_into()
        .map_err(|_| format!("{}: expected a 32 KiB Controller Pak", path.display()))
}

impl Change {
    fn kind(&self) -> &'static str {
        match (&self.card, self.rumble) {
            (Some(_), _) => "controller",
            (None, true) => "rumble",
            (None, false) => "none",
        }
    }
}

fn outcome(error: pinch64_host::PakChangeError) -> &'static str {
    use pinch64_host::PakChangeError::*;
    match error {
        InvalidPort => "invalid_port",
        Unavailable => "unavailable",
        Busy => "busy",
        Occupied => "occupied",
        Empty => "empty",
        TransferPak => "transfer_pak",
    }
}

/// Apply the pending changes due before request `index`, in order. A port
/// makes at most one change per request. When a change is busy, it waits
/// for the next request and the port's later changes move back by the same
/// delay, keeping the requested spacing. After a refusal the port's later
/// changes are skipped. A card inserted into a port that held no card
/// becomes that port's initial card for the report.
pub fn apply(
    session: &mut CartridgeSession,
    changes: &mut [Change],
    index: u32,
    initial: &mut [Option<Pak>; 4],
) -> Vec<ChangeReport> {
    let mut acted = [false; 4];
    let mut reports = Vec::new();
    for at in 0..changes.len() {
        let change = &changes[at];
        if change.done || change.before > index || acted[change.port] {
            continue;
        }
        acted[change.port] = true;
        let port = change.port;
        let report = {
            let change = &mut changes[at];
            let (name, request) = match (&change.card, change.rumble) {
                (Some(card), _) => (
                    "controller",
                    pinch64_host::PakChange::InsertController(card),
                ),
                (None, true) => ("rumble", pinch64_host::PakChange::InsertRumble),
                (None, false) => ("none", pinch64_host::PakChange::Remove),
            };
            let inserted_sha256 = change.card.as_deref().map(|card| sha256_hex(card));
            let (outcome, removed_sha256) = match session.change_pak(change.port, request) {
                Ok(removed) => ("done", removed.map(|card| sha256_hex(&card[..]))),
                Err(pinch64_host::PakChangeError::Busy) => {
                    change.busy = true;
                    for later in changes[at..].iter_mut().filter(|c| c.port == port) {
                        later.before = later.before.saturating_add(1);
                    }
                    continue;
                }
                Err(error) => (outcome(error), None),
            };
            change.done = true;
            if outcome == "done" {
                change.made = Some(index);
            }
            if change.made.is_some()
                && let Some(sha256) = &inserted_sha256
                && !matches!(initial[change.port], Some(Pak::Controller(_)))
            {
                initial[change.port] = Some(Pak::Controller(sha256.clone()));
            }
            ChangeReport {
                planned: change.planned,
                request: index,
                port: change.port + 1,
                change: name,
                inserted_sha256,
                removed_sha256,
                outcome,
            }
        };
        let refused = report.outcome != "done";
        reports.push(report);
        if refused {
            for later in changes[at..]
                .iter_mut()
                .filter(|c| c.port == port && !c.done)
            {
                later.done = true;
                reports.push(ChangeReport {
                    planned: later.planned,
                    request: index,
                    port: port + 1,
                    change: later.kind(),
                    inserted_sha256: None,
                    removed_sha256: None,
                    outcome: "skipped",
                });
            }
        }
    }
    reports
}

impl Change {
    /// This change as a movie event before `request`.
    fn event(&self, request: u32) -> PakEvent {
        PakEvent {
            request,
            port: self.port as u8 + 1,
            slot: match (&self.card, self.rumble) {
                (Some(card), _) => PakSlot::Controller(sha256_hex(&card[..])),
                (None, true) => PakSlot::Rumble,
                (None, false) => PakSlot::Empty,
            },
        }
    }
}

/// The planned changes as movie events, in the order a movie lists them.
pub fn planned_events(changes: &[Change]) -> Vec<PakEvent> {
    let mut events: Vec<PakEvent> = changes
        .iter()
        .map(|change| change.event(change.planned))
        .collect();
    events.sort_by_key(|event| (event.request, event.port));
    events
}

/// The changes a run made, as movie events at the requests where they took
/// effect, or why the run has no complete record of them: a change that was
/// refused, skipped or never made.
pub fn made_events(changes: &[Change], reports: &[ChangeReport]) -> Result<Vec<PakEvent>, String> {
    if let Some(report) = reports.iter().find(|report| report.outcome != "done") {
        return Err(format!(
            "--pak-change {}:{}={} was not made (outcome {})",
            report.planned, report.port, report.change, report.outcome
        ));
    }
    let mut events = changes
        .iter()
        .map(|change| {
            change
                .made
                .map(|request| change.event(request))
                .ok_or_else(|| {
                    format!(
                        "--pak-change {}:{}={} was not made by the end",
                        change.planned,
                        change.port + 1,
                        change.kind()
                    )
                })
        })
        .collect::<Result<Vec<_>, String>>()?;
    events.sort_by_key(|event| (event.request, event.port));
    Ok(events)
}

/// Changes made at another request than planned. In a replay each change
/// is planned where the recording made it, so this marks a divergence.
pub fn moved(reports: &[ChangeReport]) -> impl Iterator<Item = String> + '_ {
    reports
        .iter()
        .filter(|report| report.outcome == "done" && report.request != report.planned)
        .map(|report| {
            format!(
                "--movie: --pak-change {}:{}={} took effect before request {}, not {}",
                report.planned, report.port, report.change, report.request, report.planned
            )
        })
}

/// Changes that never took effect, for the run's problems, after `ran`
/// requests.
pub fn pending(changes: &[Change], ran: u32) -> impl Iterator<Item = String> + '_ {
    changes
        .iter()
        .filter(|change| !change.done)
        .map(move |change| {
            let why = if change.busy {
                "still waiting for the guest's serial work when the run ended"
            } else if change.planned < ran {
                "moved past the end by an earlier change's wait for the guest's serial work"
            } else {
                "not reached before the run ended"
            };
            format!(
                "--pak-change {}:{}={}: {why}",
                change.planned,
                change.port + 1,
                change.kind()
            )
        })
}

pub(crate) fn card(session: &CartridgeSession, port: usize) -> Option<&[u8; CONTROLLER_PAK_BYTES]> {
    if port == 0 {
        session.controller_pak()
    } else {
        session.extra_controller_pak(port)
    }
}

pub(crate) fn motor(session: &CartridgeSession, port: usize) -> Option<bool> {
    if port == 0 {
        session.rumble()
    } else {
        session.extra_rumble(port)
    }
}

/// What each port holds at boot, as a declared start names it.
pub fn identities(session: &CartridgeSession, transfers: &Transfers) -> [Option<Pak>; 4] {
    std::array::from_fn(|port| {
        card(session, port)
            .map(|bytes| Pak::Controller(sha256_hex(bytes)))
            .or_else(|| motor(session, port).map(|_| Pak::Rumble))
            .or_else(|| transfers[port].clone())
    })
}

/// Requests, counted from 1, that ended with a port's guest motor on. A
/// pulse that starts and stops within one request is not seen.
#[derive(Clone, Copy, Default, serde::Serialize)]
pub struct MotorRequests {
    pub on_requests: u32,
    pub first_on: Option<u32>,
    pub last_on: Option<u32>,
}

#[derive(Default)]
pub struct MotorLog([MotorRequests; 4]);

impl MotorLog {
    /// Note the motor state of every Rumble Pak after `request`.
    pub fn sample(&mut self, session: &CartridgeSession, request: u32) {
        for (port, log) in self.0.iter_mut().enumerate() {
            if motor(session, port) == Some(true) {
                log.on_requests += 1;
                log.first_on.get_or_insert(request);
                log.last_on = Some(request);
            }
        }
    }
}

#[derive(serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Report {
    Controller {
        initial_sha256: String,
        final_sha256: String,
        changed: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        written: Option<bool>,
    },
    Rumble {
        motor_on: bool,
        #[serde(flatten)]
        requests: MotorRequests,
    },
    BioSensor {
        beats_per_minute: u16,
    },
    /// RAM digests leave out the clock, whose footer changes with time. An
    /// empty Transfer Pak has no ROM digest.
    TransferPak {
        #[serde(skip_serializing_if = "Option::is_none")]
        rom_sha256: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        initial_ram_sha256: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        final_ram_sha256: Option<String>,
        changed: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        written: Option<bool>,
    },
    SnapStation {
        step: u8,
        photos_shown: u32,
    },
}

/// The port's Transfer Pak, holding its cartridge if any.
fn transfer_pak(session: &CartridgeSession, port: usize) -> Option<Option<&GameBoyCartridge>> {
    if port == 0 {
        session.transfer_pak()
    } else {
        session.extra_transfer_pak(port)
    }
}

fn game_boy(session: &CartridgeSession, port: usize) -> Option<&GameBoyCartridge> {
    transfer_pak(session, port)?
}

/// The RAM digest of each port's Game Boy cartridge at boot.
pub fn game_boy_rams(session: &CartridgeSession) -> [Option<String>; 4] {
    std::array::from_fn(|port| game_boy(session, port)?.save().map(sha256_hex))
}

pub fn reports(
    session: &CartridgeSession,
    mut initial: [Option<Pak>; 4],
    initial_rams: [Option<String>; 4],
    written: [Option<bool>; 4],
    motors: &MotorLog,
) -> [Option<Report>; 4] {
    // Report what each slot holds at the end. Without changes that is
    // the accessory mounted at boot.
    std::array::from_fn(|port| {
        if let Some(slot) = transfer_pak(session, port) {
            let Some(cartridge) = slot else {
                return Some(Report::TransferPak {
                    rom_sha256: None,
                    initial_ram_sha256: None,
                    final_ram_sha256: None,
                    changed: false,
                    written: None,
                });
            };
            let final_ram_sha256 = cartridge.save().map(sha256_hex);
            return Some(Report::TransferPak {
                rom_sha256: Some(lower_hex(cartridge.rom_sha256())),
                changed: initial_rams[port] != final_ram_sha256,
                initial_ram_sha256: initial_rams[port].clone(),
                final_ram_sha256,
                written: written[port],
            });
        }
        if let Some(bytes) = card(session, port) {
            let final_sha256 = sha256_hex(bytes);
            let initial_sha256 = match initial[port].take() {
                Some(Pak::Controller(sha256)) => sha256,
                _ => unreachable!("a card in the slot was mounted or inserted"),
            };
            return Some(Report::Controller {
                written: written[port],
                changed: initial_sha256 != final_sha256,
                initial_sha256,
                final_sha256,
            });
        }
        if let Some(beats_per_minute) = session.machine().bio_sensor(port) {
            return Some(Report::BioSensor { beats_per_minute });
        }
        if let Some(station) = session.machine().snap_station(port) {
            return Some(Report::SnapStation {
                step: station.step,
                photos_shown: station.photos_shown,
            });
        }
        motor(session, port).map(|motor_on| Report::Rumble {
            motor_on,
            requests: motors.0[port],
        })
    })
}

/// Headless has no profile or writable card binding. Use only verified
/// port 1 rumble. A declared empty start must stay empty across updates.
pub(super) fn verified_rumble(
    digest: [u8; 32],
    start: Option<&pinch64_host::script::Start>,
) -> Option<Accessory> {
    from_recommendation(pinch64_host::AutoPak::for_cartridge(digest)[0], start)
}

fn from_recommendation(
    recommendation: pinch64_host::AutoPak,
    start: Option<&pinch64_host::script::Start>,
) -> Option<Accessory> {
    if start.is_some_and(|start| start.accessory(0) != Some(&Pak::Rumble)) {
        return None;
    }
    (recommendation == pinch64_host::AutoPak::OptionalRumble).then_some(Accessory::RumblePak)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_respects_the_recorded_slot_and_never_creates_media() {
        use pinch64_host::{AutoPak, script::Script};
        let rumble = |start| {
            matches!(
                from_recommendation(AutoPak::OptionalRumble, start),
                Some(Accessory::RumblePak)
            )
        };
        let empty = Script::parse("start boot\nend 1\n").unwrap();
        let recorded = Script::parse("start boot rumble\nend 1\n").unwrap();
        assert!(rumble(None));
        assert!(rumble(recorded.start()));
        assert!(!rumble(empty.start()));
        for choice in [
            AutoPak::Empty,
            AutoPak::ControllerSave,
            AutoPak::PossibleSave,
        ] {
            assert!(from_recommendation(choice, None).is_none());
        }
        assert!(verified_rumble([0; 32], None).is_none());
    }

    fn change(planned: u32, port: usize, made: Option<u32>, card: Option<u8>) -> Change {
        Change {
            planned,
            before: made.unwrap_or(planned),
            done: made.is_some(),
            busy: false,
            port,
            card: card.map(|byte| Box::new([byte; CONTROLLER_PAK_BYTES])),
            rumble: false,
            made,
        }
    }

    #[test]
    fn made_events_list_actual_requests_in_movie_order() {
        // Port 2 waited from request 0 until 3; port 1 changed on time at 3.
        let changes = [change(0, 1, Some(3), None), change(3, 0, Some(3), Some(7))];
        // SHA-256 of 32 KiB of 0x07, from Python hashlib.
        let card = "40f7dc455a85f953580d6f3c11cf3b90413e53c41a4dd111100ad02ebfa49d33".to_string();
        let made = made_events(&changes, &[]).unwrap();
        assert_eq!(
            made,
            [
                PakEvent {
                    request: 3,
                    port: 1,
                    slot: PakSlot::Controller(card),
                },
                PakEvent {
                    request: 3,
                    port: 2,
                    slot: PakSlot::Empty,
                },
            ]
        );
        // A replay plans each change where it was made, and matches.
        let replay = [change(3, 1, None, None), change(3, 0, None, Some(7))];
        assert_eq!(planned_events(&replay), made);
        // A change that was never made leaves no complete record.
        let unmade = [change(0, 1, None, None)];
        assert!(
            made_events(&unmade, &[])
                .unwrap_err()
                .contains("not made by the end")
        );
        let refused = ChangeReport {
            planned: 1,
            request: 1,
            port: 2,
            change: "none",
            inserted_sha256: None,
            removed_sha256: None,
            outcome: "empty",
        };
        assert!(
            made_events(&changes, &[refused])
                .unwrap_err()
                .contains("outcome empty")
        );
    }

    #[test]
    fn a_replayed_change_made_at_another_request_is_reported() {
        let report = |planned, request, outcome| ChangeReport {
            planned,
            request,
            port: 2,
            change: "rumble",
            inserted_sha256: None,
            removed_sha256: None,
            outcome,
        };
        let reports = [
            report(3, 4, "done"),
            report(5, 5, "done"),
            report(6, 7, "empty"),
        ];
        assert_eq!(
            moved(&reports).collect::<Vec<_>>(),
            ["--movie: --pak-change 3:2=rumble took effect before request 4, not 3"]
        );
    }
}
