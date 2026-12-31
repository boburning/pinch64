// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{CONTROLLER_PAK_BYTES, CartridgeImage, GameBoyCartridge, GuestTime};
use pinch64_host::cartridge_clock::{self, CLOCK_FILE_BYTES, WallClock};
use pinch64_host::game_boy_save::{self, CLOCK_FOOTER_BYTES};
use pinch64_host::save_migration::{self, Profile};
use pinch64_host::{
    Accessory, CartridgeSession, LaunchHardware, PakChange, PakChangeError, PakSpace, SaveHistory,
    SaveLock, WriteStateError, check_output_paths, create_owned_state,
};
use pinch64_sdl::gamepad::PORTS;
use pinch64_sdl::recent::{Transfer, Transfers};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant, SystemTime};

use crate::SaveChip;
use crate::player::{PakChoice, PakResult, Problem, StateResult};

pub(crate) use cheats::SaveHome;
pub use game_card::game_card_title;
pub(crate) mod cheats;
pub(crate) mod console;
mod game_card;
mod receipt;
pub(crate) mod together;

use cheats::Unfit;

/// A clock file's control and block 1, which only the guest changes. Its
/// time block and write time change with every second.
const CLOCK_STEADY_BYTES: usize = 16;

/// Unix seconds now, for a clock file's write time.
fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

const WHOLE: u32 = SaveHistory::WHOLE_REQUESTS;

/// A failed attempt can stage a whole primary file and then run out of
/// space on its recovery copy. Avoid repeating that before every audio batch.
const FULL_RETRY: Duration = Duration::from_secs(1);

/// Bytes at the end of a Game Boy clock footer that hold the Unix time of
/// the write, which changes with every write and is not progress.
const GAME_BOY_WRITE_TIME_BYTES: usize = 8;

/// Own the ordinary cartridge save, a cartridge clock's file, each
/// mounted Controller Pak and each Transfer Pak cartridge's save.
pub(crate) struct Progress {
    /// Only the effective launch choice can authorize a recorded alternative.
    pub(crate) auto_device: Option<(usize, PakChoice)>,
    image_path: PathBuf,
    game_card: Option<game_card::Binding>,
    profile: PathBuf,
    /// For a game with cheats, the ordinary profile. `profile` is then the
    /// game's folder under it (see [`cheats`]).
    origin: Option<PathBuf>,
    cartridge: Option<SaveFile>,
    /// For a cartridge with a Joybus clock, its file in the ares layout
    /// (`pinch64_host::cartridge_clock`). A conflict or write failure is
    /// reported (slot [`CLOCK_SLOT`]) and retried, but does not block the
    /// session: it risks only the clock's state since the last successful
    /// write, never cartridge or Pak progress.
    clock: Option<SaveFile>,
    /// The last clock write's failure (slot [`CLOCK_SLOT`], without the
    /// error itself), reported with every sync until a write succeeds.
    clock_failure: SyncFailure,
    controller_paks: [Option<MountedCard>; PORTS],
    /// A Transfer Pak's Game Boy cartridge that keeps a save, by port.
    game_boys: [Option<GameBoySave>; PORTS],
    /// Every inserted Game Boy ROM, which no save may replace.
    game_boy_roms: [Option<PathBuf>; PORTS],
}

/// A Game Boy cartridge's save in `gameboy/<ROM SHA-256>.sav`, in the
/// format of [`pinch64_host::game_boy_save`]. A RAM change is written at
/// the next sync. A change of the timer alone is written as the session
/// ends, as the desktop player does, and the footer's write time is never
/// compared. A cartridge with RAM and a timer but no file keeps no timer
/// until the guest first changes its RAM.
struct GameBoySave {
    digest: Arc<str>,
    ram: usize,
    clock: bool,
    /// The cartridge's file as Pinch64 would write it, at open and after
    /// each write. The file's own bytes stay in `file` for conflict
    /// checks: another emulator's file can differ only in form.
    baseline: Box<[u8]>,
    file: SaveFile,
}

impl GameBoySave {
    /// The file to write for the cartridge in `port`, if it holds
    /// progress the file does not: RAM during play, also the timer when
    /// `closing`. A cartridge without a file gets one at its first RAM
    /// change, unless a timer is all it keeps.
    fn pending(&self, session: &CartridgeSession, port: usize, closing: bool) -> Option<Vec<u8>> {
        let cartridge = transfer_pak(session, port).flatten()?;
        let ram_changed = cartridge.save().unwrap_or_default() != &self.baseline[..self.ram];
        let timer = closing && self.clock && (self.file.published || self.ram == 0);
        if !(self.file.retry_sync || ram_changed || timer) {
            return None;
        }
        let bytes = session.game_boy_save_file(port, unix_now())?;
        let steady = bytes.len()
            - if self.clock {
                GAME_BOY_WRITE_TIME_BYTES
            } else {
                0
            };
        (self.file.retry_sync || ram_changed || bytes[..steady] != self.baseline[..steady])
            .then_some(bytes)
    }
}

/// A Game Boy ROM read for a Transfer Pak, before its save is opened.
struct Inserted {
    /// The cartridge with blank RAM, to learn what its save holds.
    blank: GameBoyCartridge,
    rom: Arc<[u8]>,
    path: PathBuf,
    digest: Arc<str>,
}

struct MountedCard {
    index: usize,
    file: SaveFile,
}

struct SavePaths {
    data: PathBuf,
    lock: PathBuf,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ImportError {
    Invalid,
    Cartridge,
    Full,
    Storage,
    Unconfirmed(u8),
    /// The file's Controller Paks hold no saves.
    Empty,
}

/// Bind the decision to both files and any completion evidence. The
/// destination names the numbered slot or includes the normalized image
/// digest. No lock is held while the player decides.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Replacement {
    source: PathBuf,
    destination: PathBuf,
    selected_sha256: String,
    stored_sha256: Option<String>,
    incomplete: bool,
    receipt: Option<Box<receipt::Verified>>,
}

/// Display the exact two paths checked by the worker. Only the worker
/// retains the media comparison and can commit the reviewed replacement.
pub struct RecoveryPaths {
    pub source: PathBuf,
    pub destination: PathBuf,
}

impl Replacement {
    pub(crate) fn paths(&self) -> RecoveryPaths {
        RecoveryPaths {
            source: self.source.clone(),
            destination: self.destination.clone(),
        }
    }

    pub(crate) fn missing_card(&self) -> bool {
        self.stored_sha256.is_none()
    }

    pub(crate) fn incomplete(&self) -> bool {
        self.incomplete
    }

    fn confirm(self, expected: Option<&Self>) -> Result<(), RecoveryError> {
        match expected {
            None => Err(RecoveryError::Confirm(self)),
            Some(choice) if *choice != self => Err(RecoveryError::Changed),
            Some(_) => Ok(()),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum RecoveryError {
    Invalid,
    Confirm(Replacement),
    Changed,
    Occupied,
    InUse,
    Storage,
    Unconfirmed,
}

#[derive(Debug, Default)]
pub(crate) struct SyncFailure {
    // All masks use bit 0 for the cartridge, bits 1–4 for profile cards and
    // bit 5 for the clock, 6 for the game’s card, 7 for its binding and
    // 8–11 for the Game Boy cartridge in each controller's Transfer Pak.
    pub(crate) conflicts: u32,
    pub(crate) status: WriteStatus,
    write: Option<WriteStateError>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct WriteStatus {
    pub full: u32,
    pub unconfirmed: u32,
    pub other: u32,
}

impl WriteStatus {
    /// Add another failure's bits.
    pub(crate) fn merge(&mut self, other: Self) {
        self.full |= other.full;
        self.unconfirmed |= other.unconfirmed;
        self.other |= other.other;
    }

    /// Whether a Transfer Pak cartridge's save failed to write or was
    /// changed elsewhere, given the same failure's conflict mask.
    pub fn game_boy_failed(&self, conflicts: u32) -> bool {
        let mask = ((1 << PORTS) - 1) << GAME_BOY_SLOT;
        (self.full | self.unconfirmed | self.other | conflicts) & mask != 0
    }
}

#[derive(Debug)]
enum FileFailure {
    Conflict,
    /// A previous attempt ran out of space. No new write was attempted.
    WaitingForSpace,
    Write(WriteStateError),
}

impl FileFailure {
    fn retry_delay(&self) -> Option<Duration> {
        match self {
            Self::Write(WriteStateError::BeforeReplacement(error))
                if error.kind() == io::ErrorKind::StorageFull =>
            {
                Some(FULL_RETRY)
            }
            _ => None,
        }
    }
}

/// The failure masks' bit for a cartridge clock's file. A clock failure is
/// shown but does not block the session (see [`SyncFailure::blocks`]).
const CLOCK_SLOT: usize = 5;
const GAME_CARD_SLOT: usize = 6;
const OWNER_SLOT: usize = 7;
/// The first controller's Transfer Pak cartridge. Each port adds one.
const GAME_BOY_SLOT: usize = 8;

/// Identities in the published save masks. A numbered card keeps its
/// profile number even when it is moved to a different controller.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SaveMedium {
    Cartridge,
    Card(usize),
    Clock,
    GameCard,
    GameCardOwner,
    /// The save of the Game Boy cartridge in this controller's Transfer
    /// Pak, by one-based controller number.
    GameBoy(usize),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SaveFault {
    Conflict,
    Full,
    Unconfirmed,
    Write,
}

impl crate::Observation {
    /// Clock failures are reported alongside blocking work. Only
    /// `save_blocked` decides whether progress prevents ending the game.
    pub fn save_failures(&self) -> impl Iterator<Item = (SaveMedium, SaveFault)> + '_ {
        (0..GAME_BOY_SLOT + PORTS).filter_map(|slot| {
            let bit = 1 << slot;
            let fault = if self.conflicts & bit != 0 {
                SaveFault::Conflict
            } else if self.writes.full & bit != 0 {
                SaveFault::Full
            } else if self.writes.unconfirmed & bit != 0 {
                SaveFault::Unconfirmed
            } else if self.writes.other & bit != 0 {
                SaveFault::Write
            } else {
                return None;
            };
            let medium = match slot {
                0 => SaveMedium::Cartridge,
                CLOCK_SLOT => SaveMedium::Clock,
                GAME_CARD_SLOT => SaveMedium::GameCard,
                OWNER_SLOT => SaveMedium::GameCardOwner,
                GAME_BOY_SLOT.. => SaveMedium::GameBoy(slot - GAME_BOY_SLOT + 1),
                _ => SaveMedium::Card(slot),
            };
            Some((medium, fault))
        })
    }

    pub fn blocking_save_conflict(&self) -> bool {
        self.conflicts & !(1 << CLOCK_SLOT) != 0
    }

    /// Display the affected path locally. Never include it in diagnostics.
    pub fn save_path(&self, profile: &Path, medium: SaveMedium) -> PathBuf {
        let cheats;
        let profile = if self.cheats.is_none() {
            profile
        } else {
            cheats = cheats::folder(profile, self.save_digest);
            &cheats
        };
        let cartridge = || SavePaths::by_digest(profile, self.save_digest);
        match medium {
            SaveMedium::Cartridge => {
                SavePaths::for_chip(profile, self.save_digest, self.active_console.save).data
            }
            SaveMedium::Clock => cartridge().data.with_extension("rtc"),
            SaveMedium::Card(number) => SavePaths::numbered(profile, number).data,
            SaveMedium::GameCard => SavePaths::card_for_save(profile, cartridge()).data,
            SaveMedium::GameCardOwner => SavePaths::card_for_save(profile, cartridge())
                .data
                .with_extension("owner"),
            SaveMedium::GameBoy(controller) => self
                .game_boy_saves
                .get(controller.wrapping_sub(1))
                .and_then(Option::as_deref)
                .map_or_else(
                    || profile.join("gameboy"),
                    |digest| SavePaths::game_boy(profile, digest).data,
                ),
        }
    }
}

/// Outside the four shared slots. The displayed card number is the index plus one.
pub(crate) const GAME_CARD_INDEX: usize = PORTS;

impl SyncFailure {
    /// Whether cartridge or Controller Pak progress is unsaved, so ending or
    /// changing the session must wait. A clock file alone never blocks: it
    /// risks only the clock's state since its last successful write.
    pub(crate) fn blocks(&self) -> bool {
        // A deferred retry has a status bit but no new I/O error.
        (self.conflicts | self.status.full) & !(1 << CLOCK_SLOT) != 0 || self.write.is_some()
    }

    fn record(&mut self, slot: usize, error: FileFailure) {
        let bit = 1 << slot;
        match error {
            FileFailure::Conflict => self.conflicts |= bit,
            FileFailure::WaitingForSpace => self.status.full |= bit,
            FileFailure::Write(error) => {
                let mask = match &error {
                    WriteStateError::DirectorySync(_) => &mut self.status.unconfirmed,
                    WriteStateError::BeforeReplacement(error)
                        if error.kind() == io::ErrorKind::StorageFull =>
                    {
                        &mut self.status.full
                    }
                    WriteStateError::BeforeReplacement(_) => &mut self.status.other,
                };
                *mask |= bit;
                self.write.get_or_insert(error);
            }
        }
    }
}

impl From<io::Error> for FileFailure {
    fn from(error: io::Error) -> Self {
        Self::Write(error.into())
    }
}

struct SaveFile {
    path: PathBuf,
    // The clean guest baseline can also be a fresh, never-written medium.
    committed: Option<Box<[u8]>>,
    history: SaveHistory,
    published: bool,
    retry_sync: bool,
    /// Only for automatic retries after storage filled before replacement.
    retry_at: Option<Instant>,
    /// For how many requests the guest has left `committed` as it is.
    still: u32,
    // Unlinking the advisory-lock file could let two writers lock different inodes.
    _lock: SaveLock,
}

/// Prefer a missing card’s own slot when importing its retained bytes.
pub(crate) fn import_card(profile: &Path, source: &Path) -> Result<u8, ImportError> {
    if !source.is_absolute()
        || !fs::symlink_metadata(source).is_ok_and(|metadata| {
            metadata.is_file() && metadata.len() == CONTROLLER_PAK_BYTES as u64
        })
    {
        return Err(ImportError::Invalid);
    }
    let bytes = read_file(source, CONTROLLER_PAK_BYTES).map_err(|_| ImportError::Invalid)?;
    if bytes.len() != CONTROLLER_PAK_BYTES {
        return Err(ImportError::Invalid);
    }

    receipt::check_card(source, &bytes)?;
    install_card(profile, Some(source), &bytes)
}

/// Cards copied from another emulator's file, by its controller port.
pub type CopiedCards = [Option<u8>; PORTS];

/// Copy each Controller Pak with saves from a Mupen64Plus `.mpk` or a
/// combined `.srm` to a free slot, in port order. A blank card, or one
/// formatted with no notes, as Mupen64Plus creates all four, stays out.
/// The first failure stops the import, after the cards already copied.
pub(crate) fn import_foreign_cards(
    profile: &Path,
    source: &Path,
) -> (CopiedCards, Result<(), ImportError>) {
    let mut copied = [None; PORTS];
    let result = foreign_cards(source).and_then(|cards| {
        for (port, card) in cards {
            match install_card(profile, Some(source), &card) {
                Ok(number) => copied[port] = Some(number),
                Err(ImportError::Unconfirmed(number)) => {
                    copied[port] = Some(number);
                    return Err(ImportError::Unconfirmed(number));
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    });
    (copied, result)
}

/// A controller port and the card another emulator kept for it.
type PortCard = (usize, Box<[u8]>);

/// The cards with saves in another emulator's file, by port.
fn foreign_cards(source: &Path) -> Result<Vec<PortCard>, ImportError> {
    let profile = match source.extension().and_then(|e| e.to_str()) {
        Some(extension) if extension.eq_ignore_ascii_case("mpk") => Profile::Mupen64Plus,
        Some(extension) if extension.eq_ignore_ascii_case("srm") => Profile::Combined,
        _ => return Err(ImportError::Invalid),
    };
    if !source.is_absolute() || !fs::symlink_metadata(source).is_ok_and(|m| m.is_file()) {
        return Err(ImportError::Invalid);
    }
    let extension = source.extension().and_then(|e| e.to_str()).unwrap_or("");
    let bytes =
        read_file(source, save_migration::MAX_SOURCE_BYTES).map_err(|_| ImportError::Invalid)?;
    let file = save_migration::identify(profile, extension, bytes.len())
        .map_err(|_| ImportError::Invalid)?;
    let cards: Vec<_> = save_migration::controller_paks(file, &bytes)
        .into_iter()
        .enumerate()
        .filter(|(_, card)| match pinch64_host::pak_directory(card) {
            (PakSpace::Blank, _) => false,
            (PakSpace::Formatted { .. }, notes) => notes.iter().any(|note| note.blocks != 0),
            (PakSpace::Unknown, _) => true,
        })
        .map(|(port, card)| (port, Box::from(card.as_slice())))
        .collect();
    if cards.is_empty() {
        return Err(ImportError::Empty);
    }
    Ok(cards)
}

pub(crate) fn create_card(profile: &Path, serial: u64) -> Result<u8, ImportError> {
    let bytes = pinch64_host::new_controller_pak(serial);
    install_card(profile, None, bytes.as_slice())
}

// A lock can outlive a failed first open. A recovery directory, even
// an unreadable one, means we cannot assume this is a fresh slot.
fn has_history(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path.with_added_extension("previous")) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

// Publish only into an unused, locked slot. Even a zero-length file
// belongs to the player and must never be treated as available.
fn install_card(profile: &Path, source: Option<&Path>, bytes: &[u8]) -> Result<u8, ImportError> {
    let cards: [_; PORTS] = std::array::from_fn(|card| SavePaths::pak(profile, card));
    let profile_files: Vec<_> = cards
        .iter()
        .flat_map(|paths| {
            [
                ("Controller Pak", paths.data.as_path()),
                ("Controller Pak lock", paths.lock.as_path()),
            ]
        })
        .filter(|(_, path)| fs::metadata(path).is_ok_and(|metadata| metadata.is_file()))
        .collect();
    if let Some(source) = source {
        check_output_paths(&profile_files, &[("selected card", source)])
            .map_err(|_| ImportError::Invalid)?;
    }

    // An explicit recovery should work with the game's existing card
    // assignment even when a lower slot happens to be free. Only use
    // this hint for ordering. Check ownership again under the slot lock.
    // A foreign set can sit beside retained data. Its path still matters
    // for collision checks, but only a matching generation can reclaim a slot.
    let retained =
        source.filter(|path| *path == path.with_file_name(pinch64_host::previous_save_name(bytes)));
    let own_history = |paths: &SavePaths| {
        retained.and_then(Path::parent).is_some_and(|folder| {
            let history = paths.data.with_added_extension("previous");
            // Require positive identity. A conservative collision check
            // can fold distinct Windows directory names together.
            fs::symlink_metadata(&history).is_ok_and(|m| m.is_dir())
                && matches!(
                    (fs::canonicalize(folder), fs::canonicalize(&history)),
                    (Ok(selected), Ok(own)) if selected == own
                )
        })
    };
    let preferred = cards.iter().position(own_history);
    let other_slots = (0..PORTS).filter(|&index| Some(index) != preferred);
    let numbered = preferred
        .into_iter()
        .chain(other_slots)
        .map(|card| (card, &cards[card], None));
    let game = retained.and_then(|path| game_card::retained(profile, path));
    let dedicated = game
        .as_ref()
        .filter(|(paths, _)| own_history(paths))
        .map(|(paths, digest)| (GAME_CARD_INDEX, paths, Some(*digest)));
    for (card, paths, game_digest) in dedicated.into_iter().chain(numbered) {
        match fs::symlink_metadata(&paths.data) {
            Ok(_) => continue,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return Err(ImportError::Storage),
        }
        let mut other_files: Vec<_> = profile_files
            .iter()
            .copied()
            .filter(|(_, path)| *path != paths.lock.as_path())
            .collect();
        if let Some(selected) = source {
            other_files.push(("selected card", selected));
        }
        let owner = paths.data.with_extension("owner");
        let outputs = [
            ("Controller Pak lock", paths.lock.as_path()),
            ("game card binding", owner.as_path()),
        ];
        let count = if game_digest.is_some() { 2 } else { 1 };
        check_output_paths(&other_files, &outputs[..count]).map_err(|_| ImportError::Storage)?;
        let _lock = match paths.open_lock() {
            Ok(lock) => lock,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => continue,
            Err(_) => return Err(ImportError::Storage),
        };
        // Creating an unrelated card here would let the next game rotate
        // away the missing card's history. Allow explicit recovery from
        // this slot's own digest-checked file (validated by check_card).
        if let Some(digest) = game_digest {
            if !own_history(paths) || !game_card::can_recover(paths, digest, bytes) {
                continue;
            }
        } else if has_history(&paths.data).map_err(|_| ImportError::Storage)? && !own_history(paths)
        {
            continue;
        }
        #[cfg(unix)]
        sync_media_directory_entry(&paths.data).map_err(|_| ImportError::Storage)?;
        match create_owned_state(&paths.data, bytes) {
            Ok(()) => return Ok((card + 1) as u8),
            Err(WriteStateError::BeforeReplacement(error))
                if error.kind() == io::ErrorKind::AlreadyExists
                    && fs::symlink_metadata(&paths.data).is_ok() => {}
            Err(WriteStateError::DirectorySync(_)) => {
                return Err(ImportError::Unconfirmed((card + 1) as u8));
            }
            Err(WriteStateError::BeforeReplacement(_)) => return Err(ImportError::Storage),
        }
    }
    Err(ImportError::Full)
}

/// Validate the copy before creating any profile files. Repeat under the
/// writer locks for an occupied destination, including on confirmation.
fn read_recovery(
    profile: &Path,
    game: &Path,
    image: &CartridgeImage,
    paths: &SavePaths,
    source: &Path,
    capacity: usize,
) -> Result<(Vec<u8>, Option<receipt::Verified>), RecoveryError> {
    if !source.is_absolute() || !fs::symlink_metadata(source).is_ok_and(|m| m.is_file()) {
        return Err(RecoveryError::Invalid);
    }
    let migrated = foreign_profile(source)
        .map(|profile| read_foreign(source, profile, image))
        .transpose()?;
    if migrated.is_none() && fs::metadata(source).map_or(true, |m| m.len() != capacity as u64) {
        return Err(RecoveryError::Invalid);
    }

    // An export identifies the game by filename and needs a receipt. A
    // retained generation identifies it by the enclosing directory instead.
    // Another emulator's save names neither and is converted for the board.
    let bytes = match &migrated {
        Some(bytes) => bytes.clone(),
        None => read_file(source, capacity).map_err(|_| RecoveryError::Invalid)?,
    };
    if bytes.len() != capacity {
        return Err(RecoveryError::Invalid);
    }
    let receipt = if migrated.is_some() {
        None
    } else if source.file_name() == paths.data.file_name() {
        Some(receipt::verify(source, &bytes).ok_or(RecoveryError::Invalid)?)
    } else {
        let directory = source.parent().ok_or(RecoveryError::Invalid)?;
        if directory.file_name() != paths.data.with_added_extension("previous").file_name()
            || !fs::symlink_metadata(directory).is_ok_and(|metadata| metadata.is_dir())
            || source != source.with_file_name(pinch64_host::previous_save_name(&bytes))
        {
            return Err(RecoveryError::Invalid);
        }
        None
    };

    let cards: [_; PORTS] = std::array::from_fn(|card| SavePaths::pak(profile, card));
    let game_card = SavePaths::game_card(profile, image);
    let binding = game_card.data.with_extension("owner");
    let clock = SavePaths::clock(profile, image);
    let mut protected = vec![
        ("cartridge image", game),
        ("game card binding", binding.as_path()),
    ];
    for media in cards.iter().chain([&game_card, &clock]) {
        protected.push(("other progress", &media.data));
        protected.push(("other progress lock", &media.lock));
    }
    let outputs = [
        ("cartridge save lock", paths.lock.as_path()),
        ("cartridge save", paths.data.as_path()),
    ];
    check_output_paths(&protected, &outputs).map_err(|_| RecoveryError::Storage)?;
    protected.extend(outputs);
    let mut recovery_files = vec![("recovery save", source)];
    if let Some(receipt) = &receipt {
        recovery_files.push(("completion receipt", receipt.path.as_path()));
    }
    check_output_paths(&protected, &recovery_files).map_err(|_| RecoveryError::Invalid)?;
    Ok((bytes, receipt))
}

/// The profile of another emulator's cartridge save, from its extension.
/// The player picks such a file as a save from Mupen64Plus, Project64 or
/// RetroArch. `.mpk` holds only Controller Paks and is a card import, not
/// a save.
pub fn foreign_profile(source: &Path) -> Option<Profile> {
    let extension = source.extension()?.to_str()?.to_ascii_lowercase();
    match extension.as_str() {
        "eep" | "sra" | "fla" => Some(Profile::Mupen64Plus),
        "srm" => Some(Profile::Combined),
        _ => None,
    }
}

/// Convert another emulator's save for the image's board, or refuse it.
fn read_foreign(
    source: &Path,
    profile: Profile,
    image: &CartridgeImage,
) -> Result<Vec<u8>, RecoveryError> {
    let extension = source.extension().and_then(|e| e.to_str()).unwrap_or("");
    let bytes =
        read_file(source, save_migration::MAX_SOURCE_BYTES).map_err(|_| RecoveryError::Invalid)?;
    let board = image.save_board();
    let convert = |profile| {
        let file = save_migration::identify(profile, extension, bytes.len()).ok()?;
        save_migration::cartridge_save(file, &bytes, board.as_ref()).ok()
    };
    // Project64 writes the same layouts, but only as far as the game wrote,
    // so a file Mupen64Plus can't place may be a Project64 file that ended
    // early, even at a length Mupen64Plus also writes.
    convert(profile)
        .or_else(|| (profile == Profile::Mupen64Plus).then(|| convert(Profile::Project64))?)
        .ok_or(RecoveryError::Invalid)
}

fn recovery_lock_error(error: io::Error) -> RecoveryError {
    if error.kind() == io::ErrorKind::WouldBlock {
        RecoveryError::InUse
    } else {
        RecoveryError::Storage
    }
}

fn recovery_destination(
    path: &Path,
    sizes: std::ops::RangeInclusive<usize>,
    confirming: bool,
) -> Result<Option<usize>, RecoveryError> {
    match fs::symlink_metadata(path) {
        Ok(meta)
            if meta.is_file() && usize::try_from(meta.len()).is_ok_and(|n| sizes.contains(&n)) =>
        {
            Ok(Some(meta.len() as usize))
        }
        Ok(_) if confirming => Err(RecoveryError::Changed),
        Ok(_) => Err(RecoveryError::Occupied),
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(RecoveryError::Storage),
        Err(_) if confirming => Err(RecoveryError::Changed),
        Err(_) => Ok(None),
    }
}

fn recovery_write_error(error: WriteStateError) -> RecoveryError {
    match error {
        WriteStateError::DirectorySync(_) => RecoveryError::Unconfirmed,
        WriteStateError::BeforeReplacement(error) => recovery_lock_error(error),
    }
}

/// Read both generations under the same locks as SaveFile::sync, including
/// exclusion of local SDL desktop writers. Never create a missing destination.
fn replace_occupied(
    paths: &SavePaths,
    source: &Path,
    capacity: usize,
    confirmed: Option<&Replacement>,
    select: impl FnOnce(&[u8]) -> Result<(Vec<u8>, Option<receipt::Verified>), RecoveryError>,
) -> Result<(), RecoveryError> {
    let _lock = paths.open_lock().map_err(recovery_lock_error)?;
    #[cfg(any(target_os = "linux", windows))]
    let _publication = pinch64_host::lock_save_target(&paths.data).map_err(recovery_lock_error)?;
    recovery_destination(&paths.data, capacity..=capacity, true)?;
    let stored = read_file(&paths.data, capacity).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::InvalidData => RecoveryError::Changed,
        _ => RecoveryError::Storage,
    })?;
    if stored.len() != capacity {
        return Err(RecoveryError::Changed);
    }
    let (bytes, receipt) = select(&stored)?;
    let choice = Replacement {
        source: fs::canonicalize(source).map_err(|_| RecoveryError::Invalid)?,
        destination: fs::canonicalize(&paths.data).map_err(|_| RecoveryError::Changed)?,
        selected_sha256: pinch64_host::sha256_hex(&bytes),
        stored_sha256: Some(pinch64_host::sha256_hex(&stored)),
        incomplete: stored.len() < bytes.len(),
        receipt: receipt.map(Box::new),
    };
    choice.confirm(confirmed)?;
    // The selected file may itself be the oldest retained generation.
    SaveHistory::for_mounted_media(&paths.data, &bytes)
        .write(&paths.data, &bytes, Some(&stored))
        .map_err(recovery_write_error)
}

/// Recover the selected game's cartridge save from a completed copy or retained generation.
pub(crate) fn recover_cartridge(
    profile: &Path,
    game: &Path,
    image: &CartridgeImage,
    source: &Path,
    confirmed: Option<&Replacement>,
) -> Result<(), RecoveryError> {
    let capacity = image.save_capacity().ok_or(RecoveryError::Invalid)?;
    let paths = SavePaths::cartridge(profile, image);
    let stored_size = recovery_destination(&paths.data, 0..=capacity, confirmed.is_some())?;
    let read = || {
        let (bytes, receipt) = read_recovery(profile, game, image, &paths, source, capacity)?;
        // A legacy export marker cannot identify the selected bytes.
        // Keep refusing it for an incomplete destination, including if
        // it replaced a digest receipt while confirmation was open.
        if stored_size.is_some_and(|size| size < capacity)
            && receipt.as_ref().is_some_and(|r| !r.binds_content())
        {
            return Err(if confirmed.is_some() {
                RecoveryError::Changed
            } else {
                RecoveryError::Occupied
            });
        }
        Ok((bytes, receipt))
    };
    let (bytes, _) = read()?;
    if let Some(size) = stored_size {
        return replace_occupied(&paths, source, size, confirmed, |_| read());
    }

    let _lock = paths.open_lock().map_err(recovery_lock_error)?;
    #[cfg(unix)]
    sync_media_directory_entry(&paths.data).map_err(|_| RecoveryError::Storage)?;
    match create_owned_state(&paths.data, &bytes) {
        Err(WriteStateError::BeforeReplacement(error))
            if error.kind() == io::ErrorKind::AlreadyExists
                && fs::symlink_metadata(&paths.data).is_ok() =>
        {
            Err(RecoveryError::Occupied)
        }
        result => result.map_err(recovery_write_error),
    }
}

/// Restore the exact card named by local history or a verified export,
/// whether the active file is present or missing.
/// Importing a copy into a free slot is an independent action.
pub(crate) fn recover_card(
    profile: &Path,
    source: &Path,
    confirmed: Option<&Replacement>,
) -> Result<(), RecoveryError> {
    let folder = source.parent().ok_or(RecoveryError::Invalid)?;
    let numbered: [_; PORTS] = std::array::from_fn(|card| SavePaths::pak(profile, card));
    let folder_name = folder
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or(RecoveryError::Invalid)?;
    let exported = folder_name.starts_with("Pinch64-copy-");
    let name = if exported {
        source.file_name().and_then(|n| n.to_str())
    } else {
        folder_name.strip_suffix(".previous")
    }
    .ok_or(RecoveryError::Invalid)?;
    let stem = name.strip_suffix(".mpk").ok_or(RecoveryError::Invalid)?;
    let dedicated = game_card::named(profile, stem);
    let (paths, digest) = if let Some((paths, digest)) = &dedicated {
        (paths, Some(*digest))
    } else {
        let paths = numbered
            .iter()
            .find(|paths| paths.data.file_name().and_then(|n| n.to_str()) == Some(name))
            .ok_or(RecoveryError::Invalid)?;
        (paths, None)
    };

    let history = paths.data.with_added_extension("previous");
    let owner = paths.data.with_extension("owner");
    let mut protected = Vec::new();
    for card in numbered.iter().filter(|card| card.data != paths.data) {
        protected.push(("other card", card.data.as_path()));
        protected.push(("other card lock", card.lock.as_path()));
    }
    let mut files = vec![
        ("selected generation", source),
        ("card", paths.data.as_path()),
        ("card lock", paths.lock.as_path()),
    ];
    if digest.is_some() {
        files.push(("game card binding", &owner));
    }
    let check_paths = || {
        // History belongs to this profile. Exports can be on a different
        // drive and need a receipt binding the selected name and contents.
        if !source.is_absolute()
            || !fs::symlink_metadata(folder).is_ok_and(|m| m.is_dir())
            || (!exported
                && (!fs::symlink_metadata(&history).is_ok_and(|m| m.is_dir())
                    || fs::canonicalize(folder).map_err(|_| RecoveryError::Invalid)?
                        != fs::canonicalize(&history).map_err(|_| RecoveryError::Invalid)?))
            || !fs::symlink_metadata(source)
                .is_ok_and(|m| m.is_file() && m.len() == CONTROLLER_PAK_BYTES as u64)
        {
            return Err(RecoveryError::Invalid);
        }
        check_output_paths(&protected, &files).map_err(|_| RecoveryError::Invalid)
    };
    check_paths()?;
    // Only numbered cards may displace an incomplete file.
    let minimum = if digest.is_none() {
        0
    } else {
        CONTROLLER_PAK_BYTES
    };
    let stored_size = recovery_destination(&paths.data, minimum..=CONTROLLER_PAK_BYTES, false)
        .map_err(|error| match error {
            RecoveryError::Occupied if confirmed.is_some() => RecoveryError::Changed,
            other => other,
        })?;
    if confirmed.is_some_and(|choice| choice.missing_card() == stored_size.is_some()) {
        return Err(RecoveryError::Changed);
    }
    let select = |stored: Option<&[u8]>| {
        check_paths()?;
        let selected =
            read_file(source, CONTROLLER_PAK_BYTES).map_err(|_| RecoveryError::Invalid)?;
        if selected.len() != CONTROLLER_PAK_BYTES {
            return Err(RecoveryError::Invalid);
        }
        let receipt = if exported {
            let verified =
                receipt::verify_replacement(source, &selected).ok_or(RecoveryError::Invalid)?;
            let mut with_receipt = files.clone();
            with_receipt.push(("completion receipt", verified.path.as_path()));
            check_output_paths(&protected, &with_receipt).map_err(|_| RecoveryError::Invalid)?;
            Some(verified)
        } else {
            if source != source.with_file_name(pinch64_host::previous_save_name(&selected)) {
                return Err(RecoveryError::Invalid);
            }
            None
        };
        // The game digest and the selected card's ID determine the exact
        // .owner bytes. A listed game's stored card must match them too, and
        // may hold an interrupted note. Any other game's can hold anything.
        if let Some(digest) = digest
            && (stored.is_some_and(|bytes| !game_card::can_displace(paths, digest, bytes))
                || !game_card::can_recover(paths, digest, &selected))
        {
            return Err(RecoveryError::Invalid);
        }
        Ok((selected, receipt))
    };
    if let Some(size) = stored_size {
        return replace_occupied(paths, source, size, confirmed, |stored| {
            select(Some(stored))
        });
    }

    // Never choose another slot. Bind absence to the actual profile directory
    // and use no-clobber publication even after the player confirms.
    let _lock = paths.open_lock().map_err(recovery_lock_error)?;
    if recovery_destination(&paths.data, minimum..=CONTROLLER_PAK_BYTES, false)?.is_some() {
        return Err(RecoveryError::Changed);
    }
    let (bytes, receipt) = select(None)?;
    let directory = fs::canonicalize(paths.data.parent().unwrap()).map_err(recovery_lock_error)?;
    Replacement {
        source: fs::canonicalize(source).map_err(|_| RecoveryError::Invalid)?,
        destination: directory.join(name),
        selected_sha256: pinch64_host::sha256_hex(&bytes),
        stored_sha256: None,
        incomplete: false,
        receipt: receipt.map(Box::new),
    }
    .confirm(confirmed)?;
    #[cfg(unix)]
    sync_media_directory_entry(&paths.data).map_err(|_| RecoveryError::Storage)?;
    // create_owned_state takes the publication lock itself.
    match create_owned_state(&paths.data, &bytes) {
        Err(WriteStateError::BeforeReplacement(error))
            if error.kind() == io::ErrorKind::AlreadyExists =>
        {
            Err(RecoveryError::Changed)
        }
        result => result.map_err(recovery_write_error),
    }
}

// Copies and exports must start in a new directory. Keep private
// permissions on Unix and inherit the parent's ACL on Windows.
fn create_export_folder(folder: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(folder)
    }
    #[cfg(not(unix))]
    fs::create_dir(folder)
}

/// Copy these into a new folder in `parent`, named `name` and the first free
/// number, which it returns, under their file names in the profile. The
/// cartridge's comes first.
fn write_copy(parent: &Path, name: &str, media: &[(&Path, &[u8])]) -> io::Result<u32> {
    if media.is_empty() || !parent.is_absolute() {
        return Err(io::Error::other("no media or local destination"));
    }

    for number in 1..=9999 {
        let folder = parent.join(format!("{name}-{number}"));
        match create_export_folder(&folder) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            result => result?,
        }
        // Never reuse an incomplete copy. The receipt is created only
        // after every file has been flushed, including the last card.
        for (path, bytes) in media {
            let name = path.file_name().expect("profile media name");
            let mut output = File::create_new(folder.join(name))?;
            output.write_all(bytes)?;
            output.sync_all()?;
        }
        // The caller may release the only live copy on success. Verify
        // all files together before publishing the completion receipt.
        for (path, bytes) in media {
            let copy = folder.join(path.file_name().expect("profile media name"));
            if !fs::symlink_metadata(&copy)?.is_file() || read_file(&copy, bytes.len())? != *bytes {
                return Err(io::Error::other("save copy did not verify"));
            }
        }
        #[cfg(unix)]
        File::open(&folder)?.sync_all()?;
        receipt::publish(&folder, media.iter().copied())?;
        #[cfg(unix)]
        {
            File::open(&folder)?.sync_all()?;
            File::open(parent)?.sync_all()?;
        }
        return Ok(number);
    }
    Err(io::Error::other("choose another folder for copies"))
}

pub(crate) fn read_game_boy(
    rom_path: &Path,
    expected: Option<&[u8; 32]>,
    cancel: &AtomicBool,
) -> Result<Arc<[u8]>, Problem> {
    let rom: Arc<[u8]> = pinch64_host::content::open_game_boy(rom_path, cancel)
        .map_err(|error| {
            report_error!("read Game Boy cartridge: {error}");
            if expected.is_some() {
                Problem::MissingGameBoy
            } else {
                Problem::ReadGameBoy
            }
        })?
        .into();
    // Check the bytes actually mounted, before choosing or locking any save.
    if let Some(expected) = expected {
        use sha2::{Digest, Sha256};
        if <[u8; 32]>::from(Sha256::digest(&rom)) != *expected {
            return Err(Problem::ChangedGameBoy);
        }
    }
    Ok(rom)
}

pub(crate) struct GameBoyInputs<'a> {
    pub paths: &'a [Option<PathBuf>; PORTS],
    pub remembered: Option<&'a Transfers>,
}

impl<'a> From<&'a [Option<PathBuf>; PORTS]> for GameBoyInputs<'a> {
    fn from(paths: &'a [Option<PathBuf>; PORTS]) -> Self {
        Self {
            paths,
            remembered: None,
        }
    }
}

impl Progress {
    /// One-based card and controller numbers for the first duplicate.
    pub(crate) fn card_conflict(
        paks: [PakChoice; PORTS],
        assigned: [Option<usize>; PORTS],
    ) -> Option<[u8; 3]> {
        let mut owners = [None; PORTS];
        for (port, pak) in paks.iter().enumerate() {
            if *pak == PakChoice::Controller {
                let card = assigned[port].unwrap_or(port);
                let number = port as u8 + 1;
                if let Some(first) = owners[card].replace(number) {
                    return Some([card as u8 + 1, first, number]);
                }
            }
        }
        None
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "each port's accessory, card and Game Boy ROM come from the launch plan"
    )]
    pub(crate) fn boot<'a, 'b>(
        image: CartridgeImage,
        cartridge: &Path,
        home: impl Into<SaveHome<'a>>,
        hardware: LaunchHardware,
        paks: [PakChoice; PORTS],
        assigned: [Option<usize>; PORTS],
        card_serial: u64,
        game_boys: impl Into<GameBoyInputs<'b>>,
    ) -> Result<(CartridgeSession, Self), Problem> {
        let home = home.into();
        let profile = home.folder;
        let capacity = image.save_capacity();
        let paths = SavePaths::cartridge(profile, &image);
        // A board correction can leave progress for these exact bytes without
        // a device to mount it on. Never start a separate history on the Paks.
        let save_paths = if capacity.is_some() {
            Some(paths)
        } else {
            if let Some(origin) = home.origin
                && fs::symlink_metadata(SavePaths::cartridge(origin, &image).data).is_ok()
            {
                return Err(Problem::CheatCopy);
            }
            match fs::symlink_metadata(&paths.data) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                Ok(metadata) if metadata.is_file() => {
                    Self::check_paths(cartridge, Some(&paths), None, &Default::default(), &[])?;
                    return Err(Problem::UnmatchedSave);
                }
                _ => return Err(Problem::ReadSave),
            }
        };
        let image_path = cartridge.to_owned();
        let clock_paths = image
            .has_joybus_clock()
            .then(|| SavePaths::clock(profile, &image));
        // Resolve all owners before opening a save or taking a lock.
        // A title assignment can collide with a same-number Home card.
        if Self::card_conflict(paks, assigned).is_some() {
            return Err(Problem::CardConflict);
        }
        let mut pak_paths: [Option<SavePaths>; PORTS] = Default::default();
        for (port, choice) in paks.iter().enumerate() {
            if *choice == PakChoice::Controller {
                let card = assigned[port].unwrap_or(port);
                pak_paths[port] = Some(SavePaths::pak(profile, card));
            } else if *choice == PakChoice::GameCard {
                // The current verified save recommendation is on port one.
                if port != 0 {
                    return Err(Problem::GameCardUnavailable);
                }
                pak_paths[port] = Some(SavePaths::game_card(profile, &image));
            }
        }
        // A Transfer Pak's cartridge, `None` for an empty Pak, and the
        // paths of its save when it keeps one.
        let mut transfer: [Option<Option<Inserted>>; PORTS] = Default::default();
        let inputs = game_boys.into();
        for (port, rom_path) in inputs.paths.iter().enumerate() {
            if paks[port] != PakChoice::Transfer {
                continue;
            }
            let Some(rom_path) = rom_path else {
                transfer[port] = Some(None);
                continue;
            };
            // A raw dump, or a ZIP holding one Game Boy ROM. Nothing cancels
            // this read; the ROM and archive limits and the read deadline
            // bound it once the regular file is open.
            let expected = inputs.remembered.and_then(|ports| match &ports[port] {
                Some(Transfer::Cartridge { path, digest, .. }) if path == rom_path => Some(digest),
                _ => None,
            });
            let rom = read_game_boy(rom_path, expected, &AtomicBool::new(false))?;
            let digest: Arc<str> = pinch64_host::sha256_hex(&rom).into();
            // One cartridge cannot be in two Paks, and one save file must
            // have one writer.
            if transfer
                .iter()
                .flatten()
                .flatten()
                .any(|inserted| inserted.digest == digest)
            {
                return Err(Problem::GameBoyInUse);
            }
            let blank = game_boy_save::mount(rom.clone(), None).map_err(|error| {
                report_error!("insert Game Boy cartridge: {error}");
                Problem::ReadGameBoy
            })?;
            transfer[port] = Some(Some(Inserted {
                blank,
                rom,
                path: rom_path.clone(),
                digest,
            }));
        }
        let game_boy_paths = transfer.each_ref().map(|inserted| {
            inserted
                .as_ref()
                .and_then(Option::as_ref)
                .filter(|inserted| {
                    game_boy_save::file(&inserted.blank, GuestTime::default(), 0).is_some()
                })
                .map(|inserted| SavePaths::game_boy(profile, &inserted.digest))
        });
        let game_boy_files: Vec<_> = transfer
            .iter()
            .zip(&game_boy_paths)
            .filter_map(|(inserted, paths)| {
                let inserted = inserted.as_ref()?.as_ref()?;
                Some((inserted.path.as_path(), paths.as_ref()))
            })
            .collect();
        Self::check_paths(
            cartridge,
            save_paths.as_ref(),
            clock_paths.as_ref(),
            &pak_paths,
            &game_boy_files,
        )?;
        for paths in save_paths.iter().chain(&clock_paths) {
            paths
                .validate()
                .map_err(|error| open_problem(error, Problem::ReadSave, Problem::GameInUse))?;
        }
        for (choice, paths) in paks.iter().zip(&pak_paths) {
            if let Some(paths) = paths {
                paths.validate().map_err(|error| {
                    if *choice == PakChoice::GameCard {
                        Problem::GameCardUnavailable
                    } else {
                        controller_pak_open_problem(error)
                    }
                })?;
            }
        }
        // Point to the folder that holds this session's file.
        let own = |problem| match problem {
            Problem::ReadGameBoy if home.origin.is_some() => Problem::CheatSaves,
            problem => problem,
        };
        for paths in game_boy_paths.iter().flatten() {
            paths
                .validate()
                .map_err(|error| own(game_boy_open_problem(error)))?;
        }
        // Copy what this session mounts, before anything here can start a
        // blank file in its place.
        if let Some((paths, capacity)) = save_paths.as_ref().zip(capacity) {
            let in_use = Problem::GameInUse;
            home.seed(paths, capacity, Unfit::Refuse, in_use, |_, bytes| {
                bytes.len() == capacity
            })?;
        }
        if let Some(paths) = &clock_paths {
            let length = CLOCK_FILE_BYTES;
            let in_use = Problem::GameInUse;
            home.seed(paths, length, Unfit::Skip, in_use, |_, bytes| {
                bytes.len() == length
            })?;
        }
        for (choice, paths) in paks.iter().zip(&pak_paths) {
            match paths {
                Some(paths) if *choice == PakChoice::GameCard => {
                    game_card::seed(&home, paths, image.sha256())?;
                }
                Some(paths) => home.seed_card(paths)?,
                None => {}
            }
        }
        for (inserted, paths) in transfer.iter().zip(&game_boy_paths) {
            if let (Some(Some(inserted)), Some(paths)) = (inserted, paths) {
                let longest = game_boy_save::ram_len(&inserted.blank) + CLOCK_FOOTER_BYTES;
                let in_use = Problem::GameBoyInUse;
                home.seed(paths, longest, Unfit::Refuse, in_use, |_, bytes| {
                    game_boy_save::mount(inserted.rom.clone(), Some(bytes)).is_ok()
                })?;
            }
        }

        let mut cartridge = save_paths
            .zip(capacity)
            .map(|(paths, capacity)| SaveFile::open_cartridge(paths, capacity))
            .transpose()?;
        let clock = clock_paths
            .map(|paths| {
                SaveFile::open(paths, CLOCK_FILE_BYTES)
                    .map_err(|error| open_problem(error, Problem::ReadSave, Problem::GameInUse))
            })
            .transpose()?
            .filter(|file| {
                // Leave a file of another length untouched: the clock then
                // starts at local time, unsaved.
                let fits = file
                    .committed
                    .as_ref()
                    .is_none_or(|bytes| bytes.len() == CLOCK_FILE_BYTES);
                if !fits {
                    report_error!(
                        "cartridge clock {} is not {CLOCK_FILE_BYTES} bytes; it is not used or written",
                        file.path.display()
                    );
                }
                fits
            });
        let mut controller_paks: [_; PORTS] = Default::default();
        let mut game_card = None;
        let mut accessories: [_; PORTS] = Default::default();
        for (port, (pak, paths)) in paks.into_iter().zip(pak_paths).enumerate() {
            if let Some(paths) = paths {
                let (index, file) = if pak == PakChoice::GameCard {
                    let roms: Vec<_> = transfer
                        .iter()
                        .flatten()
                        .flatten()
                        .map(|inserted| inserted.path.as_path())
                        .collect();
                    let (file, identity) = game_card::open(
                        paths,
                        profile,
                        &image_path,
                        &roms,
                        image.sha256(),
                        Some(card_serial),
                    )?;
                    game_card = Some(identity);
                    (GAME_CARD_INDEX, file)
                } else {
                    (assigned[port].unwrap_or(port), SaveFile::open_card(paths)?)
                };
                let bytes = match file.committed.clone() {
                    Some(bytes) => bytes.try_into().map_err(|_| Problem::ReadControllerPak)?,
                    None if assigned[port].is_some() => return Err(Problem::MissingCard),
                    None => Box::new([0; CONTROLLER_PAK_BYTES]),
                };
                controller_paks[port] = Some(MountedCard { index, file });
                accessories[port] = Some(Accessory::ControllerPak(bytes));
            } else if pak == PakChoice::Rumble {
                accessories[port] = Some(Accessory::RumblePak);
            }
        }
        let game_boy_roms = transfer.each_ref().map(|inserted| {
            inserted
                .as_ref()
                .and_then(Option::as_ref)
                .map(|inserted| inserted.path.clone())
        });
        let mut game_boys: [Option<GameBoySave>; PORTS] = Default::default();
        for (port, (inserted, paths)) in transfer.into_iter().zip(game_boy_paths).enumerate() {
            let Some(inserted) = inserted else {
                continue;
            };
            let Some(Inserted {
                blank, rom, digest, ..
            }) = inserted
            else {
                accessories[port] = Some(Accessory::TransferPak(None));
                continue;
            };
            let Some(paths) = paths else {
                accessories[port] = Some(Accessory::TransferPak(Some(blank)));
                continue;
            };
            let ram = game_boy_save::ram_len(&blank);
            let clock = blank.clock_at(GuestTime::default()).is_some();
            let file = SaveFile::open_media(
                paths,
                ram + if clock { CLOCK_FOOTER_BYTES } else { 0 },
                Problem::ReadGameBoy,
                game_boy_open_problem,
            )
            .map_err(own)?;
            let cartridge =
                game_boy_save::mount(rom, file.committed.as_deref()).map_err(|error| {
                    report_error!("read Game Boy save {}: {error}", file.path.display());
                    own(Problem::ReadGameBoy)
                })?;
            let baseline = game_boy_save::file(&cartridge, GuestTime::default(), 0)
                .expect("a cartridge with a save path keeps a save")
                .into();
            accessories[port] = Some(Accessory::TransferPak(Some(cartridge)));
            game_boys[port] = Some(GameBoySave {
                digest,
                ram,
                clock,
                baseline,
                file,
            });
        }
        let [accessory, extras @ ..] = accessories;
        let ordinary = cartridge.as_ref().and_then(|file| file.committed.clone());
        let mut session = CartridgeSession::boot_image_to_play(
            image, ordinary, hardware, accessory,
        )
        .map_err(|error| {
            report_error!("boot game: {error}");
            if matches!(
                error,
                pinch64_host::CartridgeLoadError::Boot(
                    pinch64_core::Ipl3BootError::SaveSizeMismatch { .. }
                )
            ) {
                Problem::SaveSize
            } else {
                Problem::Boot
            }
        })?;
        for (port, choice) in paks.iter().enumerate() {
            if (*choice == PakChoice::Mouse && !session.attach_mouse(port))
                || (*choice == PakChoice::Voice && !session.attach_voice_unit(port))
            {
                return Err(Problem::Boot);
            }
        }
        for (port, accessory) in (1..).zip(extras) {
            if accessory.is_some() && !session.set_extra_accessory(port, accessory) {
                return Err(Problem::Boot);
            }
        }
        if let Some(file) = &mut cartridge
            && file.committed.is_none()
        {
            file.committed = session.save().map(Box::from);
        }
        for (port, mounted) in controller_paks.iter_mut().enumerate() {
            if let Some(MountedCard { file, .. }) = mounted
                && file.committed.is_none()
            {
                file.committed = controller_pak(&session, port).map(Box::from);
            }
        }
        if session.cartridge_clock().is_some() {
            // A missing file starts at local time; the first sync writes it.
            let file = clock.as_ref().and_then(|file| file.committed.as_deref());
            let mounted = cartridge_clock::mount(file, Some(WallClock::now()))
                .expect("the clock file has its length");
            if !session.set_cartridge_clock(mounted) {
                return Err(Problem::Boot);
            }
        }
        Ok((
            session,
            Self {
                auto_device: None,
                image_path,
                game_card,
                profile: profile.to_owned(),
                origin: home.origin.map(Path::to_owned),
                cartridge,
                clock,
                clock_failure: SyncFailure::default(),
                controller_paks,
                game_boys,
                game_boy_roms,
            },
        ))
    }

    /// A newly mounted blank card may not have a file yet. Only offer
    /// durable assignments for cards with an existing profile file.
    pub(crate) fn card_exists(profile: &Path, card: usize) -> bool {
        fs::symlink_metadata(SavePaths::pak(profile, card).data)
            .is_ok_and(|meta| meta.is_file() && meta.len() == CONTROLLER_PAK_BYTES as u64)
    }

    pub(crate) fn game_card_available(&self) -> bool {
        self.game_card.is_some()
    }

    fn game_card_mounted(&self) -> bool {
        // Boot and live insertion admit the dedicated card only on port 1.
        self.controller_paks[0]
            .as_ref()
            .is_some_and(|card| card.index == GAME_CARD_INDEX)
    }

    /// Once per guest request. A pause or a storage retry cannot finish a save.
    pub(crate) fn follow_game_card(&mut self, session: &CartridgeSession) {
        if self.game_card_mounted()
            && let Some(bytes) = session.controller_pak()
        {
            self.game_card.as_mut().unwrap().follow(bytes);
        }
    }

    pub(crate) fn restart_refusal(&self, session: &CartridgeSession) -> Option<StateResult> {
        if !self.game_card_mounted() {
            return None;
        }
        let Some(bytes) = session.controller_pak() else {
            return Some(StateResult::RestartFailed);
        };
        // A structurally valid empty directory can be between two notes.
        if self.game_card.as_ref().unwrap().awaiting_note() {
            return Some(StateResult::RestartPakBusy);
        }
        (!pinch64_host::AutoPak::can_mount_card(session.cartridge_sha256(), bytes))
            .then_some(StateResult::RestartFailed)
    }

    /// The game restarted with the same media. A save that it had not left
    /// alone for long enough may be incomplete.
    pub(crate) fn restarted(&mut self) {
        let cards = self.controller_paks.iter_mut().flatten();
        let game_boys = self.game_boys.iter_mut().flatten();
        for file in (self.cartridge.iter_mut())
            .chain(cards.map(|card| &mut card.file))
            .chain(game_boys.map(|game_boy| &mut game_boy.file))
            .filter(|file| file.still < WHOLE)
        {
            file.history.interrupted();
        }
    }

    /// Where the game keeps its progress: the profile, or its own folder
    /// there with cheats.
    pub(crate) fn folder(&self) -> &Path {
        &self.profile
    }

    /// Numbered card, dedicated game card (5), or empty (0).
    pub(crate) fn cards(&self) -> [u8; PORTS] {
        self.controller_paks.each_ref().map(|mounted| {
            mounted
                .as_ref()
                .map_or(0, |mounted| (mounted.index + 1) as u8)
        })
    }

    fn check_paths(
        cartridge: &Path,
        save_paths: Option<&SavePaths>,
        clock_paths: Option<&SavePaths>,
        pak_paths: &[Option<SavePaths>; PORTS],
        game_boys: &[(&Path, Option<&SavePaths>)],
    ) -> Result<(), Problem> {
        let mut inputs = vec![("cartridge image", cartridge)];
        let mut outputs = Vec::new();
        if let Some(paths) = save_paths {
            outputs.push(("cartridge save", paths.data.as_path()));
            outputs.push(("cartridge save lock", paths.lock.as_path()));
        }
        if let Some(paths) = clock_paths {
            outputs.push(("cartridge clock", paths.data.as_path()));
            outputs.push(("cartridge clock lock", paths.lock.as_path()));
        }
        for paths in pak_paths.iter().flatten() {
            outputs.push(("Controller Pak", paths.data.as_path()));
            outputs.push(("Controller Pak lock", paths.lock.as_path()));
        }
        for (rom, paths) in game_boys {
            inputs.push(("Game Boy cartridge", rom));
            if let Some(paths) = paths {
                outputs.push(("Game Boy save", paths.data.as_path()));
                outputs.push(("Game Boy save lock", paths.lock.as_path()));
            }
        }
        check_output_paths(&inputs, &outputs).map_err(|error| {
            report_error!("protect progress paths: {error}");
            Problem::ReadSave
        })
    }

    /// Stage the incoming lock and bytes before touching SI. A refused change
    /// drops only the staged lock. An outgoing file stays locked until removal.
    pub(crate) fn change_pak(
        &mut self,
        session: &mut CartridgeSession,
        port: usize,
        choice: PakChoice,
        card: usize,
    ) -> PakResult {
        // A Transfer Pak is inserted and removed only between sessions.
        if matches!(
            choice,
            PakChoice::Mouse | PakChoice::Transfer | PakChoice::Voice
        ) || session.machine().mouse_port() == Some(port)
            || session.machine().voice_unit_port() == Some(port)
            || transfer_pak(session, port).is_some()
        {
            return PakResult::Unavailable;
        }
        let Some(current) = self.controller_paks.get_mut(port) else {
            return PakResult::Unavailable;
        };
        let mut incoming = None;
        let change = match choice {
            PakChoice::NoPak => {
                if let Some(MountedCard { file, index }) = current {
                    if *index == GAME_CARD_INDEX && !self.game_card.as_mut().unwrap().check() {
                        return PakResult::SavePending;
                    }
                    let bytes = controller_pak(session, port);
                    if file.retry_sync || bytes.is_none() || bytes != file.committed.as_deref() {
                        return PakResult::SavePending;
                    }
                    // The guest and cache can still agree after an external
                    // edit. Recheck the actual card before dropping its owner.
                    file.recheck_published();
                    if file.retry_sync {
                        return PakResult::SavePending;
                    }
                }
                PakChange::Remove
            }
            PakChoice::Rumble => PakChange::InsertRumble,
            PakChoice::Transfer | PakChoice::Mouse | PakChoice::Voice => {
                unreachable!("refused above")
            }
            PakChoice::GameCard => {
                let Some(identity) = &self.game_card else {
                    return PakResult::Unavailable;
                };
                if port != 0 || current.is_some() {
                    return PakResult::Unavailable;
                }
                let roms: Vec<_> = self
                    .game_boy_roms
                    .iter()
                    .flatten()
                    .map(PathBuf::as_path)
                    .collect();
                let Ok(file) = identity.reopen(&self.profile, &self.image_path, &roms) else {
                    return PakResult::Unreadable;
                };
                let mounted = incoming.insert(MountedCard {
                    index: GAME_CARD_INDEX,
                    file,
                });
                PakChange::InsertController(
                    mounted
                        .file
                        .committed
                        .as_deref()
                        .unwrap()
                        .try_into()
                        .unwrap(),
                )
            }
            PakChoice::Controller => {
                if current.is_some()
                    || card >= PORTS
                    || self
                        .controller_paks
                        .iter()
                        .flatten()
                        .any(|mounted| mounted.index == card)
                {
                    return PakResult::Unavailable;
                }
                let save = self
                    .cartridge
                    .as_ref()
                    .map(|file| SavePaths::new(file.path.clone()));
                let mut paths = self.controller_paks.each_ref().map(|mounted| {
                    mounted
                        .as_ref()
                        .map(|mounted| SavePaths::new(mounted.file.path.clone()))
                });
                paths[port] = Some(SavePaths::pak(&self.profile, card));
                let clock = self
                    .clock
                    .as_ref()
                    .map(|file| SavePaths::clock_at(file.path.clone()));
                let game_boy_paths = self.game_boys.each_ref().map(|game_boy| {
                    game_boy
                        .as_ref()
                        .map(|game_boy| SavePaths::new(game_boy.file.path.clone()))
                });
                let game_boys: Vec<_> = self
                    .game_boy_roms
                    .iter()
                    .zip(&game_boy_paths)
                    .filter_map(|(rom, paths)| Some((rom.as_deref()?, paths.as_ref())))
                    .collect();
                if Self::check_paths(
                    &self.image_path,
                    save.as_ref(),
                    clock.as_ref(),
                    &paths,
                    &game_boys,
                )
                .is_err()
                {
                    return PakResult::Unreadable;
                }
                let paths = paths[port].take().unwrap();
                let home = SaveHome {
                    folder: &self.profile,
                    origin: self.origin.as_deref(),
                };
                match home.seed_card(&paths) {
                    Ok(()) => {}
                    Err(Problem::ControllerPakInUse) => return PakResult::Locked,
                    Err(_) => return PakResult::Unreadable,
                }
                let mut file = match SaveFile::open_card(paths) {
                    Ok(file) => file,
                    Err(Problem::ControllerPakInUse) => {
                        return PakResult::Locked;
                    }
                    Err(_) => return PakResult::Unreadable,
                };
                if file.committed.is_none() {
                    file.committed = Some(Box::new([0; CONTROLLER_PAK_BYTES]));
                }
                let mounted = incoming.insert(MountedCard { index: card, file });
                let bytes = mounted.file.committed.as_deref().unwrap();
                let Ok(card_bytes) = bytes.try_into() else {
                    return PakResult::Unreadable;
                };
                PakChange::InsertController(card_bytes)
            }
        };
        match session.change_pak(port, change) {
            Ok(removed) => {
                if port == 0 && self.game_card_mounted() {
                    self.game_card.as_mut().unwrap().remove(removed);
                } else if choice == PakChoice::GameCard {
                    self.game_card
                        .as_mut()
                        .unwrap()
                        .reinsert(session.controller_pak().unwrap());
                }
                self.controller_paks[port] = incoming;
                if choice == PakChoice::NoPak {
                    PakResult::Removed
                } else {
                    PakResult::Inserted
                }
            }
            Err(PakChangeError::Busy) => PakResult::Busy,
            Err(_) => PakResult::Unavailable,
        }
    }

    /// Explicit, local recovery copy of the guest's current ordinary media.
    /// Never read stale disk data or acknowledge a failed profile commit.
    pub(crate) fn copy_saves(&self, session: &CartridgeSession, parent: &Path) -> io::Result<u32> {
        let mut media = Vec::new();
        if let Some(bytes) = session.save() {
            let file = self.cartridge.as_ref().expect("cartridge storage");
            media.push((file.path.as_path(), bytes));
        }
        for (port, mounted) in self.controller_paks.iter().enumerate() {
            if let Some(MountedCard { file, .. }) = mounted {
                let bytes = controller_pak(session, port)
                    .ok_or_else(|| io::Error::other("card is absent"))?;
                media.push((file.path.as_path(), bytes));
            }
        }
        write_copy(parent, "Pinch64-copy", &media)
    }

    /// Write the current saves as new files for another emulator, in a new
    /// `Pinch64-for-<emulator>-N` folder. Files take the cartridge header's
    /// name, which the player may need to rename to the emulator's own.
    pub(crate) fn export_saves(
        &self,
        session: &CartridgeSession,
        parent: &Path,
        profile: Profile,
    ) -> io::Result<u32> {
        let image = session
            .machine()
            .cartridge_image()
            .ok_or_else(|| io::Error::other("no cartridge"))?;
        let mut paks = [None; PORTS];
        for (port, mounted) in self.controller_paks.iter().enumerate() {
            if mounted.is_some() {
                paks[port] = card_bytes(session, port);
            }
        }
        let save = self.cartridge.as_ref().and(session.save());
        let files = save_migration::export(profile, image.save_board().as_ref(), save, &paks)
            .map_err(|mismatch| io::Error::other(mismatch.to_string()))?;
        if files.is_empty() || !parent.is_absolute() {
            return Err(io::Error::other("no ordinary media or local destination"));
        }
        let title = export_title(image.bytes());
        let emulator = match profile {
            Profile::Mupen64Plus => "Mupen64Plus",
            Profile::Project64 => "Project64",
            Profile::Combined => "RetroArch",
        };
        for number in 1..=9999 {
            let folder = parent.join(format!("Pinch64-for-{emulator}-{number}"));
            match create_export_folder(&folder) {
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                result => result?,
            }
            for export in &files {
                let name = match export.port {
                    Some(port) => format!("{title}_Cont_{}.mpk", port + 1),
                    None => format!("{title}.{}", export.file.extension()),
                };
                let mut output = File::create_new(folder.join(name))?;
                output.write_all(&export.bytes)?;
                output.sync_all()?;
            }
            #[cfg(unix)]
            {
                File::open(&folder)?.sync_all()?;
                File::open(parent)?.sync_all()?;
            }
            return Ok(number);
        }
        Err(io::Error::other("choose another folder for exports"))
    }

    /// Before dropping the session, put externally changed files back
    /// through normal conflict detection and retry, even after a clean field.
    pub(crate) fn recheck_published(&mut self) {
        for file in self.cartridge.iter_mut().chain(&mut self.clock) {
            file.recheck_published();
        }
        for card in self.controller_paks.iter_mut().flatten() {
            card.file.recheck_published();
        }
        for game_boy in self.game_boys.iter_mut().flatten() {
            game_boy.file.recheck_published();
        }
    }

    fn sync_game_boys(
        &mut self,
        session: &CartridgeSession,
        closing: bool,
        failure: &mut SyncFailure,
    ) {
        for (port, game_boy) in self.game_boys.iter_mut().enumerate() {
            let Some(game_boy) = game_boy else {
                continue;
            };
            let Some(bytes) = game_boy.pending(session, port, closing) else {
                game_boy.file.still = game_boy.file.still.saturating_add(1);
                continue;
            };
            if let Err(error) = game_boy.file.sync_progress(Some(&bytes), closing) {
                failure.record(GAME_BOY_SLOT + port, error);
            }
            // Published, even if the directory sync failed after it.
            if game_boy.file.committed.as_deref() == Some(&bytes) {
                game_boy.baseline = bytes.into();
            }
        }
    }

    /// Write the Transfer Pak cartridges' saves as the session ends,
    /// whatever else is blocked. [`Self::copy_saves`] does not copy Game
    /// Boy saves, so a copy can end the session only after this succeeds.
    pub(crate) fn close_game_boys(
        &mut self,
        session: &CartridgeSession,
    ) -> Result<(), SyncFailure> {
        // As before any end: a file removed or replaced outside is written
        // again or reported, not left behind.
        for game_boy in self.game_boys.iter_mut().flatten() {
            game_boy.file.recheck_published();
        }
        let mut failure = SyncFailure::default();
        self.sync_game_boys(session, true, &mut failure);
        // Even an unconfirmed directory sync refuses; the next end retries.
        if failure.conflicts == 0 && failure.status == WriteStatus::default() {
            Ok(())
        } else {
            Err(failure)
        }
    }

    /// Whether [`Self::sync_closing`] would write a Transfer Pak
    /// cartridge's save.
    #[cfg(test)]
    pub(crate) fn game_boy_unsaved(&self, session: &CartridgeSession) -> bool {
        self.game_boys.iter().enumerate().any(|(port, game_boy)| {
            game_boy
                .as_ref()
                .is_some_and(|game_boy| game_boy.pending(session, port, true).is_some())
        })
    }

    /// Each port's Transfer Pak save, by its cartridge's ROM SHA-256.
    pub(crate) fn transfers(&self, session: &CartridgeSession) -> Transfers {
        Arc::new(std::array::from_fn(|port| {
            transfer_pak(session, port).map(|cart| match cart {
                None => Transfer::Empty,
                Some(cart) => Transfer::Cartridge {
                    path: self.game_boy_roms[port]
                        .clone()
                        .expect("mounted cartridge has a source"),
                    digest: *cart.rom_sha256(),
                    clock: cart.clock_at(GuestTime::default()).is_some(),
                },
            })
        }))
    }

    pub(crate) fn game_boy_saves(&self) -> [Option<Arc<str>>; PORTS] {
        self.game_boys
            .each_ref()
            .map(|game_boy| game_boy.as_ref().map(|game_boy| game_boy.digest.clone()))
    }

    /// Write each medium the guest changed. A cartridge clock's file is
    /// written when the guest changes its control or block 1 or when none
    /// exists yet; its time counts on with the wall
    /// clock between writes, so [`Self::sync_closing`] writes it once more
    /// when the session ends. A clock failure is returned in slot
    /// [`CLOCK_SLOT`] until a write succeeds, without blocking.
    pub(crate) fn sync(&mut self, session: &CartridgeSession) -> Result<(), SyncFailure> {
        self.sync_with(session, false)
    }

    /// [`Self::sync`] before the session ends, also writing the clock's
    /// current time.
    pub(crate) fn sync_closing(&mut self, session: &CartridgeSession) -> Result<(), SyncFailure> {
        self.sync_with(session, true)
    }

    fn sync_with(&mut self, session: &CartridgeSession, closing: bool) -> Result<(), SyncFailure> {
        let clock_file = self.clock.as_ref().and_then(|file| {
            let steady_changed = |bytes: &[u8; CLOCK_FILE_BYTES]| {
                file.committed.as_deref().is_none_or(|committed| {
                    committed.get(..CLOCK_STEADY_BYTES) != Some(&bytes[..CLOCK_STEADY_BYTES])
                })
            };
            session
                .cartridge_clock_file(unix_now())
                .filter(|bytes| closing || steady_changed(bytes))
        });
        let mut failure = SyncFailure::default();
        let mut save = |slot, file: &mut SaveFile, bytes| {
            if let Err(error) = file.sync_progress(bytes, closing) {
                failure.record(slot, error);
            }
        };
        if let Some(file) = &mut self.cartridge {
            save(0, file, session.save());
        }
        // Keep reporting the clock failure between attempts. A normal
        // session end always tries again, even if space just ran out.
        if let Some(file) = &mut self.clock
            && let Some(bytes) = &clock_file
        {
            let mut current = SyncFailure::default();
            if let Err(error) = file.sync_progress(Some(bytes), closing) {
                if closing
                    || (self.clock_failure.status == WriteStatus::default()
                        && self.clock_failure.conflicts == 0)
                {
                    report_error!(
                        "write cartridge clock {}: {error:?}; it is kept and tried again",
                        file.path.display()
                    );
                }
                current.record(CLOCK_SLOT, error);
                current.write = None;
            }
            self.clock_failure = current;
        }
        for (port, mounted) in self.controller_paks.iter_mut().enumerate() {
            if let Some(MountedCard { index, file }) = mounted {
                let bytes = controller_pak(session, port);
                let slot = if *index == GAME_CARD_INDEX {
                    let identity = self.game_card.as_mut().unwrap();
                    if (closing
                        || identity.conflict
                        || file.retry_sync
                        || bytes != file.committed.as_deref())
                        && !identity.check()
                    {
                        continue;
                    }
                    GAME_CARD_SLOT
                } else {
                    *index + 1
                };
                save(slot, file, bytes);
            }
        }
        self.sync_game_boys(session, closing, &mut failure);
        if self
            .game_card
            .as_ref()
            .is_some_and(|identity| identity.conflict)
        {
            failure.record(OWNER_SLOT, FileFailure::Conflict);
        }
        failure.conflicts |= self.clock_failure.conflicts;
        failure.status.full |= self.clock_failure.status.full;
        failure.status.unconfirmed |= self.clock_failure.status.unconfirmed;
        failure.status.other |= self.clock_failure.status.other;
        if failure.conflicts == 0
            && failure.write.is_none()
            && failure.status == WriteStatus::default()
        {
            Ok(())
        } else {
            Err(failure)
        }
    }
}

/// The Transfer Pak on `port`, holding its cartridge if any, or `None`
/// without one.
pub(crate) fn transfer_pak(
    session: &CartridgeSession,
    port: usize,
) -> Option<Option<&GameBoyCartridge>> {
    if port == 0 {
        session.transfer_pak()
    } else {
        session.extra_transfer_pak(port)
    }
}

pub(crate) fn card_bytes(
    session: &CartridgeSession,
    port: usize,
) -> Option<&[u8; CONTROLLER_PAK_BYTES]> {
    if port == 0 {
        session.controller_pak()
    } else {
        session.extra_controller_pak(port)
    }
}

/// The cartridge header's name (bytes `0x20..0x34`) as a portable file
/// name, or `game` when it has none.
fn export_title(image: &[u8]) -> String {
    let name: String = image
        .get(0x20..0x34)
        .unwrap_or_default()
        .iter()
        .map(|&byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b' ' | b'-' | b'_' => byte as char,
            _ => ' ',
        })
        .collect();
    let name = name.trim();
    if name.is_empty() {
        "game".into()
    } else {
        name.into()
    }
}

fn controller_pak(session: &CartridgeSession, port: usize) -> Option<&[u8]> {
    card_bytes(session, port).map(|bytes| bytes.as_slice())
}

// TV changes leave cartridge data intact. Auto keeps the original basename.
fn chip_suffix(chip: SaveChip) -> String {
    match chip {
        SaveChip::Auto => String::new(),
        _ => format!("-{}", chip.as_str()),
    }
}

impl SavePaths {
    fn cartridge(profile: &Path, image: &CartridgeImage) -> Self {
        Self::for_chip(profile, image.sha256(), image.console().save)
    }

    fn by_digest(profile: &Path, digest: [u8; 32]) -> Self {
        Self::for_chip(profile, digest, SaveChip::Auto)
    }

    fn for_chip(profile: &Path, digest: [u8; 32], chip: SaveChip) -> Self {
        let stem: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        let suffix = chip_suffix(chip);
        Self::new(profile.join("saves").join(format!("{stem}{suffix}.sav")))
    }

    /// The cartridge clock's file beside the cartridge save, with a lock of
    /// its own.
    fn clock(profile: &Path, image: &CartridgeImage) -> Self {
        Self::clock_at(
            Self::by_digest(profile, image.sha256())
                .data
                .with_extension("rtc"),
        )
    }

    fn clock_at(data: PathBuf) -> Self {
        let lock = data.with_extension("rtc.lock");
        Self { data, lock }
    }

    fn game_boy(profile: &Path, digest: &str) -> Self {
        Self::new(profile.join("gameboy").join(format!("{digest}.sav")))
    }

    fn pak(profile: &Path, card: usize) -> Self {
        Self::numbered(profile, card + 1)
    }

    fn numbered(profile: &Path, number: usize) -> Self {
        Self::new(
            profile
                .join("paks")
                .join(format!("controller-{number}.mpk")),
        )
    }

    fn new(data: PathBuf) -> Self {
        let lock = data.with_extension("lock");
        Self { data, lock }
    }

    fn validate(&self) -> io::Result<()> {
        for file in [&self.data, &self.lock] {
            match fs::symlink_metadata(file) {
                Ok(metadata) if metadata.is_file() => {}
                Ok(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "expected a regular profile file",
                    ));
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    fn open_lock(&self) -> io::Result<SaveLock> {
        fs::create_dir_all(self.data.parent().expect("profile media has a directory"))?;
        self.validate()?;
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&self.lock)?;
        SaveLock::acquire(lock)
    }
}

/// Whether the cartridge save of this game, or one of the cards with these
/// numbers, as [`Progress::cards`] has them, was written after `time`.
pub(crate) fn written_since(
    time: SystemTime,
    profile: &Path,
    game: [u8; 32],
    chip: SaveChip,
    cards: &[u8],
    game_boys: &[u8],
) -> io::Result<bool> {
    let save = SavePaths::for_chip(profile, game, chip);
    let cards = cards.iter().filter(|&&card| card != 0).map(|&card| {
        if usize::from(card) == GAME_CARD_INDEX + 1 {
            SavePaths::card_for_save(profile, SavePaths::by_digest(profile, game))
        } else {
            SavePaths::numbered(profile, card.into())
        }
    });
    let cartridges = game_boys
        .as_chunks::<32>()
        .0
        .iter()
        .filter(|hash| hash.iter().any(|&byte| byte != 0))
        .map(|hash| {
            let digest: String = hash.iter().map(|byte| format!("{byte:02x}")).collect();
            SavePaths::game_boy(profile, &digest)
        });
    for paths in std::iter::once(save).chain(cards).chain(cartridges) {
        match fs::metadata(&paths.data) {
            Ok(file) if file.modified()? > time => return Ok(true),
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    Ok(false)
}

// The host writer syncs the file and its directory. Before first publication,
// also persist the saves/, paks/, gameboy/ or states/ entry in the profile. Checking only at
// mkdir would miss retries and directories left behind by an interrupted open.
#[cfg(unix)]
pub(crate) fn sync_media_directory_entry(path: &Path) -> io::Result<()> {
    let profile = path
        .parent()
        .and_then(Path::parent)
        .expect("profile media lives in a folder of the profile");
    File::open(profile)?.sync_all()
}

/// The cartridge progress of ordinary play alone, to start a room from. Only read, and refused where an ordinary launch would refuse it.
pub(crate) fn cartridge_copy(
    profile: &Path,
    image: &CartridgeImage,
) -> Result<Option<Box<[u8]>>, Problem> {
    let Some(capacity) = image.save_capacity() else {
        return Ok(None);
    };
    let paths = SavePaths::cartridge(profile, image);
    // Opening would make a folder and a lock for a game without progress.
    let kept = cheats::exists(&paths.data)
        .and_then(|kept| Ok(kept || has_history(&paths.data)?))
        .map_err(|error| open_problem(error, Problem::ReadSave, Problem::GameInUse))?;
    if !kept {
        return Ok(None);
    }
    Ok(SaveFile::open_cartridge(paths, capacity)?.committed)
}

impl SaveFile {
    fn open_cartridge(paths: SavePaths, capacity: usize) -> Result<Self, Problem> {
        let file = Self::open_media(paths, capacity, Problem::MissingSaveWithHistory, |error| {
            open_problem(error, Problem::ReadSave, Problem::GameInUse)
        })?;
        match &file.committed {
            Some(bytes) if bytes.len() != capacity => Err(Problem::SaveSize),
            _ => Ok(file),
        }
    }

    fn open_card(paths: SavePaths) -> Result<Self, Problem> {
        Self::open_media(
            paths,
            CONTROLLER_PAK_BYTES,
            Problem::MissingCardWithHistory,
            controller_pak_open_problem,
        )
    }

    fn open_media(
        paths: SavePaths,
        capacity: usize,
        missing: Problem,
        storage_error: fn(io::Error) -> Problem,
    ) -> Result<Self, Problem> {
        let mut file = Self::open(paths, capacity).map_err(storage_error)?;
        if let Some(bytes) = &file.committed {
            file.history = SaveHistory::for_mounted_media(&file.path, bytes);
        } else if has_history(&file.path).map_err(storage_error)? {
            // Starting blank would let subsequent replacements prune the
            // only recovery copy. Never guess which generation to mount.
            return Err(missing);
        }
        Ok(file)
    }

    fn open(paths: SavePaths, capacity: usize) -> io::Result<Self> {
        let lock = paths.open_lock()?;
        // Keep one byte of overflow so callers can distinguish a length
        // mismatch from a storage error before mounting the media.
        let committed = match read_prefix(&paths.data, capacity + 1) {
            Ok(bytes) => Some(bytes.into_boxed_slice()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        Ok(Self {
            path: paths.data,
            history: SaveHistory::default(),
            published: committed.is_some(),
            retry_sync: false,
            retry_at: None,
            still: 0,
            committed,
            _lock: lock,
        })
    }

    fn recheck_published(&mut self) {
        if self.published && !self.retry_sync {
            let committed = self.committed.as_deref().expect("published save");
            self.retry_sync = !fs::symlink_metadata(&self.path).is_ok_and(|meta| meta.is_file())
                || !read_file(&self.path, committed.len()).is_ok_and(|bytes| bytes == committed);
        }
    }

    fn destination(&self) -> io::Result<Option<fs::Metadata>> {
        match fs::symlink_metadata(&self.path) {
            Ok(metadata) if metadata.is_file() => Ok(Some(metadata)),
            Ok(_) => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected a regular progress file",
            )),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Only delay the failed file during play. Keep `retry_sync` set even
    /// if the guest reverts its changes. The next attempt will compare the
    /// destination again and use the current bytes, including on close.
    fn sync_progress(&mut self, bytes: Option<&[u8]>, closing: bool) -> Result<(), FileFailure> {
        if !closing && self.retry_at.is_some_and(|at| Instant::now() < at) {
            return Err(FileFailure::WaitingForSpace);
        }
        let result = self.sync(bytes);
        self.retry_at = result
            .as_ref()
            .err()
            .and_then(FileFailure::retry_delay)
            .map(|delay| Instant::now() + delay);
        result
    }

    fn sync(&mut self, bytes: Option<&[u8]>) -> Result<(), FileFailure> {
        let Some(bytes) = bytes else {
            return Ok(());
        };
        if !self.retry_sync && Some(bytes) == self.committed.as_deref() {
            self.still = self.still.saturating_add(1);
            return Ok(());
        }
        // Any failure, including opening or comparing the destination, must
        // survive a guest revert until the pending bytes have been confirmed.
        self.retry_sync = true;
        // The lifetime profile lock excludes other player sessions. The SDL
        // desktop can name this same save explicitly. Coordinate with it
        // before comparing bytes, without opening a substituted profile link.
        #[cfg(any(target_os = "linux", windows))]
        let _publication = {
            self.destination()?;
            pinch64_host::lock_save_target(&self.path)?
        };
        // The destination may have changed before we acquired the lock.
        let destination = self.destination()?;
        // A Game Boy save from another emulator can have another length
        // than the bytes that replace it. Compare with the published bytes.
        let published = self.committed.as_deref().filter(|_| self.published);
        if let Some(metadata) = &destination {
            let conflict = match published {
                None => true,
                Some(published) => {
                    metadata.len() != published.len() as u64
                        || read_file(&self.path, published.len())? != published
                }
            };
            if conflict {
                return Err(FileFailure::Conflict);
            }
        }
        #[cfg(unix)]
        if destination.is_none() {
            sync_media_directory_entry(&self.path)?;
        }
        // A new slot has a guest baseline, but no file to recover.
        // A published file can disappear while its bytes are mounted.
        let previous = self.committed.as_deref().filter(|_| self.published);
        let result = self
            .history
            .write_progress(&self.path, bytes, previous, self.still);
        // Directory sync can fail *after* publication. Compare against the
        // replacement on retry, even if the guest has since reverted its bytes.
        if !matches!(result, Err(WriteStateError::BeforeReplacement(_))) {
            if self.committed.as_deref() != Some(bytes) {
                self.still = 0;
            }
            self.committed = Some(Box::from(bytes));
            self.published = true;
            self.retry_sync = result.is_err();
        }
        result.map_err(FileFailure::Write)
    }
}

fn open_problem(error: io::Error, unreadable: Problem, busy: Problem) -> Problem {
    if error.kind() == io::ErrorKind::WouldBlock {
        busy
    } else {
        report_error!("open progress storage: {error}");
        unreadable
    }
}

fn game_boy_open_problem(error: io::Error) -> Problem {
    open_problem(error, Problem::ReadGameBoy, Problem::GameBoyInUse)
}

fn controller_pak_open_problem(error: io::Error) -> Problem {
    open_problem(
        error,
        Problem::ReadControllerPak,
        Problem::ControllerPakInUse,
    )
}

fn read_prefix(path: &Path, limit: usize) -> io::Result<Vec<u8>> {
    if !fs::metadata(path)?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a regular file",
        ));
    }
    let mut file = File::open(path)?.take(limit as u64);
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(bytes)
}

pub(crate) fn read_file(path: &Path, limit: usize) -> io::Result<Vec<u8>> {
    let bytes = read_prefix(path, limit + 1)?;
    if bytes.len() > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file exceeds supported size",
        ));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    mod card_recovery;
    mod cheats;
    mod conflicts;
    mod game_boy;
    mod game_card;
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    mod interruption;
    mod migration;
    #[cfg(unix)]
    mod profile_sync;
    mod recovery;
    mod write_status;
    use super::*;
    use crate::guest;
    use pinch64_host::content::{self, Content};
    use std::sync::atomic::AtomicBool;

    const NO_PAKS: [PakChoice; PORTS] = [PakChoice::NoPak; PORTS];
    const FIRST_PAK: [PakChoice; PORTS] = [
        PakChoice::Controller,
        PakChoice::NoPak,
        PakChoice::NoPak,
        PakChoice::NoPak,
    ];
    const ALL_PAKS: [PakChoice; PORTS] = [PakChoice::Controller; PORTS];

    fn boot(
        game: &Path,
        profile: &Path,
        hardware: LaunchHardware,
        paks: [PakChoice; PORTS],
    ) -> Result<(CartridgeSession, Progress), Problem> {
        Progress::boot(
            open_image(game),
            game,
            profile,
            hardware,
            paks,
            [None; PORTS],
            42,
            &Default::default(),
        )
    }

    fn cartridge_bytes(save: u8) -> Vec<u8> {
        let mut bytes =
            include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64").to_vec();
        bytes[0x3c..0x40].copy_from_slice(&[b'E', b'D', b'E', save]);
        bytes[0x10..0x14].copy_from_slice(&8u32.to_be_bytes());
        bytes.extend_from_slice(&0x1000_ffff_0000_0000u64.to_be_bytes());
        bytes
    }

    fn open_image(game: &Path) -> CartridgeImage {
        let Ok(Content::Ready(image)) = content::open(game, &AtomicBool::new(false)) else {
            panic!("expected a launchable fixture");
        };
        image
    }

    struct Scratch(PathBuf);

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn scratch(label: &str) -> Scratch {
        let root =
            std::env::temp_dir().join(format!("pinch64-player-{label}-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        Scratch(root)
    }

    #[test]
    fn creation_skips_existing_and_in_use_cards() {
        let scratch = scratch("create-card");
        let profile = &scratch.0;
        let cards = profile.join("paks");
        fs::create_dir(&cards).unwrap();
        fs::write(cards.join("controller-1.mpk"), []).unwrap();
        let held = SavePaths::pak(profile, 1).open_lock().unwrap();
        let blank = [0; CONTROLLER_PAK_BYTES];
        fs::write(cards.join("controller-3.mpk"), blank).unwrap();
        assert_eq!(create_card(profile, 42), Ok(4));
        assert_eq!(create_card(profile, 43), Err(ImportError::Full));
        assert!(!cards.join("controller-2.mpk").exists());
        drop(held);
        assert_eq!(create_card(profile, 43), Ok(2));
        assert!(fs::read(cards.join("controller-1.mpk")).unwrap().is_empty());
        assert_eq!(fs::read(cards.join("controller-3.mpk")).unwrap(), blank);
        assert_eq!(
            fs::read(cards.join("controller-4.mpk")).unwrap(),
            pinch64_host::new_controller_pak(42).as_slice()
        );
    }

    #[test]
    fn imported_card_cold_opens_and_copies_exact_bytes() {
        let scratch = scratch("import-card");
        let profile = scratch.0.join("profile");
        let source = scratch.0.join("physical-card.bin");
        let game = scratch.0.join("game.z64");
        fs::write(&game, cartridge_bytes(0)).unwrap();
        let mut expected = [0; CONTROLLER_PAK_BYTES];
        expected[0..4].copy_from_slice(&[0xc3, 0xa8, 0x52, 0x21]);
        expected[0x7fff] = 0x9e;
        fs::write(&source, expected).unwrap();

        assert_eq!(import_card(&profile, &source), Ok(1));
        let (session, mut owner) =
            boot(&game, &profile, LaunchHardware::default(), FIRST_PAK).unwrap();
        assert_eq!(session.controller_pak(), Some(&expected));
        assert_eq!(owner.cards(), [1, 0, 0, 0]);
        owner.sync(&session).unwrap();
        assert_eq!(owner.copy_saves(&session, &scratch.0).unwrap(), 1);
        let copy = scratch.0.join("Pinch64-copy-1");
        assert!(copy.join("complete.sha256").is_file());
        assert_eq!(fs::read(copy.join("controller-1.mpk")).unwrap(), expected);
        assert_eq!(fs::read(&source).unwrap(), expected);
    }

    #[test]
    fn copied_card_requires_a_complete_matching_receipt_before_publication() {
        let scratch = scratch("card-receipt");
        let profile = scratch.0.join("profile");
        let copy = scratch.0.join("Pinch64-copy-9");
        fs::create_dir(&copy).unwrap();
        let card = copy.join("controller-2.mpk");
        let receipt = copy.join("complete.sha256");
        let bytes = [0x7b; CONTROLLER_PAK_BYTES];
        fs::write(&card, bytes).unwrap();
        let entry = format!("{}  controller-2.mpk\n", pinch64_host::sha256_hex(&bytes));
        let text = format!("Pinch64 copy 2\n{entry}end\n");
        let import = || import_card(&profile, &card);
        let invalid = Err(ImportError::Invalid);
        assert_eq!(import(), invalid);
        for length in 0..text.len() {
            fs::write(&receipt, &text[..length]).unwrap();
            assert_eq!(import(), invalid);
        }
        for malformed in [
            text.replace("copy 2", "copy 3"),
            text.replace("controller-2", "controller-3"),
            text.replace("end", &format!("{entry}end")),
            text.repeat(8),
        ] {
            fs::write(&receipt, malformed).unwrap();
            assert_eq!(import(), invalid);
        }
        fs::write(&receipt, text).unwrap();
        fs::write(copy.join("complete"), []).unwrap();
        assert_eq!(import(), invalid);
        fs::remove_file(copy.join("complete")).unwrap();
        let mut damaged = bytes;
        damaged[17] ^= 1;
        fs::write(&card, damaged).unwrap();
        assert_eq!(import(), invalid);
        assert!(!profile.exists());
        fs::write(&card, bytes).unwrap();
        assert_eq!(import(), Ok(1));
        assert_eq!(fs::read(SavePaths::pak(&profile, 0).data).unwrap(), bytes);
        fs::remove_file(receipt).unwrap();
        fs::write(copy.join("complete"), []).unwrap();
        assert_eq!(import(), Ok(2));
    }

    #[test]
    fn card_import_refuses_cartridge_progress_with_the_same_capacity() {
        let scratch = scratch("card-or-sram");
        let profile = scratch.0.join("profile");
        let bytes = [0x43; CONTROLLER_PAK_BYTES];
        for suffix in ["", "-sram", "-cheats-sram"] {
            let active = scratch.0.join(format!("{}{suffix}.sav", "ab".repeat(32)));
            let history = active.with_added_extension("previous");
            fs::create_dir(&history).unwrap();
            let retained = history.join(pinch64_host::previous_save_name(&bytes));
            for file in [&retained, &active] {
                fs::write(file, bytes).unwrap();
                assert_eq!(import_card(&profile, file), Err(ImportError::Cartridge));
                assert_eq!(fs::read(file).unwrap(), bytes);
                assert!(!profile.exists());
            }
        }
        let raw = scratch.0.join("my-card.sav");
        fs::write(&raw, bytes).unwrap();
        assert_eq!(import_card(&profile, &raw), Ok(1));
    }

    #[cfg(unix)]
    #[test]
    fn card_import_checks_the_recovery_folder_behind_an_alias() {
        use std::os::unix::fs::symlink;
        let scratch = scratch("aliased-card");
        let profile = scratch.0.join("profile");
        let bytes = [0x73; CONTROLLER_PAK_BYTES];
        for (index, (folder, name)) in [
            ("Pinch64-copy-1", "controller-1.mpk".to_owned()),
            (
                "controller-2.mpk.previous",
                pinch64_host::previous_save_name(&bytes),
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let directory = scratch.0.join(folder);
            fs::create_dir(&directory).unwrap();
            let alias = scratch.0.join(format!("shortcut-{index}"));
            symlink(&directory, &alias).unwrap();
            let source = alias.join(name);
            fs::write(&source, [0x77; CONTROLLER_PAK_BYTES]).unwrap();
            assert_eq!(import_card(&profile, &source), Err(ImportError::Invalid));
            assert!(!profile.exists());
        }
    }

    #[test]
    fn retained_card_checks_digest_before_taking_an_unused_slot() {
        let scratch = scratch("retained-card-import");
        let profile = scratch.0.join("profile");
        let history = scratch.0.join("controller-3.mpk.previous");
        fs::create_dir(&history).unwrap();
        let bytes = [0xfe; CONTROLLER_PAK_BYTES];
        let card = history.join(pinch64_host::previous_save_name(&bytes));
        fs::write(&card, [0; CONTROLLER_PAK_BYTES]).unwrap();
        assert_eq!(import_card(&profile, &card), Err(ImportError::Invalid));
        assert!(!profile.exists());
        fs::write(&card, bytes).unwrap();
        assert_eq!(import_card(&profile, &card), Ok(1));
        assert_eq!(fs::read(SavePaths::pak(&profile, 0).data).unwrap(), bytes);
    }

    #[test]
    fn card_import_skips_occupied_and_locked_slots_and_reports_full() {
        let scratch = scratch("import-card-slots");
        let profile = scratch.0.join("profile");
        let source = scratch.0.join("physical-card.mpk");
        let game = scratch.0.join("game.z64");
        fs::write(&game, cartridge_bytes(0)).unwrap();
        let expected = [0x62; CONTROLLER_PAK_BYTES];
        fs::write(&source, expected).unwrap();
        let first = SavePaths::pak(&profile, 0).data;
        let second = SavePaths::pak(&profile, 1).data;
        let (_, owner) = boot(
            &game,
            &profile,
            LaunchHardware::default(),
            [
                PakChoice::NoPak,
                PakChoice::Controller,
                PakChoice::NoPak,
                PakChoice::NoPak,
            ],
        )
        .unwrap();
        fs::write(&first, b"malformed, keep intact").unwrap();

        assert_eq!(import_card(&profile, &source), Ok(3));
        assert_eq!(import_card(&profile, &source), Ok(4));
        assert_eq!(import_card(&profile, &source), Err(ImportError::Full));
        assert_eq!(fs::read(&first).unwrap(), b"malformed, keep intact");
        assert!(!second.exists());
        assert_eq!(
            fs::read(SavePaths::pak(&profile, 2).data).unwrap(),
            expected
        );
        assert_eq!(
            fs::read(SavePaths::pak(&profile, 3).data).unwrap(),
            expected
        );

        drop(owner);
        assert_eq!(import_card(&profile, &source), Ok(2));
        assert_eq!(import_card(&profile, &source), Err(ImportError::Full));
        assert_eq!(fs::read(&second).unwrap(), expected);
    }

    #[test]
    fn blocked_import_stage_reports_storage_instead_of_full() {
        let scratch = scratch("import-stage");
        let source = scratch.0.join("backup.mpk");
        fs::write(&source, [0x52; CONTROLLER_PAK_BYTES]).unwrap();
        let first = SavePaths::pak(&scratch.0, 0).data;
        fs::create_dir_all(first.with_added_extension("partial")).unwrap();
        for card in 1..PORTS {
            fs::write(SavePaths::pak(&scratch.0, card).data, b"occupied").unwrap();
        }
        assert_eq!(import_card(&scratch.0, &source), Err(ImportError::Storage));
        assert!(!first.exists());
    }

    #[test]
    fn card_import_rejects_invalid_sources_before_creating_profile_files() {
        let scratch = scratch("import-card-invalid");
        let profile = scratch.0.join("profile");
        let source = scratch.0.join("physical-card.mpk");
        for invalid in [Path::new("relative.mpk"), &scratch.0, &source] {
            assert_eq!(import_card(&profile, invalid), Err(ImportError::Invalid));
        }

        for length in [CONTROLLER_PAK_BYTES - 1, CONTROLLER_PAK_BYTES + 1] {
            let wrong_size = vec![0x71; length];
            fs::write(&source, &wrong_size).unwrap();
            assert_eq!(import_card(&profile, &source), Err(ImportError::Invalid));
            assert_eq!(fs::read(&source).unwrap(), wrong_size);
        }

        #[cfg(unix)]
        {
            let contents = [0x91; CONTROLLER_PAK_BYTES];
            fs::write(&source, contents).unwrap();
            let link = scratch.0.join("link.mpk");
            std::os::unix::fs::symlink(&source, &link).unwrap();
            assert_eq!(import_card(&profile, &link), Err(ImportError::Invalid));
            assert_eq!(fs::read(&source).unwrap(), contents);
        }
        assert!(!profile.exists());
    }

    #[test]
    fn card_import_refuses_aliases_to_profile_data_and_locks() {
        let scratch = scratch("import-card-alias");
        let profile = scratch.0.join("profile");
        fs::create_dir_all(profile.join("paks")).unwrap();
        let source = scratch.0.join("physical-card.mpk");
        let expected = [0x9b; CONTROLLER_PAK_BYTES];
        fs::write(&source, expected).unwrap();
        let first = SavePaths::pak(&profile, 0);
        let second = SavePaths::pak(&profile, 1);
        for alias in [&first.data, &first.lock] {
            fs::hard_link(&source, alias).unwrap();
            assert_eq!(import_card(&profile, &source), Err(ImportError::Invalid));
            assert_eq!(fs::read(alias).unwrap(), expected);
            assert_eq!(fs::read(&source).unwrap(), expected);
            assert_eq!(fs::read_dir(profile.join("paks")).unwrap().count(), 1);
            fs::remove_file(alias).unwrap();
        }

        fs::write(&first.data, b"preserve this card").unwrap();
        fs::hard_link(&first.data, &second.lock).unwrap();
        assert_eq!(import_card(&profile, &source), Err(ImportError::Storage));
        assert_eq!(fs::read(&first.data).unwrap(), b"preserve this card");
        assert_eq!(fs::read(&second.lock).unwrap(), b"preserve this card");
        assert!(!second.data.exists());
    }

    #[test]
    fn console_saves_isolate_equal_capacity_chips_and_share_across_tv_choices() {
        use crate::{ConsoleChoices, TvChoice};
        let temp = tempfile::tempdir().unwrap();
        let profile = temp.path();
        let game = profile.join("game.z64");
        fs::write(&game, cartridge_bytes(0x50)).unwrap();
        let image = |save, tv| {
            let mut image = open_image(&game);
            image.set_console(ConsoleChoices { save, tv });
            image
        };
        let open = |image: CartridgeImage| {
            let hardware = LaunchHardware::for_play(&image, None, false).hardware;
            Progress::boot(
                image,
                &game,
                profile,
                hardware,
                NO_PAKS,
                [None; PORTS],
                42,
                &Default::default(),
            )
            .unwrap()
        };
        for (i, chip) in [SaveChip::Auto, SaveChip::FlashRam, SaveChip::FlashMx]
            .into_iter()
            .enumerate()
        {
            let (mut session, mut owner) = open(image(chip, TvChoice::Auto));
            session
                .reset_with_save(vec![i as u8; 128 * 1024].into_boxed_slice())
                .unwrap();
            owner.sync_closing(&session).unwrap();
            if chip == SaveChip::FlashRam {
                owner.copy_saves(&session, profile).unwrap();
            }
        }
        for (i, chip) in [SaveChip::Auto, SaveChip::FlashRam, SaveChip::FlashMx]
            .into_iter()
            .enumerate()
        {
            let (session, _) = open(image(chip, TvChoice::Pal));
            assert_eq!(session.save().unwrap(), vec![i as u8; 128 * 1024]);
        }
        let manual = image(SaveChip::FlashRam, TvChoice::Auto);
        let name = SavePaths::cartridge(profile, &manual).data;
        let copy = profile
            .join("Pinch64-copy-1")
            .join(name.file_name().unwrap());
        let restored = profile.join("restored");
        assert!(
            recover_cartridge(
                &restored,
                &game,
                &image(SaveChip::FlashMx, TvChoice::Auto),
                &copy,
                None
            )
            .is_err()
        );
        recover_cartridge(&restored, &game, &manual, &copy, None).unwrap();
        assert_eq!(
            fs::read(SavePaths::cartridge(&restored, &manual).data).unwrap(),
            vec![1; 128 * 1024]
        );
    }

    #[test]
    fn recovered_cartridge_cold_loads_from_a_completed_copy_through_a_dump_alias() {
        let scratch = scratch("recover-cartridge");
        let original = scratch.0.join("original");
        let profile = scratch.0.join("profile");
        let game = scratch.0.join("game.z64");
        let alternate = scratch.0.join("alternate.v64");
        let mut rom = cartridge_bytes(0x30);
        fs::write(&game, &rom).unwrap();
        for pair in rom.as_chunks_mut::<2>().0 {
            pair.reverse();
        }
        fs::write(&alternate, &rom).unwrap();

        let image = open_image(&game);
        let ordinary = SavePaths::cartridge(&original, &image).data;
        let mut expected = [0x6d; 32 * 1024];
        expected[..4].copy_from_slice(&[0xb7, 0x2c, 0x8a, 0x31]);
        expected[0x7fff] = 0x49;
        fs::create_dir_all(ordinary.parent().unwrap()).unwrap();
        fs::write(&ordinary, expected).unwrap();
        let (session, owner) = boot(&game, &original, LaunchHardware::default(), NO_PAKS).unwrap();
        assert_eq!(owner.copy_saves(&session, &scratch.0).unwrap(), 1);
        let copy = scratch.0.join("Pinch64-copy-1");
        let source = copy.join(ordinary.file_name().unwrap());
        drop((session, owner));

        let image = open_image(&alternate);
        let other = scratch.0.join("other.z64");
        rom[0x20] ^= 1;
        fs::write(&other, rom).unwrap();
        let different = open_image(&other);
        let disguised = copy.join(
            SavePaths::cartridge(&profile, &different)
                .data
                .file_name()
                .unwrap(),
        );
        fs::copy(&source, &disguised).unwrap();
        assert_eq!(
            recover_cartridge(&profile, &other, &different, &disguised, None),
            Err(RecoveryError::Invalid)
        );
        let mut damaged = expected;
        damaged[123] ^= 1;
        fs::write(&source, damaged).unwrap();
        assert_eq!(
            recover_cartridge(&profile, &alternate, &image, &source, None),
            Err(RecoveryError::Invalid)
        );
        assert!(!profile.exists());
        fs::write(&source, expected).unwrap();
        recover_cartridge(&profile, &alternate, &image, &source, None).unwrap();
        let (session, _) = boot(&game, &profile, LaunchHardware::default(), NO_PAKS).unwrap();
        assert_eq!(session.save(), Some(expected.as_slice()));
        assert_eq!(fs::read(&ordinary).unwrap(), expected);
        assert_eq!(fs::read(&source).unwrap(), expected);
        assert!(!copy.join("complete").exists());
    }

    #[test]
    fn cartridge_recovery_validates_identity_receipt_and_size_before_creating_profile() {
        let scratch = scratch("recover-invalid");
        let profile = scratch.0.join("profile");
        let game = scratch.0.join("game.z64");
        fs::write(&game, cartridge_bytes(0x30)).unwrap();
        let image = open_image(&game);
        let paths = SavePaths::cartridge(&profile, &image);
        let copy = scratch.0.join("Pinch64-copy-1");
        fs::create_dir(&copy).unwrap();
        let receipt = copy.join("complete");
        let source = copy.join(paths.data.file_name().unwrap());
        let expected = [0x43; 32 * 1024];
        fs::write(&source, expected).unwrap();

        let recover = |source: &Path| recover_cartridge(&profile, &game, &image, source, None);
        let invalid = Err(RecoveryError::Invalid);
        assert_eq!(recover(&source), invalid);
        fs::write(&receipt, b"incomplete").unwrap();
        assert_eq!(recover(&source), invalid);
        fs::write(&receipt, []).unwrap();
        assert_eq!(recover(Path::new(source.file_name().unwrap())), invalid);

        let other_image = scratch.0.join("other.z64");
        let mut other_rom = cartridge_bytes(0x30);
        other_rom[0x20] ^= 1;
        fs::write(&other_image, other_rom).unwrap();
        assert_eq!(
            recover_cartridge(
                &profile,
                &other_image,
                &open_image(&other_image),
                &source,
                None
            ),
            invalid
        );
        let no_save = scratch.0.join("no-save.z64");
        fs::write(&no_save, cartridge_bytes(0)).unwrap();
        assert_eq!(
            recover_cartridge(&profile, &no_save, &open_image(&no_save), &source, None),
            invalid
        );
        assert_eq!(fs::read(&source).unwrap(), expected);
        for length in [expected.len() - 1, expected.len() + 1] {
            let wrong_size = vec![0x72; length];
            fs::write(&source, &wrong_size).unwrap();
            assert_eq!(recover(&source), invalid);
            assert_eq!(fs::read(&source).unwrap(), wrong_size);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let moved = copy.join("moved");
            fs::rename(&source, &moved).unwrap();
            fs::write(&moved, expected).unwrap();
            symlink(&moved, &source).unwrap();
            assert_eq!(recover(&source), invalid);
            fs::remove_file(&source).unwrap();
            fs::rename(&moved, &source).unwrap();
            fs::rename(&receipt, &moved).unwrap();
            symlink(&moved, &receipt).unwrap();
            assert_eq!(recover(&source), invalid);
        }
        assert!(!profile.exists());
    }

    #[test]
    fn cartridge_recovery_refuses_an_active_owner_and_invalid_destinations() {
        let scratch = scratch("recover-occupied");
        let profile = scratch.0.join("profile");
        let game = scratch.0.join("game.z64");
        fs::write(&game, cartridge_bytes(0x30)).unwrap();
        let image = open_image(&game);
        let paths = SavePaths::cartridge(&profile, &image);
        let copy = scratch.0.join("Pinch64-copy-1");
        fs::create_dir(&copy).unwrap();
        let source = copy.join(paths.data.file_name().unwrap());
        let expected = [0x63; 32 * 1024];
        fs::write(&source, expected).unwrap();
        fs::write(copy.join("complete"), []).unwrap();
        let recover = || recover_cartridge(&profile, &game, &image, &source, None);
        let occupied = Err(RecoveryError::Occupied);

        let (_, owner) = boot(&game, &profile, LaunchHardware::default(), NO_PAKS).unwrap();
        assert_eq!(recover(), Err(RecoveryError::InUse));
        assert!(!paths.data.exists());
        drop(owner);
        fs::write(&paths.data, b"preserve malformed progress").unwrap();
        assert_eq!(recover(), occupied);
        assert_eq!(
            fs::read(&paths.data).unwrap(),
            b"preserve malformed progress"
        );
        fs::remove_file(&paths.data).unwrap();
        #[cfg(unix)]
        {
            let missing = scratch.0.join("missing.sav");
            std::os::unix::fs::symlink(&missing, &paths.data).unwrap();
            assert_eq!(recover(), occupied);
            assert_eq!(fs::read_link(&paths.data).unwrap(), missing);
            fs::remove_file(&paths.data).unwrap();
        }
        fs::create_dir_all(paths.data.with_added_extension("partial")).unwrap();
        assert_eq!(recover(), Err(RecoveryError::Storage));
        assert!(!paths.data.exists());
        assert_eq!(fs::read(&source).unwrap(), expected);
    }

    #[test]
    fn cartridge_recovery_refuses_hard_links_to_protected_files() {
        let scratch = scratch("recover-alias");
        let profile = scratch.0.join("profile");
        let game = scratch.0.join("game.z64");
        let mut rom = cartridge_bytes(0x30);
        // A valid ROM can have the same size as its save board.
        rom.resize(32 * 1024, 0);
        fs::write(&game, &rom).unwrap();
        let image = open_image(&game);
        let paths = SavePaths::cartridge(&profile, &image);
        let copy = scratch.0.join("Pinch64-copy-1");
        fs::create_dir(&copy).unwrap();
        let source = copy.join(paths.data.file_name().unwrap());
        let receipt = copy.join("complete");
        fs::write(&receipt, []).unwrap();
        let recover = || recover_cartridge(&profile, &game, &image, &source, None);
        let invalid = Err(RecoveryError::Invalid);

        fs::hard_link(&game, &source).unwrap();
        assert_eq!(recover(), invalid);
        assert!(!profile.exists());
        assert_eq!(fs::read(&game).unwrap(), rom);
        assert_eq!(fs::read(&source).unwrap(), rom);
        fs::remove_file(&source).unwrap();

        let expected = [0x93; 32 * 1024];
        fs::write(&source, expected).unwrap();
        let card = SavePaths::pak(&profile, 0);
        fs::create_dir_all(card.data.parent().unwrap()).unwrap();
        fs::hard_link(&source, &card.data).unwrap();
        assert_eq!(recover(), invalid);
        assert!(!paths.lock.exists());
        assert_eq!(fs::read(&card.data).unwrap(), expected);
        fs::remove_file(&card.data).unwrap();

        fs::create_dir_all(paths.lock.parent().unwrap()).unwrap();
        fs::hard_link(&receipt, &paths.lock).unwrap();
        assert_eq!(recover(), invalid);
        assert!(!paths.data.exists());
        assert_eq!(fs::read(&source).unwrap(), expected);
        assert!(fs::read(&receipt).unwrap().is_empty());
    }

    #[test]
    fn unmatched_save_stops_only_the_exact_image_before_opening_cards() {
        let scratch = scratch("unmatched");
        let profile = scratch.0.join("profile");
        let game = scratch.0.join("game.z64");
        let mut bytes = cartridge_bytes(0);
        fs::write(&game, &bytes).unwrap();
        let paths = SavePaths::cartridge(&profile, &open_image(&game));
        fs::create_dir_all(profile.join("saves")).unwrap();
        fs::write(&paths.data, b"keep").unwrap();
        assert!(matches!(
            boot(&game, &profile, LaunchHardware::default(), ALL_PAKS),
            Err(Problem::UnmatchedSave)
        ));
        assert!(!paths.lock.exists());
        assert!(!profile.join("paks").exists());

        // Same filename, same header, different program.
        *bytes.last_mut().unwrap() ^= 1;
        fs::write(&game, bytes).unwrap();
        let (_, progress) = boot(&game, &profile, LaunchHardware::default(), NO_PAKS).unwrap();
        assert!(progress.cartridge.is_none());
        assert_eq!(fs::read(&paths.data).unwrap(), b"keep");
    }

    #[test]
    fn alternate_dump_orders_share_one_locked_save_and_reject_wrong_size() {
        let scratch = scratch("progress");
        let profile = scratch.0.join("player");
        let z64 = scratch.0.join("same.z64");
        let v64 = scratch.0.join("alias.v64");
        // The redistributable libdragon compatibility IPL3 with a 32 KiB
        // SRAM header. The guest need not run to test save-file ownership.
        let mut bytes = cartridge_bytes(0x30);
        fs::write(&z64, &bytes).unwrap();
        for pair in bytes.as_chunks_mut::<2>().0 {
            pair.reverse();
        }
        fs::write(&v64, &bytes).unwrap();

        let standard = LaunchHardware::default();
        let expanded = LaunchHardware {
            expansion_pak: true,
            ..standard
        };
        let (_, owned) = boot(&z64, &profile, standard, NO_PAKS).unwrap();
        let owned = owned.cartridge.unwrap();
        let save = owned.path.clone();
        assert!(matches!(
            boot(&v64, &profile, expanded, NO_PAKS),
            Err(Problem::GameInUse)
        ));
        drop(owned);

        // A malformed existing file must survive an unsuccessful boot.
        for length in [0, 32767, 32769, 1 << 20] {
            let original = vec![0x5a; length];
            fs::write(&save, &original).unwrap();
            assert!(matches!(
                boot(&v64, &profile, expanded, ALL_PAKS),
                Err(Problem::SaveSize)
            ));
            assert_eq!(fs::read(&save).unwrap(), original);
            assert!(!profile.join("paks").exists());
        }

        // An exact-size independently supplied image is restored via the
        // alias, through the same session and save board.
        let expected = vec![0x55; 32 * 1024];
        fs::write(&save, &expected).unwrap();
        let (session, alias) = boot(&v64, &profile, expanded, NO_PAKS).unwrap();
        assert_eq!(alias.cartridge.unwrap().path, save);
        assert!(session.hardware().expansion_pak);
        assert_eq!(session.save(), Some(expected.as_slice()));

        // Some valid cartridges fit exactly in their board's save size.
        // Size alone cannot distinguish their contents from a save.
        let mut original = fs::read(&z64).unwrap();
        original.resize(32 * 1024, 0);
        fs::write(&z64, &original).unwrap();
        let (_, owned) = boot(&z64, &profile, standard, NO_PAKS).unwrap();
        let save = owned.cartridge.unwrap().path.clone();
        fs::hard_link(&z64, &save).unwrap();
        assert!(matches!(
            boot(&z64, &profile, standard, NO_PAKS),
            Err(Problem::ReadSave)
        ));
        assert!(fs::read(&z64).unwrap() == original);
        #[cfg(unix)]
        {
            fs::remove_file(&save).unwrap();
            std::os::unix::fs::symlink(&z64, &save).unwrap();
            assert!(matches!(
                boot(&z64, &profile, standard, NO_PAKS),
                Err(Problem::ReadSave)
            ));
            assert!(fs::read(&z64).unwrap() == original);
        }
    }

    #[test]
    fn controller_pak_is_shared_in_a_profile_and_refuses_a_second_writer() {
        let scratch = scratch("controller-pak");
        let game = scratch.0.join("game.z64");
        let other_game = scratch.0.join("other.z64");
        let profile = scratch.0.join("profile");
        let mut bytes = cartridge_bytes(0x00);
        bytes.resize(CONTROLLER_PAK_BYTES, 0);
        fs::write(&game, &bytes).unwrap();
        *bytes.last_mut().unwrap() = 1;
        fs::write(&other_game, bytes).unwrap();
        fs::create_dir_all(profile.join("paks")).unwrap();
        let path = profile.join("paks/controller-1.mpk");
        fs::write(&path, b"keep this malformed card").unwrap();
        let hardware = LaunchHardware::default();
        assert!(matches!(
            boot(&game, &profile, hardware, FIRST_PAK),
            Err(Problem::ReadControllerPak)
        ));
        assert_eq!(fs::read(&path).unwrap(), b"keep this malformed card");

        let expected = [0x71; CONTROLLER_PAK_BYTES];
        fs::write(&path, expected).unwrap();
        let (session, owner) = boot(&game, &profile, hardware, FIRST_PAK).unwrap();
        assert!(session.save().is_none());
        assert_eq!(session.controller_pak(), Some(&expected));
        assert!(matches!(
            boot(&other_game, &profile, hardware, FIRST_PAK),
            Err(Problem::ControllerPakInUse)
        ));
        drop(owner);
        let (reopened, _) = boot(&other_game, &profile, hardware, FIRST_PAK).unwrap();
        assert_eq!(reopened.controller_pak(), Some(&expected));

        fs::remove_file(&path).unwrap();
        fs::hard_link(&game, &path).unwrap();
        let game_bytes = fs::read(&game).unwrap();
        assert!(matches!(
            boot(&game, &profile, hardware, FIRST_PAK),
            Err(Problem::ReadSave)
        ));
        assert_eq!(fs::read(&game).unwrap(), game_bytes);

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let unrelated = scratch.0.join("other-game.sav");
            let original = [0x55; CONTROLLER_PAK_BYTES];
            fs::write(&unrelated, original).unwrap();
            fs::remove_file(&path).unwrap();
            symlink(&unrelated, &path).unwrap();
            assert!(matches!(
                boot(&game, &profile, hardware, FIRST_PAK),
                Err(Problem::ReadControllerPak)
            ));
            assert_eq!(fs::read(&unrelated).unwrap(), original);

            fs::remove_file(&path).unwrap();
            fs::write(&path, expected).unwrap();
            let (_, mut owner) = boot(&game, &profile, hardware, FIRST_PAK).unwrap();
            fs::remove_file(&path).unwrap();
            symlink(&unrelated, &path).unwrap();
            let mut pending = expected;
            pending[0x7fe0] += 1;
            assert!(matches!(
                owner.controller_paks[0]
                    .as_mut()
                    .unwrap()
                    .file
                    .sync(Some(&pending)),
                Err(FileFailure::Write(WriteStateError::BeforeReplacement(_)))
            ));
            assert!(fs::symlink_metadata(&path).unwrap().is_symlink());
            assert_eq!(fs::read(&unrelated).unwrap(), original);
        }
    }

    #[test]
    fn explicit_copies_preserve_external_and_pending_bytes_without_reusing_names() {
        let scratch = scratch("save-copies");
        let game = scratch.0.join("game.z64");
        fs::write(&game, cartridge_bytes(0x30)).unwrap();
        let profile = scratch.0.join("profile");
        let (mut session, mut progress) =
            boot(&game, &profile, LaunchHardware::default(), ALL_PAKS).unwrap();
        let save = progress.cartridge.as_ref().unwrap().path.clone();
        let external = vec![0x56; 32 * 1024];
        fs::write(&save, &external).unwrap();
        let pending = vec![0x83; external.len()];
        session
            .reset_with_save(pending.clone().into_boxed_slice())
            .unwrap();
        assert_eq!(progress.sync(&session).unwrap_err().conflicts, 1);
        let destination = scratch.0.join("copies");
        assert!(progress.copy_saves(&session, &destination).is_err());
        fs::create_dir(&destination).unwrap();
        let prior = destination.join("Pinch64-copy-1");
        fs::create_dir(&prior).unwrap();
        fs::hard_link(&game, prior.join("controller-1.mpk")).unwrap();
        let image = fs::read(&game).unwrap();
        assert_eq!(progress.copy_saves(&session, &destination).unwrap(), 2);
        let copy = destination.join("Pinch64-copy-2");
        assert!(copy.join("complete.sha256").is_file());
        assert_eq!(
            fs::read(copy.join(save.file_name().unwrap())).unwrap(),
            pending
        );
        for port in 1..=4 {
            assert_eq!(
                fs::read(copy.join(format!("controller-{port}.mpk"))).unwrap(),
                [0; CONTROLLER_PAK_BYTES]
            );
        }
        assert_eq!(fs::read(&game).unwrap(), image);
        assert!(!prior.join("complete").exists());
        assert!(!prior.join("complete.sha256").exists());
        assert_eq!(progress.sync(&session).unwrap_err().conflicts, 1);
        assert_eq!(fs::read(&save).unwrap(), external);
        assert!(!profile.join("paks/controller-1.mpk").exists());
    }

    #[test]
    fn paused_changes_preserve_unsaved_media_and_transfer_the_lock_only_on_success() {
        use PakChoice::{Controller, NoPak, Rumble};
        use PakResult::{Inserted, Locked, Removed, SavePending, Unavailable, Unreadable};
        let scratch = scratch("live-pak");
        let game = scratch.0.join("game.z64");
        fs::write(&game, cartridge_bytes(0)).unwrap();
        let profile = scratch.0.join("profile");
        let path = profile.join("paks/controller-4.mpk");
        let open = || boot(&game, &profile, LaunchHardware::default(), NO_PAKS).unwrap();
        let (mut session, mut owner) = open();
        let (mut second, mut other) = open();

        assert_eq!(owner.change_pak(&mut session, 3, Controller, 3), Inserted);
        assert_eq!(other.change_pak(&mut second, 1, Controller, 3), Locked);
        assert!(second.extra_controller_pak(1).is_none());
        assert!(!path.exists());

        let bytes = [0x45; CONTROLLER_PAK_BYTES];
        assert!(session.set_extra_accessory(3, Some(Accessory::ControllerPak(Box::new(bytes)))));
        fs::create_dir(&path).unwrap();
        assert!(owner.sync(&session).is_err());
        assert_eq!(owner.change_pak(&mut session, 3, NoPak, 0), SavePending);
        assert_eq!(owner.change_pak(&mut session, 3, Rumble, 0), Unavailable);
        assert_eq!(session.extra_controller_pak(3), Some(&bytes));
        fs::remove_dir(&path).unwrap();
        assert_eq!(other.change_pak(&mut second, 1, Controller, 3), Locked);
        owner.sync(&session).unwrap();
        let foreign = [0x77; CONTROLLER_PAK_BYTES];
        fs::write(&path, foreign).unwrap();
        assert_eq!(owner.change_pak(&mut session, 3, NoPak, 0), SavePending);
        assert_eq!(owner.sync(&session).unwrap_err().conflicts, 1 << 4);
        assert_eq!(other.change_pak(&mut second, 1, Controller, 3), Locked);
        assert_eq!(session.extra_controller_pak(3), Some(&bytes));
        let aside = profile.join("external.mpk");
        fs::rename(&path, &aside).unwrap();
        owner.sync(&session).unwrap();
        assert_eq!(fs::read(&aside).unwrap(), foreign);
        fs::remove_file(&path).unwrap();
        assert_eq!(owner.change_pak(&mut session, 3, NoPak, 0), SavePending);
        owner.sync(&session).unwrap();
        assert_eq!(owner.change_pak(&mut session, 3, NoPak, 0), Removed);
        assert_eq!(fs::read(&path).unwrap(), bytes);

        assert_eq!(owner.change_pak(&mut session, 3, Rumble, 0), Inserted);
        assert_eq!(
            owner.change_pak(&mut session, 3, Controller, 3),
            Unavailable
        );
        assert_eq!(session.extra_rumble(3), Some(false));
        assert_eq!(other.change_pak(&mut second, 1, Controller, 3), Inserted);
        assert_eq!(second.extra_controller_pak(1), Some(&bytes));
        assert_eq!(other.change_pak(&mut second, 1, NoPak, 0), Removed);
        fs::write(&path, b"malformed").unwrap();
        assert_eq!(other.change_pak(&mut second, 1, Controller, 3), Unreadable);
        assert_eq!(fs::read(&path).unwrap(), b"malformed");
        fs::remove_file(&path).unwrap();
        fs::hard_link(&game, &path).unwrap();
        assert_eq!(other.change_pak(&mut second, 1, Controller, 3), Unreadable);
        assert!(second.extra_controller_pak(1).is_none());
    }

    #[test]
    fn moved_card_keeps_its_bytes_conflicts_and_copy_name() {
        use PakChoice::{Controller, NoPak};
        use PakResult::{Inserted, Removed, Unavailable};

        let scratch = scratch("moved-card");
        let game = scratch.0.join("game.z64");
        fs::write(&game, cartridge_bytes(0)).unwrap();
        let profile = scratch.0.join("profile");
        fs::create_dir_all(profile.join("paks")).unwrap();
        let first = [0x35; CONTROLLER_PAK_BYTES];
        let fourth = [0x79; CONTROLLER_PAK_BYTES];
        let first_path = profile.join("paks/controller-1.mpk");
        let fourth_path = profile.join("paks/controller-4.mpk");
        fs::write(&first_path, first).unwrap();
        fs::write(&fourth_path, fourth).unwrap();
        let (mut session, mut progress) = boot(
            &game,
            &profile,
            LaunchHardware::default(),
            [Controller, NoPak, NoPak, Controller],
        )
        .unwrap();
        assert_eq!(progress.cards(), [1, 0, 0, 4]);
        assert_eq!(session.extra_controller_pak(3), Some(&fourth));
        assert_eq!(
            progress.change_pak(&mut session, 1, Controller, 3),
            Unavailable
        );
        assert_eq!(
            progress.change_pak(&mut session, 1, Controller, PORTS),
            Unavailable
        );
        assert!(session.extra_controller_pak(1).is_none());
        assert_eq!(progress.cards(), [1, 0, 0, 4]);

        assert_eq!(progress.change_pak(&mut session, 3, NoPak, 0), Removed);
        assert_eq!(progress.cards(), [1, 0, 0, 0]);
        assert_eq!(
            progress.change_pak(&mut session, 1, Controller, 3),
            Inserted
        );
        assert_eq!(progress.cards(), [1, 4, 0, 0]);
        assert_eq!(session.controller_pak(), Some(&first));
        assert_eq!(session.extra_controller_pak(1), Some(&fourth));
        assert!(session.extra_controller_pak(3).is_none());

        let pending = [0x52; CONTROLLER_PAK_BYTES];
        assert!(session.set_extra_accessory(1, Some(Accessory::ControllerPak(Box::new(pending)))));
        let external = [0x66; CONTROLLER_PAK_BYTES];
        fs::write(&fourth_path, external).unwrap();
        let failure = progress.sync(&session).unwrap_err();
        assert_eq!(failure.conflicts, 1 << 4);
        assert_eq!(failure.status, WriteStatus::default());
        assert_eq!(fs::read(&fourth_path).unwrap(), external);

        assert_eq!(progress.copy_saves(&session, &scratch.0).unwrap(), 1);
        let copy = scratch.0.join("Pinch64-copy-1");
        assert!(copy.join("complete.sha256").is_file());
        assert_eq!(fs::read(copy.join("controller-1.mpk")).unwrap(), first);
        assert_eq!(fs::read(copy.join("controller-4.mpk")).unwrap(), pending);
        assert!(!copy.join("controller-2.mpk").exists());

        let aside = fourth_path.with_extension("external");
        fs::rename(&fourth_path, &aside).unwrap();
        fs::create_dir(&fourth_path).unwrap();
        let failure = progress.sync(&session).unwrap_err();
        assert_eq!(failure.conflicts, 0);
        assert_eq!(
            failure.status,
            WriteStatus {
                other: 1 << 4,
                ..WriteStatus::default()
            }
        );
        fs::remove_dir(&fourth_path).unwrap();
        progress.sync(&session).unwrap();
        assert_eq!(fs::read(&first_path).unwrap(), first);
        assert_eq!(fs::read(&fourth_path).unwrap(), pending);
        assert_eq!(fs::read(aside).unwrap(), external);
        assert!(!profile.join("paks/controller-2.mpk").exists());
    }

    #[test]
    fn extra_pak_owners_are_independent_and_released_after_contention() {
        use PakChoice::{Controller, NoPak, Rumble};

        let scratch = scratch("extra-pak-owners");
        let game = scratch.0.join("game.z64");
        // Increment the last block through Joybus channel 3, then loop.
        let mut code = guest::count_pak(3, 0xe00, 0xf00);
        code.extend([0x1000_ffff, 0]);
        code.resize((0xe00 - 0x400) / 4, 0);
        code.extend(guest::pak_counter_frames(3));
        let mut image = guest::rom(code);
        image[0x3f] = 0; // no cartridge save competing for the lock
        fs::write(&game, image).unwrap();
        let profile = scratch.0.join("profile");
        let hardware = LaunchHardware::default();
        let (first, _first_owner) = boot(
            &game,
            &profile,
            hardware,
            [Controller, Rumble, NoPak, NoPak],
        )
        .unwrap();
        let fourth_pak = [NoPak, NoPak, Rumble, Controller];
        let (mut fourth, mut fourth_owner) = boot(&game, &profile, hardware, fourth_pak).unwrap();
        let zeroed = [0; CONTROLLER_PAK_BYTES];
        assert_eq!(first.controller_pak(), Some(&zeroed));
        assert_eq!(first.extra_rumble(1), Some(false));
        assert!(first.extra_controller_pak(3).is_none());
        assert!(fourth.controller_pak().is_none());
        assert_eq!(fourth.extra_rumble(2), Some(false));
        assert_eq!(fourth.extra_controller_pak(3), Some(&zeroed));
        fourth_owner.sync(&fourth).unwrap();
        assert!(!profile.join("paks/controller-4.mpk").exists());
        assert!(!profile.join("paks/controller-2.lock").exists());
        assert!(!profile.join("paks/controller-3.lock").exists());

        assert!(matches!(
            boot(
                &game,
                &profile,
                hardware,
                [NoPak, Controller, Controller, Controller]
            ),
            Err(Problem::ControllerPakInUse)
        ));
        let (second_and_third, _owner) = boot(
            &game,
            &profile,
            hardware,
            [NoPak, Controller, Controller, NoPak],
        )
        .unwrap();
        assert_eq!(second_and_third.extra_controller_pak(1), Some(&zeroed));
        assert_eq!(second_and_third.extra_controller_pak(2), Some(&zeroed));
        assert!(!profile.join("paks/controller-2.mpk").exists());
        assert!(!profile.join("paks/controller-3.mpk").exists());

        let snapshot = fourth.snapshot().unwrap();
        assert!(snapshot.matches_controller_paks(&fourth));
        let mut updated = [0; CONTROLLER_PAK_BYTES];
        updated[0x7fe0] = 1;
        for _ in 0..4 {
            let neutral = pinch64_core::ControllerState::default();
            let field = fourth.run_field_with_controllers(neutral, [None, None, Some(neutral)]);
            assert!(
                !matches!(field, pinch64_host::CartridgeField::Halted(_)),
                "{field:?}"
            );
            if !snapshot.matches_controller_paks(&fourth) {
                break;
            }
        }
        assert!(!snapshot.matches_controller_paks(&fourth));
        fourth_owner.sync(&fourth).unwrap();
        assert_eq!(
            fs::read(profile.join("paks/controller-4.mpk")).unwrap(),
            updated
        );
        drop(fourth_owner);
        let (fourth, _fourth_owner) = boot(&game, &profile, hardware, fourth_pak).unwrap();
        assert_eq!(fourth.extra_controller_pak(3), Some(&updated));
    }

    #[test]
    fn extra_pak_data_and_lock_aliases_are_rejected_before_opening_any_media() {
        let scratch = scratch("extra-pak-aliases");
        let game = scratch.0.join("game.z64");
        let original_game = cartridge_bytes(0x30);
        fs::write(&game, &original_game).unwrap();
        let profile = scratch.0.join("profile");
        let paks = profile.join("paks");
        fs::create_dir_all(&paks).unwrap();
        let second = paks.join("controller-2.mpk");
        let second_bytes = [0x57; CONTROLLER_PAK_BYTES];
        fs::write(&second, second_bytes).unwrap();
        let fourth = paks.join("controller-4.mpk");
        let fourth_lock = paks.join("controller-4.lock");
        let hardware = LaunchHardware::default();

        for (source, alias) in [
            (&second, &fourth),
            (&second, &fourth_lock),
            (&game, &fourth_lock),
        ] {
            fs::hard_link(source, alias).unwrap();
            assert!(matches!(
                boot(&game, &profile, hardware, ALL_PAKS),
                Err(Problem::ReadSave)
            ));
            assert!(!profile.join("saves").exists());
            assert!(!paks.join("controller-1.lock").exists());
            assert_eq!(fs::read(&second).unwrap(), second_bytes);
            assert_eq!(fs::read(&game).unwrap(), original_game);
            fs::remove_file(alias).unwrap();
        }

        fs::create_dir(&fourth_lock).unwrap();
        assert!(matches!(
            boot(&game, &profile, hardware, ALL_PAKS),
            Err(Problem::ReadControllerPak)
        ));
        assert!(!profile.join("saves").exists());
        assert!(!paks.join("controller-1.lock").exists());
        assert!(fourth_lock.is_dir());
    }

    #[test]
    fn sync_saves_each_changed_medium_and_retries_failed_writes() {
        let scratch = scratch("extra-pak-sync");
        let game = scratch.0.join("game.z64");
        fs::write(&game, cartridge_bytes(0x30)).unwrap();
        let profile = scratch.0.join("profile");
        let hardware = LaunchHardware::default();
        let (mut session, mut progress) = boot(&game, &profile, hardware, ALL_PAKS).unwrap();
        let save_path = progress.cartridge.as_ref().unwrap().path.clone();
        let pak_paths = [
            profile.join("paks/controller-1.mpk"),
            profile.join("paks/controller-2.mpk"),
            profile.join("paks/controller-3.mpk"),
            profile.join("paks/controller-4.mpk"),
        ];
        progress.sync(&session).unwrap();
        assert!(!save_path.exists());
        assert!(pak_paths.iter().all(|path| !path.exists()));

        let cart_bytes = vec![0xe1; 32 * 1024];
        let cards = [0x41, 0x42, 0x43, 0x44];
        session
            .reset_with_media(
                Some(cart_bytes.clone().into_boxed_slice()),
                Some(Accessory::ControllerPak(Box::new(
                    [cards[0]; CONTROLLER_PAK_BYTES],
                ))),
            )
            .unwrap();
        for (port, &byte) in cards.iter().enumerate().skip(1) {
            assert!(session.set_extra_accessory(
                port,
                Some(Accessory::ControllerPak(Box::new(
                    [byte; CONTROLLER_PAK_BYTES]
                )))
            ));
        }

        // Both failures must leave the other Pak files available and current.
        fs::create_dir(&save_path).unwrap();
        fs::create_dir(&pak_paths[2]).unwrap();
        assert!(matches!(
            progress.sync(&session),
            Err(SyncFailure {
                write: Some(WriteStateError::BeforeReplacement(_)),
                conflicts: 0,
                status: WriteStatus {
                    other: 0b01001,
                    full: 0,
                    unconfirmed: 0
                },
            })
        ));
        for port in [0, 1, 3] {
            assert_eq!(
                fs::read(&pak_paths[port]).unwrap(),
                [cards[port]; CONTROLLER_PAK_BYTES]
            );
        }

        fs::remove_dir(&save_path).unwrap();
        fs::remove_dir(&pak_paths[2]).unwrap();
        progress.sync(&session).unwrap();
        assert_eq!(fs::read(&save_path).unwrap(), cart_bytes);
        assert_eq!(
            fs::read(&pak_paths[2]).unwrap(),
            [cards[2]; CONTROLLER_PAK_BYTES]
        );
        drop(progress);

        let (reopened, _progress) = boot(&game, &profile, hardware, ALL_PAKS).unwrap();
        assert_eq!(reopened.save(), Some(cart_bytes.as_slice()));
        assert_eq!(
            reopened.controller_pak(),
            Some(&[cards[0]; CONTROLLER_PAK_BYTES])
        );
        for (port, &byte) in cards.iter().enumerate().skip(1) {
            assert_eq!(
                reopened.extra_controller_pak(port),
                Some(&[byte; CONTROLLER_PAK_BYTES])
            );
        }
    }

    /// A cartridge whose header extension declares a Joybus clock and no save.
    fn clock_game(scratch: &Scratch) -> (PathBuf, PathBuf) {
        let game = scratch.0.join("game.z64");
        fs::write(&game, cartridge_bytes(0x01)).unwrap();
        (game, scratch.0.join("profile"))
    }

    fn clock_path(profile: &Path, game: &Path) -> PathBuf {
        SavePaths::clock(profile, &open_image(game)).data
    }

    fn stopped_clock() -> pinch64_core::CartridgeClock {
        pinch64_core::CartridgeClock {
            control: [0x00, 0x04, 0, 0, 0, 0, 0, 0],
            block1: [1, 2, 3, 4, 5, 6, 7, 8],
            time: [0x00, 0x00, 0x12, 0x15, 0x06, 0x12, 0x26, 0x01],
            ..Default::default()
        }
    }

    #[test]
    fn a_new_clock_starts_at_local_time_and_its_file_follows_guest_changes() {
        let scratch = scratch("clock-new");
        let (game, profile) = clock_game(&scratch);
        let path = clock_path(&profile, &game);
        let start = cartridge_clock::mount(None, Some(WallClock::now())).unwrap();
        let before = unix_now();
        let (mut session, mut progress) =
            boot(&game, &profile, LaunchHardware::default(), NO_PAKS).unwrap();
        assert!(!path.exists());
        // The first sync writes the new file.
        progress.sync(&session).unwrap();
        let after = unix_now();
        let first = fs::read(&path).unwrap();
        let clock = cartridge_clock::mount(Some(&first), None).unwrap();
        assert!((0..=after - before + 2).any(|seconds| start.advanced(seconds).time == clock.time));
        let written = u64::from_be_bytes(first[24..].try_into().unwrap());
        assert!((before..=after).contains(&written));

        // Time alone does not rewrite it, however far the guest's clock
        // has counted; a guest change to block 1 does.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        assert!(session.set_cartridge_clock(clock.advanced(5)));
        progress.sync(&session).unwrap();
        assert_eq!(fs::read(&path).unwrap(), first);
        let changed = pinch64_core::CartridgeClock {
            block1: [9; 8],
            ..session.cartridge_clock().unwrap()
        };
        assert!(session.set_cartridge_clock(changed));
        progress.sync(&session).unwrap();
        let second = fs::read(&path).unwrap();
        assert_eq!(second[8..16], [9; 8]);

        // Closing writes the current time.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        progress.sync_closing(&session).unwrap();
        let closed = fs::read(&path).unwrap();
        assert!(
            u64::from_be_bytes(closed[24..].try_into().unwrap())
                > u64::from_be_bytes(second[24..].try_into().unwrap())
        );
    }

    #[test]
    fn a_written_clock_counts_the_time_between_launches_unless_stopped() {
        let scratch = scratch("clock-reopen");
        let (game, profile) = clock_game(&scratch);
        let path = clock_path(&profile, &game);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let running = pinch64_core::CartridgeClock {
            control: [0; 8],
            ..stopped_clock()
        };
        let before = unix_now();
        fs::write(&path, cartridge_clock::file(&running, before - 90_061)).unwrap();
        let (session, progress) =
            boot(&game, &profile, LaunchHardware::default(), NO_PAKS).unwrap();
        let after = unix_now();
        let clock = session.cartridge_clock().unwrap();
        assert_eq!(clock.block1, running.block1);
        assert!(
            (90_061..=90_061 + after - before + 1)
                .any(|seconds| running.advanced(seconds).time == clock.time)
        );
        drop((session, progress));

        let stopped = stopped_clock();
        fs::write(&path, cartridge_clock::file(&stopped, before - 90_061)).unwrap();
        let (session, mut progress) =
            boot(&game, &profile, LaunchHardware::default(), NO_PAKS).unwrap();
        assert_eq!(session.cartridge_clock(), Some(stopped));
        progress.sync_closing(&session).unwrap();
        let closed = fs::read(&path).unwrap();
        assert_eq!(closed[..24], cartridge_clock::file(&stopped, 0)[..24]);
        // A second session cannot take the same clock file.
        assert_eq!(
            boot(&game, &profile, LaunchHardware::default(), NO_PAKS).err(),
            Some(Problem::GameInUse)
        );
    }

    #[test]
    fn a_clock_file_of_the_wrong_size_is_left_alone() {
        let scratch = scratch("clock-size");
        let (game, profile) = clock_game(&scratch);
        let path = clock_path(&profile, &game);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, [7; 31]).unwrap();
        let (session, mut progress) =
            boot(&game, &profile, LaunchHardware::default(), NO_PAKS).unwrap();
        // The clock starts at local time, unsaved.
        let start = cartridge_clock::mount(None, Some(WallClock::now())).unwrap();
        let booted = session.cartridge_clock().unwrap();
        assert!((0..=2).any(|seconds| booted.advanced(seconds).time == start.time));
        progress.sync_closing(&session).unwrap();
        assert_eq!(fs::read(&path).unwrap(), [7; 31]);
    }

    #[test]
    fn a_clock_file_changed_outside_is_kept_and_does_not_block_the_session() {
        let scratch = scratch("clock-conflict");
        let (game, profile) = clock_game(&scratch);
        let path = clock_path(&profile, &game);
        let (session, mut progress) =
            boot(&game, &profile, LaunchHardware::default(), NO_PAKS).unwrap();
        progress.sync(&session).unwrap();
        let outside = cartridge_clock::file(&stopped_clock(), 1);
        fs::write(&path, outside).unwrap();
        progress.recheck_published();
        // No attempt yet: nothing changed in the guest's clock.
        progress.sync(&session).unwrap();
        let clock_conflict = |failure: SyncFailure| {
            assert_eq!(failure.conflicts, 1 << CLOCK_SLOT);
            assert_eq!(failure.status, WriteStatus::default());
            assert!(!failure.blocks());
        };
        clock_conflict(progress.sync_closing(&session).unwrap_err());
        assert_eq!(fs::read(&path).unwrap(), outside);
        // The failure stands, without another attempt, until a write succeeds.
        clock_conflict(progress.sync(&session).unwrap_err());
        fs::remove_file(&path).unwrap();
        progress.sync_closing(&session).unwrap();
        progress.sync(&session).unwrap();
        assert_eq!(fs::read(&path).unwrap().len(), CLOCK_FILE_BYTES);
    }

    #[test]
    fn a_failed_clock_write_is_reported_without_blocking() {
        let scratch = scratch("clock-write");
        let (game, profile) = clock_game(&scratch);
        let path = clock_path(&profile, &game);
        let (session, mut progress) =
            boot(&game, &profile, LaunchHardware::default(), NO_PAKS).unwrap();
        // A directory where the file goes fails before replacement.
        fs::create_dir_all(&path).unwrap();
        let failure = progress.sync(&session).unwrap_err();
        assert_eq!(failure.conflicts, 0);
        assert_eq!(failure.status.other, 1 << CLOCK_SLOT);
        assert!(!failure.blocks());
        fs::remove_dir(&path).unwrap();
        progress.sync_closing(&session).unwrap();
        assert_eq!(fs::read(&path).unwrap().len(), CLOCK_FILE_BYTES);
    }

    #[test]
    fn a_cartridge_save_and_clock_each_keep_their_file_and_lock() {
        let scratch = scratch("clock-and-save");
        let game = scratch.0.join("game.z64");
        // 32 KiB SRAM and a clock, as on the Dobutsu no Mori board.
        fs::write(&game, cartridge_bytes(0x31)).unwrap();
        let profile = scratch.0.join("profile");
        let (mut session, mut progress) =
            boot(&game, &profile, LaunchHardware::default(), NO_PAKS).unwrap();
        let sram = vec![0x5a; 32 * 1024];
        session
            .reset_with_media(Some(sram.clone().into_boxed_slice()), None)
            .unwrap();
        progress.sync_closing(&session).unwrap();
        let save = progress.cartridge.as_ref().unwrap().path.clone();
        let clock = clock_path(&profile, &game);
        assert_eq!(fs::read(&save).unwrap(), sram);
        assert_eq!(fs::read(&clock).unwrap().len(), CLOCK_FILE_BYTES);
        assert!(save.with_extension("lock").exists());
        assert!(clock.with_extension("rtc.lock").exists());
    }
}
