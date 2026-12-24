// SPDX-License-Identifier: GPL-3.0-or-later

//! The cartridge progress of a game played with another player. The host's
//! profile keeps it apart from ordinary progress, which this never writes,
//! and with cheats apart from that again.

use super::{Problem, SaveFile, SavePaths, has_history, open_problem, read_file};
use crate::player::{RoomProblem, RoomProgress, RoomStart};
use pinch64_core::CartridgeImage;
use pinch64_host::SaveHistory;
use std::io;
use std::path::Path;

/// Requests for which a save must stand still before it is written, and
/// after which it is written all the same. A game writes one in pieces, and
/// each write to the disk costs time that the other player waits for.
const SETTLED: u32 = 30;
const LONGEST: u32 = 600;

/// The bytes of a cartridge save.
type Save = Box<[u8]>;

/// The progress file of one room, locked while the room exists.
pub(crate) struct Together {
    file: SaveFile,
    /// What the game has on its cartridge, as last seen.
    seen: Save,
    /// Requests since the last and since the first change that is not in the
    /// file yet.
    unwritten: Option<[u32; 2]>,
    failed: bool,
}

fn paths(profile: &Path, image: &CartridgeImage, cheats: bool) -> SavePaths {
    let digest = image.sha256().map(|byte| format!("{byte:02x}")).concat();
    let cheats = if cheats { "-cheats" } else { "" };
    let name = format!("{digest}{cheats}.sav");
    SavePaths::new(profile.join("together").join(name))
}

/// The save that a room starts from, if any, and where its progress goes, if
/// the game keeps any on its cartridge.
pub(crate) fn open(
    progress: &RoomProgress,
    image: &CartridgeImage,
    cheats: bool,
) -> Result<(Option<Together>, Option<Save>), Problem> {
    let profile = &progress.profile;
    let own = match progress.start {
        RoomStart::Save => {
            let save = super::cartridge_copy(profile, image)?;
            Some(save.ok_or(Problem::Room(RoomProblem::NoSave))?)
        }
        RoomStart::Together | RoomStart::Beginning => None,
    };
    let Some(capacity) = image.save_capacity() else {
        return Ok((None, None));
    };
    let unreadable = Problem::Room(RoomProblem::Kept);
    let mut file = SaveFile::open(paths(profile, image, cheats), capacity)
        .map_err(|error| open_problem(error, unreadable, Problem::GameInUse))?;
    if let Some(bytes) = &file.committed {
        file.history = SaveHistory::for_mounted_media(&file.path, bytes);
    }
    let start = match progress.start {
        RoomStart::Save => own,
        RoomStart::Beginning => None,
        RoomStart::Together => last(profile, image, &file, cheats, capacity).map_err(|error| {
            report_error!("read the last game together: {error}");
            Problem::Room(RoomProblem::Kept)
        })?,
    };
    let together = Together {
        file,
        seen: Box::default(),
        unwritten: None,
        failed: false,
    };
    Ok((Some(together), start))
}

/// The progress to go on from. With cheats, the first time, that is a copy of
/// the progress without.
fn last(
    profile: &Path,
    image: &CartridgeImage,
    file: &SaveFile,
    cheats: bool,
    capacity: usize,
) -> io::Result<Option<Save>> {
    let ordinary = paths(profile, image, false).data;
    let kept = match &file.committed {
        Some(bytes) => Some(bytes.clone()),
        None if has_history(&file.path)? => return Err(lost()),
        None if cheats => match read_file(&ordinary, capacity) {
            Ok(bytes) => Some(bytes.into()),
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            Err(_) if has_history(&ordinary)? => return Err(lost()),
            Err(_) => None,
        },
        None => None,
    };
    if kept.as_ref().is_some_and(|bytes| bytes.len() != capacity) {
        return Err(io::Error::other("the game can't use it"));
    }
    Ok(kept)
}

fn lost() -> io::Error {
    io::Error::other("it is missing, but its backups are not")
}

impl Together {
    /// The game starts with this on its cartridge. Only what it changes from
    /// there on replaces the file.
    pub(crate) fn begin(&mut self, save: &[u8]) {
        self.seen = save.into();
    }

    /// Look at the cartridge after a request.
    pub(crate) fn follow(&mut self, save: &[u8]) {
        if *self.seen != *save {
            self.seen = save.into();
            self.unwritten.get_or_insert_default()[0] = 0;
        }
        let Some([still, waited]) = &mut self.unwritten else {
            return;
        };
        *still += 1;
        *waited += 1;
        // One that failed is tried again now and then.
        if (*still >= SETTLED && !self.failed) || *waited >= LONGEST {
            self.write();
        }
    }

    /// Write what is not in the file yet.
    pub(crate) fn flush(&mut self) {
        if self.unwritten.is_some() {
            self.write();
        }
    }

    /// Some progress is not in the file, because it can't be written.
    pub(crate) fn failed(&self) -> bool {
        self.failed
    }

    fn write(&mut self) {
        match self.file.sync(Some(&self.seen)) {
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
    use std::fs;

    fn image() -> CartridgeImage {
        let mut rom = crate::guest::rom(vec![0x1000_ffff, 0]);
        rom[0x3c..0x40].copy_from_slice(b"ED\0\x10"); // 512 bytes of EEPROM
        CartridgeImage::from_bytes(rom).unwrap()
    }

    fn start(profile: &Path, cheats: bool) -> (Together, Option<Save>) {
        let progress = RoomProgress {
            profile: profile.to_owned(),
            start: RoomStart::Together,
        };
        let (together, save) = open(&progress, &image(), cheats).ok().unwrap();
        let mut together = together.unwrap();
        together.begin(save.as_deref().unwrap_or(&[0; 512]));
        (together, save)
    }

    #[test]
    fn a_save_is_written_once_it_stands_still() {
        let folder = tempfile::tempdir().unwrap();
        let file = paths(folder.path(), &image(), false).data;
        let kept = || fs::read(&file).ok();
        let (mut together, save) = start(folder.path(), false);
        assert_eq!(save, None);
        for _ in 0..2 * LONGEST {
            together.follow(&[0; 512]);
        }
        together.flush();
        assert_eq!(kept(), None);
        // In pieces, and only then done.
        for piece in 1..=5 {
            for _ in 0..SETTLED - 1 {
                together.follow(&[piece; 512]);
                assert_eq!(kept(), None);
            }
        }
        together.follow(&[5; 512]);
        assert_eq!(kept(), Some(vec![5; 512]));
        // One that never stands still is written now and then.
        for request in 0..LONGEST {
            assert_eq!(kept(), Some(vec![5; 512]));
            together.follow(&[10 + (request % 2) as u8; 512]);
        }
        assert_eq!(kept(), Some(vec![11; 512]));
        together.follow(&[7; 512]);
        together.flush();
        assert_eq!(kept(), Some(vec![7; 512]));
    }

    #[test]
    fn a_file_that_someone_else_changed_is_left_alone() {
        let folder = tempfile::tempdir().unwrap();
        let file = paths(folder.path(), &image(), false).data;
        let (mut together, _) = start(folder.path(), false);
        together.follow(&[1; 512]);
        together.flush();
        fs::write(&file, [9; 512]).unwrap();
        together.follow(&[2; 512]);
        together.flush();
        assert!(together.failed());
        assert_eq!(fs::read(&file).unwrap(), [9; 512]);
        // It goes on trying.
        fs::write(&file, [1; 512]).unwrap();
        for _ in 0..LONGEST {
            assert!(together.failed());
            together.follow(&[2; 512]);
        }
        assert!(!together.failed());
        assert_eq!(fs::read(&file).unwrap(), [2; 512]);
    }

    #[test]
    fn progress_with_cheats_starts_as_a_copy_and_stays_apart() {
        let folder = tempfile::tempdir().unwrap();
        let play = |cheats, value: u8| {
            let (mut together, save) = start(folder.path(), cheats);
            together.follow(&[value; 512]);
            together.flush();
            save.map(|save| save[0])
        };
        assert_eq!(play(false, 1), None);
        assert_eq!(play(true, 2), Some(1));
        assert_eq!(play(false, 3), Some(1));
        assert_eq!(play(true, 4), Some(2));
        assert_eq!(play(false, 5), Some(3));
    }
}
