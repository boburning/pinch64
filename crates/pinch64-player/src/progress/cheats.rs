// SPDX-License-Identifier: GPL-3.0-or-later

//! A cheat can change what a game saves, and turning it off does not undo
//! that. A game with cheats therefore keeps its progress in a folder of its
//! own, laid out as a profile. Each file there starts as a copy of the
//! ordinary one, which this never writes.

use super::{Problem, SavePaths, has_history, open_problem, read_file};
use pinch64_host::{SaveLock, create_owned_state};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

/// Where a session keeps its progress.
#[derive(Clone, Copy)]
pub(crate) struct SaveHome<'a> {
    pub(super) folder: &'a Path,
    /// For a game with cheats, the profile its files start from.
    pub(super) origin: Option<&'a Path>,
}

impl<'a> SaveHome<'a> {
    pub(crate) fn with_cheats(folder: &'a Path, profile: &'a Path) -> Self {
        Self {
            folder,
            origin: Some(profile),
        }
    }
}

impl<'a, P: AsRef<Path> + ?Sized> From<&'a P> for SaveHome<'a> {
    fn from(profile: &'a P) -> Self {
        Self {
            folder: profile.as_ref(),
            origin: None,
        }
    }
}

/// The folder for the progress of the game with this digest under cheats.
pub(crate) fn folder(profile: &Path, digest: [u8; 32]) -> PathBuf {
    let digest: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    profile.join("cheats").join(digest)
}

/// What to do with an ordinary file that a session could not use.
pub(super) enum Unfit {
    Refuse,
    /// The session starts without it too.
    Skip,
}

impl SaveHome<'_> {
    /// Copy a file from the profile unless the session already has its own,
    /// or once had. `fits` accepts what an ordinary launch would mount.
    pub(super) fn seed(
        &self,
        paths: &SavePaths,
        longest: usize,
        unfit: Unfit,
        in_use: Problem,
        fits: impl FnOnce(&Path, &[u8]) -> bool,
    ) -> Result<(), Problem> {
        let Some(origin) = self.origin else {
            return Ok(());
        };
        let _lock = lock(paths, in_use)?;
        self.seed_locked(origin, &paths.data, longest, unfit, fits)
    }

    /// The ordinary file that `target` starts from.
    pub(super) fn source(&self, origin: &Path, target: &Path) -> PathBuf {
        origin.join(
            target
                .strip_prefix(self.folder)
                .expect("file in the folder"),
        )
    }

    /// [`Self::seed`] for a caller that holds the lock for `target`.
    pub(super) fn seed_locked(
        &self,
        origin: &Path,
        target: &Path,
        longest: usize,
        unfit: Unfit,
        fits: impl FnOnce(&Path, &[u8]) -> bool,
    ) -> Result<(), Problem> {
        let source = self.source(origin, target);
        copy(&source, target, longest, unfit, fits).map_err(|error| {
            report_error!("copy {} for play with cheats: {error}", source.display());
            Problem::CheatCopy
        })
    }

    pub(super) fn seed_card(&self, paths: &SavePaths) -> Result<(), Problem> {
        let length = pinch64_core::CONTROLLER_PAK_BYTES;
        let in_use = Problem::ControllerPakInUse;
        self.seed(paths, length, Unfit::Refuse, in_use, |_, bytes| {
            bytes.len() == length
        })
    }
}

/// Another session that has the file open may not have written it yet, and
/// would take a copy that appears for someone else's change.
pub(super) fn lock(paths: &SavePaths, in_use: Problem) -> Result<SaveLock, Problem> {
    paths
        .open_lock()
        .map_err(|error| open_problem(error, Problem::CheatSaves, in_use))
}

fn copy(
    source: &Path,
    target: &Path,
    longest: usize,
    unfit: Unfit,
    fits: impl FnOnce(&Path, &[u8]) -> bool,
) -> io::Result<()> {
    if exists(target)? || has_history(target)? {
        return Ok(());
    }
    // Persist the entry of each new folder but the last, which the first
    // save there covers.
    #[cfg(unix)]
    for folder in target.ancestors().skip(2).take(3) {
        fs::File::open(folder)?.sync_all()?;
    }
    if !exists(source)? {
        return if has_history(source)? {
            Err(io::Error::other("it is missing, but its backups are not"))
        } else {
            Ok(())
        };
    }
    let bytes = match read_file(source, longest) {
        Ok(bytes) => Some(bytes).filter(|bytes| fits(source, bytes)),
        // Longer than any file the session could use.
        Err(error) if error.kind() == io::ErrorKind::InvalidData => None,
        Err(error) => return Err(error),
    };
    let Some(bytes) = bytes else {
        return match unfit {
            Unfit::Skip => Ok(()),
            Unfit::Refuse => Err(io::Error::other("the game can't use it")),
        };
    };
    create_owned_state(target, &bytes).map_err(io::Error::other)
}

pub(super) fn exists(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}
