// SPDX-License-Identifier: GPL-3.0-or-later

//! The cartridge progress of a game played with another player. The host's
//! profile keeps it apart from ordinary progress, which this never writes,
//! and with cheats apart from that again.

use super::{FileFailure, Problem, SaveFile, SavePaths, has_history, open_problem, read_file};
use crate::player::{RoomProblem, RoomProgress, RoomStart};
use pinch64_core::CartridgeImage;
use pinch64_host::{AutoPak, AutoPakGame, CONTROLLER_PAK_BYTES, PakActivity, SaveHistory};
use std::collections::VecDeque;
use std::path::Path;
use std::{fs, io};

/// Requests after which a write that failed is tried again.
const RETRY: u32 = 600;

/// The bytes of a cartridge save or Controller Pak.
pub(crate) type Save = Box<[u8]>;

/// One progress file of a room, locked while the room exists.
pub(crate) struct Together {
    file: SaveFile,
    medium: Medium,
    /// What the game keeps, as both machines last agreed on it.
    agreed: Save,
    /// The request that first left these bytes, or zero for the starting media.
    changed: u32,
    /// A restart may have cut this change short, even before it was agreed on.
    interrupted: Option<u32>,
    /// What it became after which request since, not agreed on yet.
    ahead: VecDeque<(u32, Save)>,
    /// How many requests this followed.
    ran: u32,
    /// Requests since the last and since the first change that is not in the
    /// file yet.
    unwritten: Option<[u32; 2]>,
    failed: bool,
    /// The file is missing although it has backups, or the game can't use
    /// it, and the player chose to go on without it.
    damaged: bool,
}

/// Where a game keeps progress in a room.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Medium {
    Cartridge,
    Pak,
}

impl Medium {
    /// Requests for which a save must stand still before it is written, and
    /// after which it is written all the same. A game writes one in pieces,
    /// and can't use the file if play ends with only some of them in it. Each
    /// write also costs time that the other player waits for.
    ///
    /// Hexen paused for up to 211 requests within a save on a Pak, which took
    /// 327 in all. The limit leaves room for a second save soon after. The few
    /// games checked had no pause that long on a cartridge.
    fn waits(self) -> [u32; 2] {
        match self {
            Self::Cartridge => [30, 600],
            Self::Pak => [PakActivity::SETTLED_REQUESTS, 1200],
        }
    }
}

fn paths(profile: &Path, image: &CartridgeImage, cheats: bool, medium: Medium) -> SavePaths {
    let digest = image.sha256().map(|byte| format!("{byte:02x}")).concat();
    let cheats = if cheats { "-cheats" } else { "" };
    // The names differ without the extension, which the lock replaces.
    let (chip, end) = match medium {
        Medium::Cartridge => (super::chip_suffix(image.console().save), ".sav"),
        Medium::Pak => (String::new(), "-pak.mpk"),
    };
    SavePaths::new(
        profile
            .join("together")
            .join(format!("{digest}{cheats}{chip}{end}")),
    )
}

/// Whether a room puts a Controller Pak in controller 1: if the game keeps
/// no progress on its cartridge, or is known to need one. The player is not asked,
/// because a game that can't use it goes on without.
fn has_pak(game: AutoPakGame) -> bool {
    !game.has_save || AutoPak::for_cartridge(game.sha256)[0] == AutoPak::ControllerSave
}

/// Whether the game can go on from these bytes. A game known to need a Pak
/// can format one that it left while it wrote a note.
fn usable(digest: [u8; 32], medium: Medium, capacity: usize, bytes: &[u8]) -> bool {
    let known = AutoPak::for_cartridge(digest)[0] == AutoPak::ControllerSave;
    bytes.len() == capacity
        && (medium == Medium::Cartridge
            || !known
            || bytes
                .try_into()
                .is_ok_and(|card| AutoPak::can_mount_card(digest, card)))
}

/// Whether the game can start again now with its Pak in controller 1. Not
/// while a game known to need it writes a note there.
pub(crate) fn can_restart(
    session: &pinch64_host::CartridgeSession,
    activity: Option<&PakActivity>,
) -> bool {
    restartable(
        session.cartridge_sha256(),
        session.controller_pak(),
        activity,
    )
}

/// Copy what both machines agree on after the first `agreed` requests into a
/// new `Pinch64-together-N` folder in `parent`, and return its number. As in a
/// copy of ordinary saves, the names and the receipt let an import tell what
/// the files are.
pub(crate) fn copy(
    kept: &mut [Option<Together>; 2],
    agreed: u32,
    image: &CartridgeImage,
    parent: &Path,
) -> io::Result<u32> {
    let names = [
        SavePaths::cartridge(Path::new(""), image),
        SavePaths::pak(Path::new(""), 0),
    ];
    let mut media = Vec::new();
    for (kept, name) in kept.iter_mut().zip(&names) {
        if let Some(kept) = kept {
            kept.agree(agreed);
            media.push((name.data.as_path(), &*kept.agreed));
        }
    }
    super::write_copy(parent, "Pinch64-together", &media)
}

fn restartable(
    digest: [u8; 32],
    pak: Option<&[u8; CONTROLLER_PAK_BYTES]>,
    activity: Option<&PakActivity>,
) -> bool {
    pak.is_none_or(|pak| usable(digest, Medium::Pak, CONTROLLER_PAK_BYTES, pak))
        && !activity.is_some_and(PakActivity::awaiting_note)
}

/// One of the files and what the room starts with from it, if anything.
pub(crate) type Opened = (Together, Option<Save>);

/// Open the files for the progress of a room: of the cartridge, if the game
/// keeps any there, and of the Controller Pak, if the room has one.
pub(crate) fn open(
    progress: &RoomProgress,
    image: &CartridgeImage,
    cheats: bool,
) -> Result<[Option<Opened>; 2], Problem> {
    let own = match progress.start {
        RoomStart::Save => {
            let save = super::cartridge_copy(&progress.profile, image)?;
            Some(save.ok_or(Problem::Room(RoomProblem::NoSave))?)
        }
        RoomStart::Together | RoomStart::Beginning => None,
    };
    let open = |capacity, medium| open_medium(progress, image, cheats, capacity, medium);
    let mut cartridge = image
        .save_capacity()
        .map(|capacity| open(capacity, Medium::Cartridge))
        .transpose()?;
    if let Some(((_, start), own)) = cartridge.as_mut().zip(own) {
        *start = Some(own);
    }
    let pak = has_pak(image.into())
        .then(|| open(CONTROLLER_PAK_BYTES, Medium::Pak))
        .transpose()?;
    Ok([cartridge, pak])
}

fn open_medium(
    progress: &RoomProgress,
    image: &CartridgeImage,
    cheats: bool,
    capacity: usize,
    medium: Medium,
) -> Result<Opened, Problem> {
    let usable = |bytes: &[u8]| usable(image.sha256(), medium, capacity, bytes);
    let paths = |cheats| paths(&progress.profile, image, cheats, medium);
    let mut file = SaveFile::open(paths(cheats), capacity)
        .map_err(|error| open_problem(error, Problem::ReadSave, Problem::GameInUse))?;
    let damaged = match &file.committed {
        Some(bytes) => {
            file.history = SaveHistory::for_mounted_media(&file.path, bytes);
            !usable(bytes)
        }
        None => has_history(&file.path)
            .map_err(|error| open_problem(error, Problem::ReadSave, Problem::GameInUse))?,
    };
    let start = match progress.start {
        RoomStart::Save | RoomStart::Beginning => None,
        RoomStart::Together => {
            let ordinary = cheats.then(|| paths(false).data);
            last(&file, ordinary.as_deref(), capacity, usable).map_err(|error| {
                report_error!("read the last game together: {error}");
                Problem::Room(RoomProblem::Kept)
            })?
        }
    };
    let together = Together {
        file,
        medium,
        agreed: Box::default(),
        changed: 0,
        interrupted: None,
        ahead: VecDeque::new(),
        ran: 0,
        unwritten: None,
        failed: false,
        damaged,
    };
    Ok((together, start))
}

/// The progress to go on from. With cheats, the first time, that is a copy of
/// the `ordinary` progress without.
fn last(
    file: &SaveFile,
    ordinary: Option<&Path>,
    capacity: usize,
    usable: impl Fn(&[u8]) -> bool,
) -> io::Result<Option<Save>> {
    let kept = match (&file.committed, ordinary) {
        (Some(bytes), _) => Some(bytes.clone()),
        (None, _) if has_history(&file.path)? => return Err(lost()),
        (None, Some(ordinary)) => match read_file(ordinary, capacity) {
            Ok(bytes) => Some(bytes.into()),
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            Err(_) if has_history(ordinary)? => return Err(lost()),
            Err(_) => None,
        },
        (None, None) => None,
    };
    if kept.as_ref().is_some_and(|bytes| !usable(bytes)) {
        return Err(io::Error::other("the game can't use it"));
    }
    Ok(kept)
}

fn lost() -> io::Error {
    io::Error::other("it is missing, but its backups are not")
}

/// Move a damaged file and its backups into a folder of their own beside it.
/// New progress would replace the backups, which can be all that is left.
fn set_aside(path: &Path) -> io::Result<()> {
    let folder = (1..)
        .map(|number| path.with_added_extension(format!("damaged-{number}")))
        .find_map(|folder| match fs::create_dir(&folder) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => None,
            created => Some(created.map(|()| folder)),
        })
        .expect("some number is free")?;
    for part in [path.with_added_extension("previous"), path.to_owned()] {
        let name = part.file_name().expect("a file of the profile");
        match fs::rename(&part, folder.join(name)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                // The next try makes its own. This one goes if it is empty.
                let _ = fs::remove_dir(&folder);
                return Err(error);
            }
            _ => {}
        }
    }
    #[cfg(unix)]
    for folder in [
        folder.as_path(),
        path.parent().expect("a folder of the profile"),
    ] {
        fs::File::open(folder)?.sync_all()?;
    }
    Ok(())
}

impl Together {
    /// The game starts with this. Only what it changes from
    /// there on replaces the file.
    pub(crate) fn begin(&mut self, save: &[u8]) {
        self.agreed = save.into();
    }

    /// Look at it after a request. Both machines were the same
    /// after the first `agreed` of them.
    pub(crate) fn follow(&mut self, save: &[u8], agreed: u32) {
        self.ran += 1;
        let last = self.ahead.back().map_or(&self.agreed, |(_, save)| save);
        if **last != *save {
            self.ahead.push_back((self.ran, save.into()));
        }
        self.agree(agreed);
        let Some([still, waited]) = &mut self.unwritten else {
            return;
        };
        *still += 1;
        *waited += 1;
        let [settled, longest] = self.medium.waits();
        let due = if self.failed {
            *waited >= RETRY
        } else {
            *still >= settled || *waited >= longest
        };
        if due {
            self.write();
        }
    }

    pub(crate) fn restarted(&mut self) {
        let changed = self.ahead.back().map_or(self.changed, |(after, _)| *after);
        if self.ran - changed < super::WHOLE {
            self.interrupted = Some(changed);
        }
    }

    fn agree(&mut self, agreed: u32) {
        while let Some((after, save)) = self.ahead.pop_front_if(|(after, _)| *after <= agreed) {
            // An unfinished part can stand still after a restart. Keep the
            // whole save before it even if this part now looks whole too.
            if self.interrupted == Some(self.changed) {
                self.file.history.interrupted();
                self.interrupted = None;
            }
            // Count the unchanged requests strictly between two changes.
            // A retry can still be pending for bytes already in the file,
            // for example if syncing the directory failed after replacement.
            if self.changed != 0
                && after - self.changed > super::WHOLE
                && self.file.published
                && self.file.committed.as_deref() == Some(&self.agreed[..])
            {
                self.file.history.keep_whole(&self.file.path, &self.agreed);
            }
            self.changed = after;
            self.agreed = save;
            self.unwritten.get_or_insert_default()[0] = 0;
        }
    }

    /// Write what is agreed on and not in the file yet.
    pub(crate) fn flush(&mut self, agreed: u32) {
        self.agree(agreed);
        if self.unwritten.is_some() {
            self.write();
        }
    }

    /// Some progress is not in the file, because it can't be written.
    pub(crate) fn failed(&self) -> bool {
        self.failed
    }

    fn publish(&mut self) -> Result<(), FileFailure> {
        if self.damaged {
            set_aside(&self.file.path)?;
            self.damaged = false;
            self.file.committed = None;
            self.file.published = false;
            self.file.history = SaveHistory::default();
        }
        // A flush that returns to the file's bytes is not another quiet
        // request. Only agree() can tell how long a room save stood still.
        self.file.still = 0;
        self.file.sync(Some(&self.agreed))
    }

    fn write(&mut self) {
        match self.publish() {
            Ok(()) => {
                self.unwritten = None;
                self.failed = false;
            }
            Err(error) => {
                if !self.failed {
                    let path = self.file.path.display();
                    report_error!("write {path}: {error:?}; it is tried again");
                }
                self.unwritten = Some([0; 2]);
                self.failed = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SETTLED: u32 = 30;
    const LONGEST: u32 = 600;

    fn image() -> CartridgeImage {
        let mut rom = crate::guest::rom(vec![0x1000_ffff, 0]);
        rom[0x3c..0x40].copy_from_slice(b"ED\0\x10"); // 512 bytes of EEPROM
        CartridgeImage::from_bytes(rom).unwrap()
    }

    fn start(profile: &Path, cheats: bool) -> (Together, Option<Save>) {
        begun(profile, cheats, RoomStart::Together)
    }

    fn begun(profile: &Path, cheats: bool, start: RoomStart) -> (Together, Option<Save>) {
        let progress = RoomProgress {
            profile: profile.to_owned(),
            start,
        };
        let [cartridge, pak] = open(&progress, &image(), cheats).ok().unwrap();
        assert!(pak.is_none());
        let (mut together, save) = cartridge.unwrap();
        together.begin(save.as_deref().unwrap_or(&[0; 512]));
        (together, save)
    }

    #[test]
    fn a_pak_is_for_games_that_need_one() {
        for uses_rumble in [false, true] {
            let needs = |sha256, has_save| {
                has_pak(AutoPakGame {
                    sha256,
                    has_save,
                    uses_rumble,
                    // Extras stay with solo play, so rooms keep their Paks.
                    pak_extras: true,
                })
            };
            assert!(needs([0; 32], false));
            assert!(needs(FREE64DOOM, true));
            assert!(!needs([0; 32], true));
        }
    }

    // Free64Doom v0.23, from the table of recommendations.
    const FREE64DOOM: [u8; 32] = [
        0x0c, 0x80, 0x36, 0xb2, 0x17, 0x62, 0x28, 0xe8, 0xa9, 0xfd, 0xfc, 0xed, 0x91, 0x87, 0x99,
        0xb0, 0x73, 0xc7, 0x55, 0xab, 0x5a, 0xa7, 0x6b, 0x93, 0xdd, 0x05, 0x62, 0x45, 0xc1, 0xc3,
        0x6f, 0xbe,
    ];

    #[test]
    fn a_half_written_pak_of_a_known_game_is_not_used() {
        let known = FREE64DOOM;
        assert_eq!(AutoPak::for_cartridge(known)[0], AutoPak::ControllerSave);
        let mut card = pinch64_host::new_controller_pak(5);
        let check = |digest, card: &[u8]| usable(digest, Medium::Pak, CONTROLLER_PAK_BYTES, card);
        assert!(check(known, &card[..]) && check([0; 32], &card[..]));
        assert!(!check([0; 32], &card[1..]));
        assert!(restartable(known, Some(&card), None) && restartable(known, None, None));
        // Neither index table matches its checksum any more.
        card[0x10b] ^= 1;
        card[0x20b] ^= 1;
        assert!(!check(known, &card[..]) && check([0; 32], &card[..]));
        assert!(!restartable(known, Some(&card), None));
        assert!(restartable([0; 32], Some(&card), None));
    }

    #[test]
    fn an_empty_directory_can_be_in_the_middle_of_a_save() {
        let empty = pinch64_host::new_controller_pak(5);
        let mut written = empty.clone();
        // A one-page note with the measured game, company and WAD name.
        for table in [0x100, 0x200] {
            written[table + 11] = 1; // Page 5 ends the chain.
            written[table + 1] -= 2; // One less free (3), one more end (1).
        }
        written[0x300..0x30a].copy_from_slice(b"\0\0\0AE5\0\x05\x02\x03");
        written[0x310..0x318].copy_from_slice(&[0x1f, 0x2b, 0x1e, 0x1e, 0x1d, 0x28, 0x28, 0x26]);
        assert!(PakActivity::start([0; 32], &empty).is_none());
        let can = |card: &[u8; CONTROLLER_PAK_BYTES], activity: &PakActivity| {
            restartable(FREE64DOOM, Some(card), Some(activity))
        };
        for start in [&empty, &written] {
            let mut activity = PakActivity::start(FREE64DOOM, start).unwrap();
            assert!(can(start, &activity));
            // On the first save, or after removing an old note, the game
            // writes the data before publishing its new directory entry.
            let mut next = empty.clone();
            next[0x500] = 1;
            activity.follow(&next);
            assert!(AutoPak::can_mount_card(FREE64DOOM, &next));
            assert!(!can(&next, &activity));
            for _ in 0..299 {
                activity.follow(&next);
            }
            assert!(!can(&next, &activity));
            next[0x520] = 2;
            activity.follow(&next);
            assert!(!can(&next, &activity));
            next[..0x500].copy_from_slice(&written[..0x500]);
            activity.follow(&next);
            assert!(can(&next, &activity));

            // A similar name is not the replacement. And even the right
            // name cannot make two different allocation tables safe.
            next[0x318] = 0x31; // FREEDOOMX
            activity.follow(&next);
            assert!(AutoPak::can_mount_card(FREE64DOOM, &next));
            assert!(!can(&next, &activity));
            next[0x318] = 0;
            next[0x200..0x300].copy_from_slice(&empty[0x200..0x300]);
            activity.follow(&next);
            assert!(!can(&next, &activity));

            // Deleting without a replacement eventually allows a restart.
            activity.follow(&empty);
            for _ in 0..300 {
                assert!(!can(&empty, &activity));
                activity.follow(&empty);
            }
            assert!(can(&empty, &activity));
        }
    }

    #[test]
    fn console_room_chips_have_separate_locks_and_leave_pak_names_alone() {
        let mut game = image();
        let path = |image: &CartridgeImage, medium| paths(Path::new(""), image, true, medium);
        let auto = path(&game, Medium::Cartridge);
        let pak = path(&game, Medium::Pak);
        game.set_console(crate::ConsoleChoices {
            save: crate::SaveChip::Eeprom4k,
            ..Default::default()
        });
        let manual = path(&game, Medium::Cartridge);
        assert_ne!(auto.data, manual.data);
        assert_ne!(auto.lock, manual.lock);
        assert_eq!(pak.data, path(&game, Medium::Pak).data);
        assert!(
            manual
                .data
                .to_str()
                .unwrap()
                .ends_with("-cheats-eeprom4k.sav")
        );
    }

    #[test]
    fn a_copy_has_both_media_for_an_import() {
        let folder = tempfile::tempdir().unwrap();
        let profile = folder.path().join("profile");
        let progress = RoomProgress {
            profile: profile.clone(),
            start: RoomStart::Together,
        };
        let card = pinch64_host::new_controller_pak(5);
        let mut kept = [
            (512, Medium::Cartridge),
            (CONTROLLER_PAK_BYTES, Medium::Pak),
        ]
        .map(|(capacity, medium)| {
            let opened = open_medium(&progress, &image(), false, capacity, medium);
            opened.ok().map(|(together, _)| together)
        });
        kept[0].as_mut().unwrap().begin(&[1; 512]);
        kept[1].as_mut().unwrap().begin(&card[..]);
        // What is not agreed on yet stays out.
        for value in [2, 3] {
            kept[0].as_mut().unwrap().follow(&[value; 512], 0);
        }
        let parent = folder.path();
        assert_eq!(copy(&mut kept, 1, &image(), parent).unwrap(), 1);
        let made = parent.join("Pinch64-together-1");
        let digest = image().sha256().map(|byte| format!("{byte:02x}")).concat();
        let save = made.join(format!("{digest}.sav"));
        assert_eq!(fs::read(&save).unwrap(), [2; 512]);
        let pak = made.join("controller-1.mpk");
        assert_eq!(fs::read(&pak).unwrap(), card[..]);
        let game = folder.path().join("game.z64");
        crate::progress::recover_cartridge(&profile, &game, &image(), &save, None).unwrap();
        assert_eq!(crate::progress::import_card(&profile, &pak), Ok(1));
        // One that was cut short has no receipt.
        fs::remove_file(made.join("complete.sha256")).unwrap();
        assert!(crate::progress::import_card(&profile, &pak).is_err());
        assert!(copy(&mut [None, None], 1, &image(), parent).is_err());
    }

    #[test]
    fn a_game_can_keep_progress_on_both_media() {
        let folder = tempfile::tempdir().unwrap();
        let progress = RoomProgress {
            profile: folder.path().to_owned(),
            start: RoomStart::Together,
        };
        let open = |capacity, medium| {
            open_medium(&progress, &image(), false, capacity, medium)
                .ok()
                .unwrap()
        };
        let both = || {
            [
                open(512, Medium::Cartridge),
                open(CONTROLLER_PAK_BYTES, Medium::Pak),
            ]
        };
        for round in 1..3u8 {
            for ((mut together, start), capacity) in both().into_iter().zip([512, 0x8000]) {
                let last = start.unwrap_or_else(|| vec![0; capacity].into());
                assert_eq!(last[..], vec![round - 1; capacity]);
                together.begin(&last);
                together.follow(&vec![round; capacity], u32::MAX);
                together.flush(u32::MAX);
                assert!(!together.failed());
            }
        }
    }

    #[test]
    fn a_save_is_written_once_it_stands_still() {
        let folder = tempfile::tempdir().unwrap();
        let file = paths(folder.path(), &image(), false, Medium::Cartridge).data;
        let kept = || fs::read(&file).ok();
        let (mut together, save) = start(folder.path(), false);
        assert_eq!(save, None);
        for _ in 0..2 * LONGEST {
            together.follow(&[0; 512], u32::MAX);
        }
        together.flush(u32::MAX);
        assert_eq!(kept(), None);
        // In pieces, and only then done.
        for piece in 1..=5 {
            for _ in 0..SETTLED - 1 {
                together.follow(&[piece; 512], u32::MAX);
                assert_eq!(kept(), None);
            }
        }
        together.follow(&[5; 512], u32::MAX);
        assert_eq!(kept(), Some(vec![5; 512]));
        // One that never stands still is written now and then.
        for request in 0..LONGEST {
            assert_eq!(kept(), Some(vec![5; 512]));
            together.follow(&[10 + (request % 2) as u8; 512], u32::MAX);
        }
        assert_eq!(kept(), Some(vec![11; 512]));
        together.follow(&[7; 512], u32::MAX);
        together.flush(u32::MAX);
        assert_eq!(kept(), Some(vec![7; 512]));
    }

    #[test]
    fn a_pak_save_with_long_pauses_is_written_once_it_is_whole() {
        // The requests after which Hexen changed its Controller Pak: a first
        // save, and a second over it. Each ends with its last change. The first
        // had 16 changes from 2771 to 2791, here one after another.
        let first = [2683, 2684].into_iter().chain(2771..=2786).chain([3002]);
        let second = [
            5009, 5010, 5011, 5016, 5017, 5018, 5019, 5020, 5021, 5022, 5023, 5104, 5105, 5106,
            5107, 5109, 5110, 5111, 5112, 5114, 5115, 5117, 5119, 5120, 5122, 5124, 5125, 5335,
        ];
        let changes: Vec<u32> = first.chain(second).collect();
        let whole = [3002, 5335];
        let folder = tempfile::tempdir().unwrap();
        let progress = RoomProgress {
            profile: folder.path().to_owned(),
            start: RoomStart::Together,
        };
        let opened = open_medium(
            &progress,
            &image(),
            false,
            CONTROLLER_PAK_BYTES,
            Medium::Pak,
        );
        let (mut together, _) = opened.ok().unwrap();
        let file = paths(folder.path(), &image(), false, Medium::Pak).data;
        let card = |change: u32| {
            let mut card = vec![0; CONTROLLER_PAK_BYTES];
            card[..4].copy_from_slice(&change.to_be_bytes());
            card
        };
        together.begin(&card(0));
        let (mut now, mut written) = (0, Vec::new());
        for request in 1..=6000 {
            if changes.contains(&request) {
                now = request;
            }
            together.follow(&card(now), u32::MAX);
            if let Ok(bytes) = fs::read(&file) {
                let version = u32::from_be_bytes(bytes[..4].try_into().unwrap());
                if written.last() != Some(&version) {
                    written.push(version);
                }
            }
        }
        assert_eq!(written, whole);

        // One that never stands still is written now and then, and what
        // there is as the room ends.
        let kept = || fs::read(&file).unwrap()[..4].to_vec();
        for request in 6001..=7201u32 {
            together.follow(&card(request), u32::MAX);
            let version = if request < 7200 { 5335 } else { 7200 };
            assert_eq!(kept(), u32::to_be_bytes(version), "after {request}");
        }
        together.flush(u32::MAX);
        assert_eq!(kept(), 7201u32.to_be_bytes());
    }

    #[test]
    fn pauses_during_a_second_pak_save_leave_the_first_in_history() {
        let folder = tempfile::tempdir().unwrap();
        let progress = RoomProgress {
            profile: folder.path().to_owned(),
            start: RoomStart::Together,
        };
        let open = || {
            open_medium(
                &progress,
                &image(),
                false,
                CONTROLLER_PAK_BYTES,
                Medium::Pak,
            )
            .ok()
            .unwrap()
        };
        let (mut together, start) = open();
        assert!(start.is_none());
        let path = paths(folder.path(), &image(), false, Medium::Pak).data;
        let mut card = pinch64_host::new_controller_pak(5);
        together.begin(&card[..]);

        // Give a save earned in this room the same quiet interval as in
        // the trace above. There is no older file from before the room.
        card[0x1000] = 1;
        let first = card.clone();
        let quiet: u32 = 5009 - 3002;
        for request in 1..=quiet {
            together.follow(&card[..], request.saturating_sub(3));
        }
        assert!(fs::read(&path).unwrap() == first[..]);

        // A pause or wait for a peer publishes even an unfinished part.
        // End during the replacement, before a fifth part is confirmed.
        for part in 1..=4 {
            card[0x1000] = 1 + part as u8;
            together.follow(&card[..], quiet + part - 1);
            together.flush(quiet + part);
            assert!(!together.failed());
            assert!(fs::read(&path).unwrap() == card[..]);
        }
        let last = card.clone();
        card[0x1000] = 6;
        together.follow(&card[..], quiet + 4);
        together.flush(quiet + 4);
        drop(together);
        let (_next, start) = open();
        assert!(start.unwrap()[..] == last[..]);
        let copy = path
            .with_added_extension("previous")
            .join(pinch64_host::previous_save_name(&first[..]));
        assert!(fs::read(copy).unwrap() == first[..]);
    }

    // A cartridge save first appears on one request, then stands still
    // for this many more. A wait commits even a single request.
    fn save_and_wait(together: &mut Together, byte: u8, unchanged: u32) {
        for _ in 0..=unchanged {
            together.follow(&[byte; 512], u32::MAX);
        }
        together.flush(u32::MAX);
        assert!(!together.failed());
    }

    #[test]
    fn only_confirmed_unchanged_requests_make_a_whole_save() {
        for (quiet, kept) in [(599, 1), (600, 2)] {
            let folder = tempfile::tempdir().unwrap();
            let (mut together, _) = start(folder.path(), false);
            let previous = together.file.path.with_added_extension("previous");
            let copy = |byte| previous.join(pinch64_host::previous_save_name(&[byte; 512]));

            save_and_wait(&mut together, 1, 600);
            save_and_wait(&mut together, 2, quiet);
            // The other player has not seen the next part. Its late
            // confirmation and repeated pauses add no time to 2.
            let agreed = 602 + quiet;
            for _ in 0..3 {
                together.follow(&[3; 512], agreed);
                together.flush(agreed);
            }
            together.flush(agreed + 3);
            for byte in 4..=6 {
                save_and_wait(&mut together, byte, 0);
            }
            assert_eq!(fs::read(copy(kept)).unwrap(), [kept; 512]);
            assert_eq!(fs::read_dir(&previous).unwrap().count(), 3);
        }
    }

    #[test]
    fn returning_to_the_file_or_failing_to_replace_it_is_not_standing_still() {
        let folder = tempfile::tempdir().unwrap();
        let (mut together, _) = start(folder.path(), false);
        let path = together.file.path.clone();
        let previous = path.with_added_extension("previous");
        let copy = |byte| previous.join(pinch64_host::previous_save_name(&[byte; 512]));

        save_and_wait(&mut together, 1, 600);
        save_and_wait(&mut together, 2, 0);
        // Two changes can come to agreement together, leaving nothing to write.
        for _ in 0..600 {
            let agreed = together.ran;
            together.follow(&[3; 512], agreed);
            together.follow(&[2; 512], agreed);
            together.flush(agreed + 2);
        }
        let stage = path.with_added_extension("partial");
        fs::create_dir(&stage).unwrap();
        for _ in 0..=600 {
            together.follow(&[4; 512], u32::MAX);
        }
        assert!(together.failed());
        assert_eq!(fs::read(&path).unwrap(), [2; 512]);
        fs::remove_dir(stage).unwrap();
        for byte in 5..=8 {
            save_and_wait(&mut together, byte, 0);
        }
        assert_eq!(fs::read(&path).unwrap(), [8; 512]);
        assert_eq!(fs::read(copy(1)).unwrap(), [1; 512]);
        assert_eq!(fs::read_dir(&previous).unwrap().count(), 3);
    }

    #[test]
    fn a_pending_retry_can_be_for_a_save_already_in_the_file() {
        for (pending, kept) in [(3, 1), (2, 2)] {
            let folder = tempfile::tempdir().unwrap();
            let (mut together, _) = start(folder.path(), false);
            let path = together.file.path.clone();
            let previous = path.with_added_extension("previous");
            let copy = |byte| previous.join(pinch64_host::previous_save_name(&[byte; 512]));
            save_and_wait(&mut together, 1, 600);
            save_and_wait(&mut together, 2, 0);

            let stage = path.with_added_extension("partial");
            fs::create_dir(&stage).unwrap();
            together.follow(&[3; 512], u32::MAX);
            together.flush(u32::MAX);
            assert!(together.failed());
            // Either 3 stands still but never reaches the file, or the game
            // goes back to 2 and leaves it there. Both still owe a retry.
            for _ in 0..=600 {
                together.follow(&[pending; 512], u32::MAX);
            }
            assert!(together.failed());
            assert_eq!(fs::read(&path).unwrap(), [2; 512]);

            fs::remove_dir(stage).unwrap();
            for byte in 4..=7 {
                save_and_wait(&mut together, byte, 0);
            }
            assert_eq!(fs::read(copy(kept)).unwrap(), [kept; 512]);
            assert_eq!(fs::read_dir(&previous).unwrap().count(), 3);
        }
    }

    #[test]
    fn restart_can_cut_a_save_short_even_before_the_other_player_confirms_it() {
        for lag in [0, 1] {
            let folder = tempfile::tempdir().unwrap();
            let (mut together, _) = start(folder.path(), false);
            let previous = together.file.path.with_added_extension("previous");
            let copy = |byte| previous.join(pinch64_host::previous_save_name(&[byte; 512]));

            save_and_wait(&mut together, 1, 600);
            together.follow(&[2; 512], 602 - lag);
            together.flush(602 - lag);
            together.restarted();
            // The unfinished part can sit unchanged on the title screen.
            together.flush(602);
            for _ in 0..600 {
                together.follow(&[2; 512], u32::MAX);
            }
            together.restarted();
            for byte in 3..=6 {
                save_and_wait(&mut together, byte, 0);
            }
            for byte in [1, 2, 4, 5] {
                assert_eq!(fs::read(copy(byte)).unwrap(), [byte; 512]);
            }
            assert_eq!(fs::read_dir(&previous).unwrap().count(), 4);
        }
    }

    #[test]
    fn a_pak_that_could_not_be_written_is_tried_again_as_soon_as_a_cartridge() {
        for medium in [Medium::Cartridge, Medium::Pak] {
            let folder = tempfile::tempdir().unwrap();
            let progress = RoomProgress {
                profile: folder.path().to_owned(),
                start: RoomStart::Together,
            };
            let opened = open_medium(&progress, &image(), false, 512, medium);
            let (mut together, _) = opened.ok().unwrap();
            together.begin(&[0; 512]);
            let file = paths(folder.path(), &image(), false, medium).data;
            fs::write(&file, [9; 512]).unwrap();
            together.follow(&[1; 512], u32::MAX);
            together.flush(u32::MAX);
            assert!(together.failed());
            fs::remove_file(&file).unwrap();
            for _ in 0..RETRY {
                assert!(together.failed());
                together.follow(&[1; 512], u32::MAX);
            }
            assert!(!together.failed());
            assert_eq!(fs::read(&file).unwrap(), [1; 512]);
        }
    }

    #[test]
    fn only_what_both_machines_agree_on_is_written() {
        let folder = tempfile::tempdir().unwrap();
        let file = paths(folder.path(), &image(), false, Medium::Cartridge).data;
        let kept = || fs::read(&file).ok().map(|bytes| bytes[0]);
        let (mut together, _) = start(folder.path(), false);
        // Each request leaves its own number, and what it did is known 16
        // requests later.
        let save = |request: u32| [(request % 251) as u8; 512];
        for request in 1..=LONGEST + 40 {
            together.follow(&save(request), request.saturating_sub(16));
            let written = (request > LONGEST + 15).then(|| save(LONGEST)[0]);
            assert_eq!(kept(), written, "after request {request}");
        }
        // The other one says no more.
        together.flush(LONGEST + 30);
        assert_eq!(kept(), Some(save(LONGEST + 30)[0]));
        together.flush(LONGEST + 30);
        assert_eq!(kept(), Some(save(LONGEST + 30)[0]));
        assert!(!together.failed());
    }

    #[test]
    fn a_file_that_someone_else_changed_is_left_alone() {
        let folder = tempfile::tempdir().unwrap();
        let file = paths(folder.path(), &image(), false, Medium::Cartridge).data;
        let (mut together, _) = start(folder.path(), false);
        together.follow(&[1; 512], u32::MAX);
        together.flush(u32::MAX);
        fs::write(&file, [9; 512]).unwrap();
        together.follow(&[2; 512], u32::MAX);
        together.flush(u32::MAX);
        assert!(together.failed());
        assert_eq!(fs::read(&file).unwrap(), [9; 512]);
        // It goes on trying.
        fs::write(&file, [1; 512]).unwrap();
        for _ in 0..LONGEST {
            assert!(together.failed());
            together.follow(&[2; 512], u32::MAX);
        }
        assert!(!together.failed());
        assert_eq!(fs::read(&file).unwrap(), [2; 512]);
    }

    #[test]
    fn damaged_progress_and_its_backups_are_set_aside_before_new_progress() {
        for damage in [Some(100), Some(4096), None] {
            let folder = tempfile::tempdir().unwrap();
            let file = paths(folder.path(), &image(), false, Medium::Cartridge).data;
            let previous = file.with_added_extension("previous");
            let files = |folder: &Path| -> Vec<Vec<u8>> {
                let entries = fs::read_dir(folder).unwrap();
                entries
                    .map(|entry| fs::read(entry.unwrap().path()).unwrap())
                    .collect()
            };
            let (mut together, _) = start(folder.path(), false);
            for value in [1, 2] {
                together.follow(&[value; 512], u32::MAX);
                together.flush(u32::MAX);
            }
            drop(together);
            assert_eq!(files(&previous), [[1; 512]]);
            match damage {
                Some(length) => fs::write(&file, vec![9; length]).unwrap(),
                None => fs::remove_file(&file).unwrap(),
            }
            let (mut together, save) = begun(folder.path(), false, RoomStart::Beginning);
            assert_eq!(save, None);
            // Not before there is new progress.
            together.flush(u32::MAX);
            assert!(previous.exists());
            for value in 3..8 {
                together.follow(&[value; 512], u32::MAX);
                together.flush(u32::MAX);
                assert!(!together.failed());
            }
            assert_eq!(fs::read(&file).unwrap(), [7; 512]);
            let aside = file.with_added_extension("damaged-1");
            assert_eq!(
                files(&aside.join(previous.file_name().unwrap())),
                [[1; 512]]
            );
            let damaged = fs::read(aside.join(file.file_name().unwrap())).ok();
            assert_eq!(damaged, damage.map(|length| vec![9; length]));
            assert!(!file.with_added_extension("damaged-2").exists());
        }
    }

    #[test]
    fn progress_with_cheats_starts_as_a_copy_and_stays_apart() {
        let folder = tempfile::tempdir().unwrap();
        let play = |cheats, value: u8| {
            let (mut together, save) = start(folder.path(), cheats);
            together.follow(&[value; 512], u32::MAX);
            together.flush(u32::MAX);
            save.map(|save| save[0])
        };
        assert_eq!(play(false, 1), None);
        assert_eq!(play(true, 2), Some(1));
        assert_eq!(play(false, 3), Some(1));
        assert_eq!(play(true, 4), Some(2));
        assert_eq!(play(false, 5), Some(3));
    }
}
