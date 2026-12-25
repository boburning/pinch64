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
        let lock_path = path.with_extension("lock");
        self.check_entry(&lock_path, Metadata::is_file)?;
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)?;
        let _guard = SaveLock::acquire(lock)?;
        if !still_current()? {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("{} settings changed after they were loaded", self.kind),
            )
            .into());
        }

        let mut bytes = Vec::with_capacity(self.header.len() + payload.len());
        bytes.extend_from_slice(&self.header);
        bytes.extend_from_slice(payload);
        write_owned_state(&path, &bytes)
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
        &self,
        profile: &Path,
        load: impl Fn() -> io::Result<T>,
        change: impl Fn(&T) -> io::Result<T>,
        encode: impl Fn(&T) -> Vec<u8>,
    ) -> Result<T, WriteStateError> {
        let mut attempts = 0;
        loop {
            let current = load()?;
            let next = change(&current)?;
            if next == current {
                return Ok(next);
            }
            match self.save(profile, &encode(&next), || Ok(load()? == current)) {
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
