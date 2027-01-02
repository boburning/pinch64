// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_host::{SaveLock, WriteStateError, write_owned_state};
use std::fs::{self, File, Metadata};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

pub(crate) struct SettingsFile<'a> {
    pub name: &'a str,
    pub kind: &'static str,
    pub header: [u8; 7],
}

/// Why the settings that a game has for itself can't be used.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unusable {
    /// The file has something else than the settings it should.
    Damaged,
    /// A newer version of the program wrote it.
    Newer,
    /// It couldn't be read, which says nothing about what it has.
    Unread,
}

/// The name of a file that holds one game's own settings.
pub(crate) fn game_name(prefix: &str, digest: [u8; 32]) -> String {
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("{prefix}-{hex}.bin")
}

impl SettingsFile<'_> {
    /// Read a complete record into the default payload. False means no file.
    pub fn load(&self, profile: &Path, payload: &mut [u8]) -> io::Result<bool> {
        let Some(mut file) = self.open(profile)? else {
            return Ok(false);
        };

        let mut header = [0; 7];
        file.read_exact(&mut header)?;
        file.read_exact(payload)?;
        if header != self.header || file.read(&mut [0])? != 0 {
            return Err(self.invalid());
        }
        Ok(true)
    }

    pub fn open(&self, profile: &Path) -> io::Result<Option<File>> {
        let path = self.path(profile)?;
        if !self.check_entry(&path, Metadata::is_file)? {
            return Ok(None);
        }
        File::open(path).map(Some)
    }

    pub fn save(
        &self,
        profile: &Path,
        payload: &[u8],
        still_current: impl FnOnce() -> io::Result<bool>,
    ) -> Result<(), WriteStateError> {
        let path = self.path(profile)?;
        fs::create_dir_all(profile)?;
        let _guard = self.lock(&path)?;
        if !still_current()? {
            return Err(self.changed().into());
        }

        let mut bytes = Vec::with_capacity(self.header.len() + payload.len());
        bytes.extend_from_slice(&self.header);
        bytes.extend_from_slice(payload);
        write_owned_state(&path, &bytes)
    }

    /// Why this file couldn't be loaded.
    pub fn unusable(&self, profile: &Path) -> Unusable {
        let read = || -> io::Result<_> {
            let mut head = Vec::new();
            if let Some(file) = self.open(profile)? {
                file.take(self.header.len() as u64).read_to_end(&mut head)?;
            }
            Ok(head)
        };
        let [kind @ .., version] = &self.header;
        match read().as_deref() {
            Err(_) => Unusable::Unread,
            Ok([start @ .., last]) if start == kind.as_slice() && last > version => Unusable::Newer,
            Ok(_) => Unusable::Damaged,
        }
    }

    /// Move a file that can't be used out of the way, so that there is none.
    /// It stays beside its old place, under a name of its own. This writes no
    /// new record, and an interruption leaves the file under one name or the
    /// other.
    pub fn set_aside(
        &self,
        profile: &Path,
        reason: Unusable,
        usable: impl FnOnce() -> bool,
    ) -> Result<(), WriteStateError> {
        let path = self.path(profile)?;
        let _guard = self.lock(&path)?;
        let still = matches!(reason, Unusable::Damaged | Unusable::Newer)
            && !usable()
            && self.unusable(profile) == reason;
        if !still {
            return Err(self.changed().into());
        }
        let name = |number: u32| match number {
            1 => path.with_extension("unusable"),
            _ => path.with_extension(format!("unusable-{number}")),
        };
        // Renaming replaces a file. Only this lock's holder adds one here.
        for kept in (1..=1000).map(name) {
            match fs::symlink_metadata(&kept) {
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    fs::rename(&path, kept)?;
                    return sync_folder(profile);
                }
                Err(error) => return Err(error.into()),
            }
        }
        Err(io::Error::from(io::ErrorKind::AlreadyExists).into())
    }

    /// Delete this file, so that there is none.
    pub fn delete(
        &self,
        profile: &Path,
        still_current: impl FnOnce() -> io::Result<bool>,
    ) -> Result<(), WriteStateError> {
        let path = self.path(profile)?;
        let _guard = self.lock(&path)?;
        if !still_current()? {
            return Err(self.changed().into());
        }
        fs::remove_file(path)?;
        sync_folder(profile)
    }

    /// Save a payload, unless the file has it already.
    pub fn replace(
        &self,
        profile: &Path,
        payload: &[u8],
        still_current: impl FnOnce() -> io::Result<bool>,
    ) -> Result<(), WriteStateError> {
        let stored = fs::read(self.path(profile)?)?;
        if stored.strip_prefix(&self.header) == Some(payload) {
            return Ok(());
        }
        self.save(profile, payload, still_current)
    }

    /// Change a list that another player on the same profile can write
    /// between the read and the write: apply the change to what is stored
    /// instead of replacing it. A writer holding the lock is retried briefly
    /// too. Returns the list as written.
    pub fn update<T: PartialEq>(
        profile: &Path,
        load: impl Fn() -> io::Result<T>,
        change: impl Fn(&T) -> io::Result<T>,
        encode: impl Fn(&T) -> (Self, Vec<u8>),
    ) -> Result<T, WriteStateError> {
        let mut attempts = 0;
        loop {
            let current = load()?;
            let next = change(&current)?;
            if next == current {
                return Ok(next);
            }
            let (file, payload) = encode(&next);
            match file.save(profile, &payload, || Ok(load()? == current)) {
                Err(WriteStateError::BeforeReplacement(error))
                    if attempts < 4
                        && matches!(
                            error.kind(),
                            io::ErrorKind::AlreadyExists | io::ErrorKind::WouldBlock
                        ) =>
                {
                    attempts += 1;
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                // The new list is visible. It needs no stronger promise.
                Ok(()) | Err(WriteStateError::DirectorySync(_)) => return Ok(next),
                Err(error) => return Err(error),
            }
        }
    }

    fn lock(&self, path: &Path) -> io::Result<SaveLock> {
        let lock_path = path.with_extension("lock");
        self.check_entry(&lock_path, Metadata::is_file)?;
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)?;
        SaveLock::acquire(lock)
    }

    fn changed(&self) -> io::Error {
        io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{} settings changed after they were loaded", self.kind),
        )
    }

    pub fn invalid(&self) -> io::Error {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid {} settings", self.kind),
        )
    }

    fn path(&self, profile: &Path) -> io::Result<PathBuf> {
        if profile.as_os_str().is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "missing profile path",
            ));
        }
        self.check_entry(profile, Metadata::is_dir)?;
        Ok(profile.join(self.name))
    }

    fn check_entry(&self, path: &Path, expected: fn(&Metadata) -> bool) -> io::Result<bool> {
        match fs::symlink_metadata(path) {
            Ok(metadata) if expected(&metadata) => Ok(true),
            Ok(_) => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unexpected {} profile entry type", self.kind),
            )),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }
}

/// Make a changed or deleted name in the profile last. Windows has no such
/// call for a folder.
#[cfg_attr(not(unix), allow(unused_variables))]
fn sync_folder(profile: &Path) -> Result<(), WriteStateError> {
    #[cfg(unix)]
    File::open(profile)
        .and_then(|folder| folder.sync_all())
        .map_err(WriteStateError::DirectorySync)?;
    Ok(())
}

pub(crate) fn valid_row(row: &[u8], supported: impl Fn(u8) -> bool) -> bool {
    row.iter()
        .enumerate()
        .all(|(index, &source)| supported(source) && !row[..index].contains(&source))
}

pub(crate) fn assign(row: &mut [u8], action: usize, source: u8) {
    if let Some(occupied) = row.iter().position(|&bound| bound == source) {
        row.swap(action, occupied);
    } else {
        row[action] = source;
    }
}

#[cfg(test)]
pub(crate) struct TestProfile(pub PathBuf);

#[cfg(test)]
impl TestProfile {
    pub fn new() -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::{SystemTime, UNIX_EPOCH};

        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let index = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "pinch64-bindings-{}-{stamp}-{index}",
            std::process::id()
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

#[cfg(test)]
impl Drop for TestProfile {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display::{GameSettings, Settings};

    #[test]
    fn an_unusable_file_is_set_aside_without_replacing_an_earlier_one() {
        let TestProfile(profile) = &TestProfile::new();
        let digest = [0xaf; 32];
        let path = profile.join(game_name("display", digest));
        // None is nothing to repair.
        let repair = |reason| Settings::set_aside_game(profile, digest, reason);
        assert!(repair(Unusable::Damaged).is_err());

        let own = GameSettings {
            in_use: true,
            settings: Settings::default().next_crop(),
        };
        Settings::save_game(own, profile, digest, None).unwrap();
        let good = fs::read(&path).unwrap();
        assert!(repair(Unusable::Damaged).is_err());
        assert_eq!(fs::read(&path).unwrap(), good);

        let mut newer = good.clone();
        newer[6] += 1;
        let files = [
            (vec![], Unusable::Damaged),
            (good[..9].to_vec(), Unusable::Damaged),
            ([&good[..], b"x"].concat(), Unusable::Damaged),
            (newer, Unusable::Newer),
            (b"P64DSP\xff".to_vec(), Unusable::Damaged),
        ];
        for (number, (bytes, reason)) in (1..).zip(&files) {
            fs::write(&path, bytes).unwrap();
            assert!(Settings::load_game(profile, digest).is_err());
            assert_eq!(Settings::unusable_game(profile, digest), *reason);
            // It changed since the player was told about it.
            let other = match reason {
                Unusable::Newer => Unusable::Damaged,
                _ => Unusable::Newer,
            };
            for refused in [other, Unusable::Unread] {
                assert!(repair(refused).is_err());
                assert_eq!(&fs::read(&path).unwrap(), bytes);
            }

            repair(*reason).unwrap();
            assert_eq!(Settings::load_game(profile, digest).unwrap(), None);
            let kept = match number {
                1 => path.with_extension("unusable"),
                _ => path.with_extension(format!("unusable-{number}")),
            };
            assert_eq!(&fs::read(kept).unwrap(), bytes);
        }
        let first = fs::read(path.with_extension("unusable")).unwrap();
        assert_eq!(first, files[0].0);

        // Another player on this profile is writing.
        fs::write(&path, b"damaged").unwrap();
        let lock = File::open(path.with_extension("lock")).unwrap();
        let held = SaveLock::acquire(lock).unwrap();
        assert!(repair(Unusable::Damaged).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"damaged");
        drop(held);

        // Not a file at all.
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert_eq!(Settings::unusable_game(profile, digest), Unusable::Unread);
        assert!(repair(Unusable::Unread).is_err());
        assert!(path.is_dir());
    }

    #[test]
    fn deleting_takes_only_the_record_the_player_saw() {
        let TestProfile(profile) = &TestProfile::new();
        let [digest, other] = [[0xaf; 32], [0xb0; 32]];
        let own = GameSettings {
            in_use: false,
            settings: Settings::default().next_crop(),
        };
        assert!(Settings::delete_game(profile, digest, own).is_err());
        for game in [digest, other] {
            Settings::save_game(own, profile, game, None).unwrap();
        }
        // Another player on this profile changed it, or is writing.
        let seen = GameSettings {
            in_use: true,
            ..own
        };
        assert!(Settings::delete_game(profile, digest, seen).is_err());
        let path = profile.join(game_name("display", digest));
        let lock = File::open(path.with_extension("lock")).unwrap();
        let held = SaveLock::acquire(lock).unwrap();
        assert!(Settings::delete_game(profile, digest, own).is_err());
        assert_eq!(Settings::load_game(profile, digest).unwrap(), Some(own));
        drop(held);

        Settings::delete_game(profile, digest, own).unwrap();
        assert!(!path.exists());
        assert_eq!(Settings::load_game(profile, digest).unwrap(), None);
        assert_eq!(Settings::load_game(profile, other).unwrap(), Some(own));
        assert!(Settings::delete_game(profile, digest, own).is_err());
    }
}
