// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_host::{WriteStateError, write_owned_state};
use std::fs::{self, File, Metadata, TryLockError};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

const HEADER: [u8; 7] = *b"P64KEY\x01";
const KEY_COUNT: usize = 18;

/// Keyboard controls in bridge bit order. Arrows use `<`, `>`, `v` and `^`,
/// and both Enter keys use carriage return.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Bindings(pub [u8; KEY_COUNT]);

impl Default for Bindings {
    fn default() -> Self {
        Self(*b"<>v^TGFHXCASZIKJL\r")
    }
}

impl Bindings {
    pub fn load(profile: &Path) -> io::Result<Self> {
        let path = settings_path(profile)?;
        if !check_entry(&path, Metadata::is_file)? {
            return Ok(Self::default());
        }

        let mut file = File::open(path)?;
        let mut header = [0; HEADER.len()];
        let mut keys = [0; KEY_COUNT];
        file.read_exact(&mut header)?;
        file.read_exact(&mut keys)?;
        let bindings = Self(keys);
        if header != HEADER || file.read(&mut [0])? != 0 || !bindings.valid() {
            return Err(invalid_bindings());
        }
        Ok(bindings)
    }

    pub fn bind(mut self, index: usize, key: u8) -> Option<Self> {
        if index >= KEY_COUNT || !supported(key) || !self.valid() {
            return None;
        }
        if let Some(occupied) = self.0.iter().position(|&bound| bound == key) {
            self.0.swap(index, occupied);
        } else {
            self.0[index] = key;
        }
        Some(self)
    }

    /// Replace the settings only if they still match the editor's prior map.
    /// A directory-sync error reports that replacement already took place.
    pub fn save(self, profile: &Path, previous: Self) -> Result<(), WriteStateError> {
        if !self.valid() {
            return Err(invalid_bindings().into());
        }
        let path = settings_path(profile)?;
        fs::create_dir_all(profile)?;
        let lock_path = path.with_extension("lock");
        check_entry(&lock_path, Metadata::is_file)?;
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)?;
        lock.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => io::Error::from(io::ErrorKind::WouldBlock),
            TryLockError::Error(error) => error,
        })?;
        if Self::load(profile)? != previous {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "keyboard bindings changed after they were loaded",
            )
            .into());
        }

        let mut bytes = [0; HEADER.len() + KEY_COUNT];
        bytes[..HEADER.len()].copy_from_slice(&HEADER);
        bytes[HEADER.len()..].copy_from_slice(&self.0);
        write_owned_state(&path, &bytes)
    }

    fn valid(self) -> bool {
        self.0
            .iter()
            .enumerate()
            .all(|(index, &key)| supported(key) && !self.0[..index].contains(&key))
    }
}

fn supported(key: u8) -> bool {
    matches!(key, b'A'..=b'Z' | b'0'..=b'9' | b' ' | b'\r' | b'<' | b'>' | b'v' | b'^')
}

fn invalid_bindings() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid keyboard bindings")
}

fn settings_path(profile: &Path) -> io::Result<PathBuf> {
    if profile.as_os_str().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "missing profile path",
        ));
    }
    check_entry(profile, Metadata::is_dir)?;
    Ok(profile.join("keyboard.bin"))
}

fn check_entry(path: &Path, expected: fn(&Metadata) -> bool) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if expected(&metadata) => Ok(true),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unexpected keyboard profile entry type",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TestProfile(PathBuf);

    impl TestProfile {
        fn new() -> Self {
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path =
                std::env::temp_dir().join(format!("pinch64-keys-{}-{stamp}", std::process::id()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestProfile {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn bind_swaps_and_rejects_unrecognized_keys() {
        let defaults = Bindings::default();
        let swapped = defaults.bind(8, b'\r').unwrap();
        assert_eq!(swapped.0[8], b'\r');
        assert_eq!(swapped.0[17], b'X');
        assert_eq!(swapped.bind(8, b'5').unwrap().0[8], b'5');
        assert_eq!(swapped.bind(18, b'A'), None);
        assert_eq!(swapped.bind(8, b'\x1b'), None);
    }

    #[test]
    fn settings_reject_invalid_records_and_stale_updates() {
        let TestProfile(profile) = &TestProfile::new();
        let settings = profile.join("keyboard.bin");
        let defaults = Bindings::load(profile).unwrap();
        assert_eq!(defaults, Bindings::default());
        assert!(!settings.exists());

        let changed = defaults.bind(8, b'B').unwrap();
        changed.save(profile, defaults).unwrap();
        assert_eq!(Bindings::load(profile).unwrap(), changed);
        let stale = defaults.bind(8, b'Y').unwrap();
        assert!(
            matches!(stale.save(profile, defaults), Err(WriteStateError::BeforeReplacement(error))
            if error.kind() == io::ErrorKind::AlreadyExists)
        );
        assert_eq!(Bindings::load(profile).unwrap(), changed);

        let bytes = fs::read(&settings).unwrap();
        let mut future = bytes.clone();
        future[HEADER.len() - 1] = 2;
        let mut duplicate = bytes.clone();
        duplicate[HEADER.len()] = duplicate[HEADER.len() + 1];
        let mut oversized = bytes;
        oversized.push(0);
        for invalid in [future, duplicate, oversized] {
            fs::write(&settings, &invalid).unwrap();
            assert!(Bindings::load(profile).is_err());
            assert!(defaults.save(profile, defaults).is_err());
            assert_eq!(fs::read(&settings).unwrap(), invalid);
        }
    }

    #[cfg(unix)]
    #[test]
    fn settings_refuse_a_symlink_to_another_file() {
        let TestProfile(profile) = &TestProfile::new();
        let unrelated = profile.join("unrelated");
        let settings = profile.join("keyboard.bin");
        fs::write(&unrelated, b"keep").unwrap();
        std::os::unix::fs::symlink(&unrelated, &settings).unwrap();

        assert!(Bindings::load(profile).is_err());
        let defaults = Bindings::default();
        assert!(defaults.save(profile, defaults).is_err());
        assert!(fs::symlink_metadata(&settings).unwrap().is_symlink());
        assert_eq!(fs::read(unrelated).unwrap(), b"keep");
    }
}
