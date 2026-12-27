// SPDX-License-Identifier: GPL-3.0-or-later

//! Whether opening the last game as the player starts has gone wrong.

use std::fs::{self, File, TryLockError};
use std::io::{self, Read, Seek, Write};
use std::path::Path;

/// A file that has a byte in it while the last game that opened by itself
/// has not shown yet that it works. A process that stops leaves the byte.
/// One window holds the file at a time, so another start leaves the game
/// that may be open there alone.
pub struct ReopenMark(File);

impl ReopenMark {
    /// Hold the profile's mark, or None if another window does.
    pub fn hold(profile: &Path) -> io::Result<Option<Self>> {
        Self::open(profile).inspect_err(|error| report_error!("hold the last game: {error}"))
    }

    fn open(profile: &Path) -> io::Result<Option<Self>> {
        fs::create_dir_all(profile)?;
        let file = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(profile.join("reopen.lock"))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self(file))),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => Err(error),
        }
    }

    /// Whether the last attempt never showed that it works. A file that
    /// can't tell is no reason to try.
    pub fn failed(&mut self) -> bool {
        let read = self.0.rewind().and_then(|()| self.0.read(&mut [0]));
        read.map_or(true, |length| length > 0)
    }

    /// Note an attempt before anything of it happens.
    pub fn attempt(&mut self) -> io::Result<()> {
        let mut write = || {
            self.0.rewind()?;
            self.0.write_all(b"1")?;
            self.0.sync_all()
        };
        write().inspect_err(|error| report_error!("note that the last game opens: {error}"))
    }

    /// The attempt worked, or never really took place.
    pub fn settle(&mut self) {
        if let Err(error) = self.0.set_len(0) {
            report_error!("note that the last game works: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_attempt_counts_until_it_settles_and_only_in_one_window() {
        let folder = tempfile::tempdir().unwrap();
        let profile = &folder.path().join("profile");
        let hold = || ReopenMark::hold(profile).unwrap();
        let mut mark = hold().unwrap();
        assert!(!mark.failed());
        mark.attempt().unwrap();
        assert!(hold().is_none());
        drop(mark);
        // The process stopped.
        let mut mark = hold().unwrap();
        assert!(mark.failed());
        assert!(mark.failed());
        mark.settle();
        assert!(!mark.failed());
        drop(mark);
        assert!(!hold().unwrap().failed());

        let file = folder.path().join("file");
        fs::write(&file, b"").unwrap();
        assert!(ReopenMark::hold(&file).is_err());
    }
}
