// SPDX-License-Identifier: GPL-3.0-or-later

//! Ordinary progress in a private Android profile. The picker
//! grants read access to the game only. Never derive a destination from it.

use pinch64_host::{
    AutoPak, CONTROLLER_PAK_BYTES, ControllerPak, GameCardOwner, PakActivity, SaveHistory,
    SaveLock, WriteStateError, check_output_paths,
};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

pub(super) struct Progress {
    path: PathBuf,
    lock: SaveLock,
    history: SaveHistory,
    // None until the machine supplies a fresh board or we mount a file.
    confirmed: Option<Box<[u8]>>,
    published: bool,
    retry: bool,
    // None during an unpublished card mutation. Returning to the old
    // bytes starts a fresh streak at zero, unless they already settled.
    unchanged_requests: Option<u32>,
}

fn existing(path: &Path, size: usize) -> io::Result<Option<Box<[u8]>>> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            // History can appear after a blank mount. Publishing a first
            // save over it would let later writes prune a recovery copy.
            return match fs::symlink_metadata(path.with_added_extension("previous")) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e),
                Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
            };
        }
        Ok(info) if !info.is_file() => return Err(io::ErrorKind::InvalidData.into()),
        result => result?,
    };
    let mut bytes = Vec::new();
    File::open(path)?
        .take(size as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() != size {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Some(bytes.into_boxed_slice()))
}

impl Progress {
    pub(super) fn require_no_cartridge_progress(root: &Path, digest: [u8; 32]) -> io::Result<()> {
        let save = destination(root, digest, "sav");
        for path in [&save, &save.with_added_extension("previous")] {
            match fs::symlink_metadata(path) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
                Ok(_) => return Err(io::ErrorKind::AlreadyExists.into()),
            }
        }
        Ok(())
    }

    pub(super) fn open(root: &Path, digest: [u8; 32], size: usize) -> io::Result<Self> {
        Self::acquire(destination(root, digest, "sav"), size)
    }

    fn acquire(path: PathBuf, size: usize) -> io::Result<Self> {
        let lock_path = path.with_added_extension("lock");
        match fs::symlink_metadata(&lock_path) {
            Ok(info) if !info.is_file() => return Err(io::ErrorKind::InvalidData.into()),
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(lock_path)?;
        let lock = SaveLock::acquire(lock)?;
        let confirmed = existing(&path, size)?;
        let history = if let Some(bytes) = &confirmed {
            SaveHistory::for_mounted_media(&path, bytes)
        } else {
            SaveHistory::default()
        };
        Ok(Self {
            path,
            lock,
            history,
            published: confirmed.is_some(),
            confirmed,
            retry: false,
            unchanged_requests: Some(0),
        })
    }

    pub(super) fn mounted(&self) -> Option<Box<[u8]>> {
        self.confirmed.clone()
    }

    pub(super) fn baseline(&mut self, blank: &[u8]) {
        self.confirmed.get_or_insert_with(|| blank.into());
    }

    fn check_destination(&self, size: usize) -> io::Result<()> {
        let disk = fs::symlink_metadata(self.path.with_added_extension("lock"))?;
        let locked = self.lock.file().metadata()?;
        if !disk.is_file() || !locked.is_file() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if (disk.dev(), disk.ino()) != (locked.dev(), locked.ino()) {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
        }
        let previous = self.confirmed.as_deref().filter(|_| self.published);
        if existing(&self.path, size)?.as_deref() != previous {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        Ok(())
    }

    pub(super) fn commit(&mut self, bytes: &[u8], closing: bool) -> io::Result<()> {
        let changed = self.confirmed.as_deref() != Some(bytes);
        if !changed && !self.retry && !closing {
            self.unchanged_requests =
                Some(self.unchanged_requests.map_or(0, |n| n.saturating_add(1)));
            return Ok(());
        }
        // The lock spans the entire mount. Also check for external changes
        // before writing and before acknowledging End.
        self.check_destination(bytes.len())?;
        if !changed && !self.retry {
            return Ok(());
        }
        let previous = self.confirmed.as_deref().filter(|_| self.published);
        let result = self.history.write_progress(
            &self.path,
            bytes,
            previous,
            self.unchanged_requests.unwrap_or(0),
        );
        self.record_publication(bytes, result)
    }

    fn record_publication(
        &mut self,
        bytes: &[u8],
        result: Result<(), WriteStateError>,
    ) -> io::Result<()> {
        // A failed directory sync leaves the new bytes visible. Require a
        // successful retry against those bytes before closing this session.
        self.retry = result.is_err();
        if !matches!(result, Err(WriteStateError::BeforeReplacement(_))) {
            if self.confirmed.as_deref() != Some(bytes) {
                self.unchanged_requests = Some(0);
            }
            self.confirmed = Some(bytes.into());
            self.published = true;
        }
        result.map_err(io::Error::other)
    }
}

fn destination(root: &Path, digest: [u8; 32], extension: &str) -> PathBuf {
    let name = digest.map(|byte| format!("{byte:02x}")).concat();
    root.join(name).with_extension(extension)
}

fn new_serial() -> io::Result<u64> {
    loop {
        let serial = getrandom::u64().map_err(|_| io::Error::other("no card serial"))?;
        if serial != 0 {
            return Ok(serial);
        }
    }
}

pub(super) struct GameCard {
    file: Progress,
    owner: GameCardOwner,
    digest: [u8; 32],
    activity: Option<PakActivity>,
}

impl GameCard {
    pub(super) fn open(root: &Path, digest: [u8; 32]) -> io::Result<(Self, ControllerPak)> {
        let path = destination(root, digest, "mpk");
        let save = path.with_extension("sav");
        check_output_paths(
            &[],
            &[
                ("save", &save),
                ("save lock", &save.with_added_extension("lock")),
                ("card", &path),
                ("card lock", &path.with_added_extension("lock")),
                ("owner", &path.with_extension("owner")),
            ],
        )
        .map_err(io::Error::other)?;
        let mut file = Progress::acquire(path, CONTROLLER_PAK_BYTES)?;
        let (bytes, owner) =
            GameCardOwner::open(&file.path, digest, file.confirmed.take(), Some(new_serial))
                .map_err(io::Error::other)?;
        if AutoPak::has_save_note_collision(digest, &bytes) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if !file.published {
            file.history = SaveHistory::for_mounted_media(&file.path, bytes.as_slice());
            file.published = true;
        }
        file.confirmed = Some(bytes.clone());
        let activity = PakActivity::start(digest, &bytes);
        Ok((
            Self {
                file,
                owner,
                digest,
                activity,
            },
            bytes,
        ))
    }

    /// Return true while a guest update cannot safely be cold-booted.
    /// Keep those bytes on the machine and the last usable card on disk.
    /// Only a real request can settle an apparent note deletion.
    pub(super) fn commit(
        &mut self,
        bytes: &[u8; CONTROLLER_PAK_BYTES],
        closing: bool,
    ) -> io::Result<bool> {
        if !closing && let Some(activity) = &mut self.activity {
            activity.follow(bytes);
        }
        let changed = self.file.confirmed.as_deref() != Some(bytes);
        let pending = self
            .activity
            .as_ref()
            .is_some_and(PakActivity::awaiting_note)
            || (changed
                && (self.owner != GameCardOwner::for_card(self.digest, bytes)
                    || !AutoPak::can_mount_card(self.digest, bytes)
                    || AutoPak::has_save_note_collision(self.digest, bytes)));
        if closing || self.file.retry || (changed && !pending) {
            self.owner.check(&self.file.path)?;
        }
        if !pending {
            self.file.commit(bytes, closing)?;
        } else if closing {
            self.file.check_destination(CONTROLLER_PAK_BYTES)?;
        } else if self
            .file
            .unchanged_requests
            .is_some_and(|n| n < SaveHistory::WHOLE_REQUESTS)
        {
            // The next replacement must still protect a settled primary.
            self.file.unchanged_requests = None;
        }
        Ok(pending)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_untouched_card_can_finish_an_interrupted_creation() {
        let dir = tempfile::tempdir().unwrap();
        let digest = [0x6a; 32];
        let path = dir.path().join("6a".repeat(32)).with_extension("mpk");
        let owner = path.with_extension("owner");
        let history = path.with_added_extension("previous");
        let open = || GameCard::open(dir.path(), digest);
        let original = pinch64_host::new_controller_pak(42);
        let mut used = original.clone();
        used[0x700] = 1;
        fs::write(&path, used.as_slice()).unwrap();
        assert!(open().is_err());
        assert!(!owner.exists());
        fs::write(&path, original.as_slice()).unwrap();
        fs::create_dir(&history).unwrap();
        assert!(open().is_err());
        assert!(!owner.exists());
        fs::remove_dir(&history).unwrap();
        let (mounted, actual) = open().unwrap();
        assert_eq!(actual, original);
        assert!(open().is_err());
        drop(mounted);
        let record = [
            b"Pinch64 game card 1\n".as_slice(),
            &digest,
            &original[0x20..0x40],
        ]
        .concat();
        assert_eq!(fs::read(&owner).unwrap(), record);
        fs::remove_file(&path).unwrap();
        assert!(open().is_err());
        assert!(!path.exists());
        fs::remove_file(&owner).unwrap();
        fs::create_dir(&history).unwrap();
        assert!(open().is_err());
        assert!(!path.exists() && !owner.exists());
    }

    #[test]
    fn pending_card_changes_break_a_quiet_streak_but_keep_a_completed_save() {
        for after in [299, 599, 600] {
            let dir = tempfile::tempdir().unwrap();
            let (mut card, mut bytes) = GameCard::open(dir.path(), [1; 32]).unwrap();
            let history = card.file.path.with_added_extension("previous");
            let write = |card: &mut GameCard, bytes: &ControllerPak, count| {
                for _ in 0..count {
                    assert!(!card.commit(bytes, false).unwrap());
                }
            };
            let interrupt = |card: &mut GameCard, bytes: &ControllerPak| {
                let mut invalid = bytes.clone();
                invalid[0x101] ^= 1;
                invalid[0x201] ^= 1;
                assert!(card.commit(&invalid, false).unwrap());
            };
            bytes[0x500] = 1;
            let complete = bytes.clone();
            write(&mut card, &bytes, 1 + 600);
            interrupt(&mut card, &bytes);
            bytes[0x500] = 2;
            let next = bytes.clone();
            write(&mut card, &bytes, 1 + 300);
            interrupt(&mut card, &bytes);
            // Returning to these bytes is a change in its own right.
            write(&mut card, &bytes, 1 + after);
            for n in [3, 4, 5] {
                bytes[0x500] = n;
                write(&mut card, &bytes, 1);
            }
            let kept = if after == 600 { next } else { complete };
            let copy = history.join(pinch64_host::previous_save_name(kept.as_slice()));
            assert!(copy.exists(), "lost recovery after {after} quiet requests");
            assert_eq!(fs::read(copy).unwrap(), kept.as_slice());
        }
    }

    #[test]
    fn a_visible_card_still_needs_its_owner_on_directory_sync_retry() {
        let dir = tempfile::tempdir().unwrap();
        let (mut card, mut bytes) = GameCard::open(dir.path(), [1; 32]).unwrap();
        let owner = card.file.path.with_extension("owner");
        let binding = fs::read(&owner).unwrap();
        bytes[0x500] = 1;
        fs::write(&card.file.path, bytes.as_slice()).unwrap();
        let error = WriteStateError::DirectorySync(io::Error::other("injected sync failure"));
        assert!(
            card.file
                .record_publication(bytes.as_slice(), Err(error))
                .is_err()
        );
        let mut other = binding.clone();
        other[b"Pinch64 game card 1\n".len()] ^= 1; // another normalized digest
        fs::write(&owner, &other).unwrap();
        assert!(card.commit(&bytes, true).is_err());
        assert!(card.file.retry);
        assert_eq!(fs::read(&owner).unwrap(), other);
        fs::write(&owner, binding).unwrap();
        assert!(!card.commit(&bytes, true).unwrap());
        assert!(!card.file.retry);
        drop(card);
        assert_eq!(GameCard::open(dir.path(), [1; 32]).unwrap().1, bytes);
    }

    #[cfg(unix)]
    #[test]
    fn refuse_symbolic_links_and_a_replaced_mount_lock() {
        let dir = tempfile::tempdir().unwrap();
        let open = || GameCard::open(dir.path(), [2; 32]);
        let (mut card, mut bytes) = open().unwrap();
        let path = card.file.path.clone();
        let lock = path.with_added_extension("lock");
        let held = dir.path().join("held");
        fs::rename(&lock, &held).unwrap();
        fs::write(&lock, []).unwrap();
        bytes[0x500] = 1;
        assert!(card.commit(&bytes, false).is_err());
        assert!(card.commit(&bytes, true).is_err());
        assert_eq!(fs::read(&path).unwrap()[0x500], 0);
        fs::rename(held, &lock).unwrap();
        assert!(!card.commit(&bytes, true).unwrap());
        drop(card);
        std::os::unix::fs::symlink(&path, path.with_extension("sav")).unwrap();
        assert!(open().is_err());
        fs::remove_file(path.with_extension("sav")).unwrap();
        let owner = path.with_extension("owner");
        let other = dir.path().join("other");
        fs::rename(&owner, &other).unwrap();
        std::os::unix::fs::symlink(other, owner).unwrap();
        assert!(open().is_err());
        assert_eq!(fs::read(path).unwrap(), bytes.as_slice());
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(
        target_os = "android",
        ignore = "requires a directory that permits hard links"
    )]
    fn refuse_a_hard_link_between_the_card_and_cartridge_save() {
        let dir = tempfile::tempdir().unwrap();
        let open = || GameCard::open(dir.path(), [3; 32]);
        let (card, bytes) = open().unwrap();
        let path = card.file.path.clone();
        drop(card);
        let save = path.with_extension("sav");
        fs::hard_link(&path, &save).unwrap();
        assert!(open().is_err());
        assert_eq!(fs::read(&save).unwrap(), bytes.as_slice());
        fs::remove_file(save).unwrap();
        assert_eq!(open().unwrap().1, bytes);
    }

    #[test]
    fn a_save_completed_on_a_blank_mount_survives_the_next_partial_writes() {
        let dir = tempfile::tempdir().unwrap();
        let mut save = Progress::open(dir.path(), [0; 32], 512).unwrap();
        save.baseline(&[0xff; 512]);
        let complete = [1; 512];
        save.commit(&complete, false).unwrap();
        for _ in 0..600 {
            save.commit(&complete, false).unwrap();
        }
        for n in 2..=5 {
            save.commit(&[n; 512], false).unwrap();
        }
        save.commit(&[5; 512], true).unwrap();
        let backup = save
            .path
            .with_added_extension("previous")
            .join(pinch64_host::previous_save_name(&complete));
        drop(save);
        assert_eq!(fs::read(backup).unwrap(), complete);
    }

    #[test]
    fn retry_checks_a_visible_but_unconfirmed_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let mut save = Progress::open(dir.path(), [0; 32], 512).unwrap();
        save.baseline(&[0xff; 512]);
        save.commit(&[1; 512], false).unwrap();
        fs::write(&save.path, [2; 512]).unwrap();
        let error = WriteStateError::DirectorySync(io::Error::other("injected sync failure"));
        assert!(save.record_publication(&[2; 512], Err(error)).is_err());
        assert!(save.retry);
        fs::write(&save.path, [3; 512]).unwrap();
        assert!(save.commit(&[2; 512], true).is_err());
        assert_eq!(fs::read(&save.path).unwrap(), [3; 512]);
        fs::write(&save.path, [2; 512]).unwrap();
        save.commit(&[2; 512], true).unwrap();
        assert!(!save.retry);
    }

    #[test]
    fn history_appearing_before_the_first_write_cannot_be_pruned() {
        let dir = tempfile::tempdir().unwrap();
        let mount = || Progress::open(dir.path(), [0; 32], 512);
        let mut save = mount().unwrap();
        save.baseline(&[0xff; 512]);
        let history = save.path.with_added_extension("previous");
        let recovered = [9; 512];
        let copy = history.join(pinch64_host::previous_save_name(&recovered));
        fs::create_dir(&history).unwrap();
        fs::write(&copy, recovered).unwrap();

        // Enough distinct publications to rotate an unprotected copy out.
        let writes = [1, 2, 3].map(|n| save.commit(&[n; 512], false));
        assert_eq!(fs::read(copy).unwrap(), recovered);
        assert!(writes.iter().all(Result::is_err));
        assert!(!save.path.exists());
        assert_eq!(save.mounted().unwrap().as_ref(), &[0xff; 512]);

        fs::rename(history, dir.path().join("rescued")).unwrap();
        assert!(mount().is_err());
        save.commit(&[3; 512], false).unwrap();
        drop(save);
        assert_eq!(mount().unwrap().mounted().unwrap().as_ref(), &[3; 512]);
    }

    #[test]
    fn first_write_conflict_failed_replacement_and_cold_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let mount = || Progress::open(dir.path(), [0x5a; 32], 512);
        let mut save = mount().unwrap();
        assert!(mount().is_err());
        save.baseline(&[0xff; 512]);
        save.commit(&[0xff; 512], true).unwrap();
        assert!(!save.path.exists());
        save.commit(&[1; 512], false).unwrap();
        let path = save.path.clone();
        let history = path.with_added_extension("previous");
        fs::write(&history, b"occupied").unwrap();
        assert!(save.commit(&[2; 512], true).is_err());
        assert_eq!(fs::read(&path).unwrap(), [1; 512]);
        fs::remove_file(&history).unwrap();
        save.commit(&[2; 512], true).unwrap();
        drop(save);
        let mut save = mount().unwrap();
        assert_eq!(&*save.mounted().unwrap(), &[2; 512]);
        let backup = history.join(pinch64_host::previous_save_name(&[1; 512]));
        assert_eq!(fs::read(backup).unwrap(), [1; 512]);
        fs::write(&path, [3; 512]).unwrap();
        assert!(save.commit(&[2; 512], true).is_err());
        assert!(save.commit(&[4; 512], false).is_err());
        assert_eq!(fs::read(&path).unwrap(), [3; 512]);
        drop(save);
        for size in [0, 511, 513] {
            fs::write(&path, vec![5; size]).unwrap();
            assert!(mount().is_err());
        }
        fs::remove_file(&path).unwrap();
        assert!(mount().is_err());
    }
}
