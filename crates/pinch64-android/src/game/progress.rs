// SPDX-License-Identifier: GPL-3.0-or-later

//! Ordinary cartridge progress in a private Android profile. The picker
//! grants read access to the game only. Never derive a destination from it.

use pinch64_host::{SaveHistory, SaveLock, WriteStateError};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

pub(super) struct Progress {
    path: PathBuf,
    _lock: SaveLock,
    history: SaveHistory,
    // None until the machine supplies a fresh board or we mount a file.
    confirmed: Option<Box<[u8]>>,
    published: bool,
    retry: bool,
}

fn existing(path: &Path, size: usize) -> io::Result<Option<Box<[u8]>>> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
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
    pub(super) fn open(root: &Path, digest: [u8; 32], size: usize) -> io::Result<Self> {
        let name = digest.map(|byte| format!("{byte:02x}")).concat();
        let path = root.join(format!("{name}.sav"));
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path.with_added_extension("lock"))?;
        let lock = SaveLock::acquire(lock)?;
        let confirmed = existing(&path, size)?;
        let history = if let Some(bytes) = &confirmed {
            SaveHistory::for_mounted_media(&path, bytes)
        } else {
            // Never guess which recovery generation to mount or prune.
            match fs::symlink_metadata(path.with_added_extension("previous")) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                _ => return Err(io::ErrorKind::InvalidData.into()),
            }
            SaveHistory::default()
        };
        Ok(Self {
            path,
            _lock: lock,
            history,
            published: confirmed.is_some(),
            confirmed,
            retry: false,
        })
    }

    pub(super) fn mounted(&self) -> Option<Box<[u8]>> {
        self.confirmed.clone()
    }

    pub(super) fn baseline(&mut self, blank: &[u8]) {
        self.confirmed.get_or_insert_with(|| blank.into());
    }

    pub(super) fn commit(&mut self, bytes: &[u8], closing: bool) -> io::Result<()> {
        let changed = self.confirmed.as_deref() != Some(bytes);
        if !changed && !self.retry && !closing {
            return Ok(());
        }
        // The lock spans the entire mount. Also check for external changes
        // before writing and before acknowledging End.
        let previous = self.confirmed.as_deref().filter(|_| self.published);
        if existing(&self.path, bytes.len())?.as_deref() != previous {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        if !changed && !self.retry {
            return Ok(());
        }
        let result = self.history.write(&self.path, bytes, previous);
        // A failed directory sync leaves the new bytes visible. Require a
        // successful retry against those bytes before closing this session.
        self.retry = result.is_err();
        if !matches!(result, Err(WriteStateError::BeforeReplacement(_))) {
            self.confirmed = Some(bytes.into());
            self.published = true;
        }
        result.map_err(io::Error::other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
