// SPDX-License-Identifier: GPL-3.0-or-later

//! The file in the frontend's save directory that keeps what a game writes
//! to a 64DD disk or an SD card.
//!
//! Each save replaces the file whole: the new bytes go to a temporary file
//! beside it, which is flushed to storage and renamed over it. So a crash
//! leaves the old file or the new one. The file keeps its permissions, and a
//! new file gets the system's default, so a frontend or a synced folder can
//! read it.
//!
//! A save that is a link is followed once, before it is read, and the file it
//! named then is replaced. A link to nothing makes way for the save instead,
//! also if its file is gone later, as with a drive that was unplugged. So a
//! file that turns up behind such a link, and that the core never read, is not
//! replaced. A save directory that is a link is followed each time.
//!
//! The temporary file is `<save>.p64`. A crash can leave it behind, and the
//! next save removes it, but only if it starts as this save does. Anything
//! else with that name is left alone, and the next free name is used.

use core::ffi::CStr;
use std::fs::{self, File, TryLockError};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

use super::{environment, notify_warning, warn_text};

/// Temporary names to try before the save fails.
const TEMPORARY_NAMES: usize = 8;

/// The bytes at the start of a save that tell whose it is: the format's
/// mark and most of the image's SHA-256.
const HEADER_BYTES: u64 = 32;

/// What the player should hear about a save.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Warning {
    /// For the log.
    pub(super) text: String,
    pub(super) kind: Kind,
}

/// How much a [`Warning`] matters, the least first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Kind {
    /// Progress is saved where the player might not look. Only for the log.
    Moved,
    /// Progress is in the file, but the system could not confirm that it
    /// stays there if the power fails.
    Unconfirmed,
    /// Progress is not in the file.
    Unsaved,
}

impl Warning {
    /// Progress is not being saved, because of `text`.
    pub(super) fn unsaved(text: String) -> Self {
        Self {
            text,
            kind: Kind::Unsaved,
        }
    }

    /// Both warnings as one.
    pub(super) fn and(self, other: Self) -> Self {
        Self {
            text: self.text + &other.text,
            kind: self.kind.max(other.kind),
        }
    }

    /// Log the warning, and show the player `unsaved` or `unconfirmed`. Call
    /// it without the frontend lock.
    pub(super) fn report(&self, unsaved: &'static CStr, unconfirmed: &'static CStr) {
        warn_text(&self.text);
        let message = match self.kind {
            Kind::Moved => return,
            Kind::Unconfirmed => unconfirmed,
            Kind::Unsaved => unsaved,
        };
        if let Some(environment) = environment() {
            notify_warning(environment, message);
        }
    }
}

/// Where a disk's or a card's writes are saved.
pub(super) struct SaveFile {
    path: PathBuf,
    /// The file that is read and replaced: what `path` links to, or `path`.
    target: PathBuf,
    /// Flushes the directory that the file was renamed in.
    flush: fn(&Path) -> io::Result<()>,
    /// Whether the last save failed and was reported, so a failure that
    /// repeats is reported once.
    failing: bool,
    /// Whether the player heard that saves can't be confirmed here.
    unconfirmed: bool,
}

impl SaveFile {
    pub(super) fn new(path: PathBuf) -> Self {
        Self {
            target: fs::canonicalize(&path).unwrap_or_else(|_| path.clone()),
            path,
            flush: flush_directory,
            failing: false,
            unconfirmed: false,
        }
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    /// The file to read what was saved from.
    pub(super) fn target(&self) -> &Path {
        &self.target
    }

    /// Whether both save to one file, by its name or through a link. A save
    /// that didn't exist when it was opened can exist by now.
    pub(super) fn is_also(&self, other: &Self) -> bool {
        self.path == other.path || self.resolved() == other.resolved()
    }

    /// The one path of the file that the next save replaces.
    fn resolved(&self) -> PathBuf {
        let link = fs::symlink_metadata(&self.target).is_ok_and(|entry| entry.is_symlink());
        // A save replaces that link, and doesn't follow it.
        let whole = (!link).then(|| fs::canonicalize(&self.target).ok());
        whole.flatten().unwrap_or_else(|| {
            let parent = fs::canonicalize(directory(&self.target));
            match (parent, self.target.file_name()) {
                (Ok(parent), Some(name)) => parent.join(name),
                _ => self.target.clone(),
            }
        })
    }

    /// Replace the file with `bytes`, which hold the writes of `medium`.
    /// Returns whether the file holds them now, and what to tell the player.
    pub(super) fn write(&mut self, medium: &str, bytes: &[u8]) -> (bool, Option<Warning>) {
        let path = self.path.display();
        let mut moved = None;
        if self.target != self.path && matches!(self.target.try_exists(), Ok(false)) {
            // Without a link, both name one file.
            if fs::symlink_metadata(&self.path).is_ok_and(|entry| entry.is_symlink()) {
                moved = Some(Warning {
                    text: format!(
                        "Pinch64: {path} links to {}, which is gone, so {medium}'s writes take the place of the link\n",
                        self.target.display()
                    ),
                    kind: Kind::Moved,
                });
            }
            self.target.clone_from(&self.path);
        }
        let (saved, warning) = match replace(&self.target, bytes, self.flush) {
            Ok(confirmed) => {
                self.failing = false;
                let warning = confirmed
                    .err()
                    .filter(|_| !std::mem::replace(&mut self.unconfirmed, true));
                let warning = warning.map(|error| Warning {
                    text: format!(
                        "Pinch64: {medium}'s writes were saved to {path}, but a power cut could undo that: its directory could not be flushed: {error}\n"
                    ),
                    kind: Kind::Unconfirmed,
                });
                (true, warning)
            }
            Err(error) => {
                let warning = (!std::mem::replace(&mut self.failing, true)).then(|| {
                    Warning::unsaved(format!(
                        "Pinch64: {medium}'s writes were not saved to {path}: {error}\n"
                    ))
                });
                (false, warning)
            }
        };
        let warning = moved.into_iter().chain(warning).reduce(Warning::and);
        (saved, warning)
    }

    /// Fail every flush of the directory, as some file systems do.
    #[cfg(test)]
    pub(super) fn without_flush(mut self) -> Self {
        self.flush = |directory| Err(io::Error::other(format!("no flush: {directory:?}")));
        self
    }
}

/// Replace `target` with `bytes`. The outer error leaves the old file. The
/// inner one says that the new file is there but its directory could not be
/// flushed.
fn replace(
    target: &Path,
    bytes: &[u8],
    flush: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<io::Result<()>> {
    fs::create_dir_all(directory(target))?;
    let (temporary, mut file) = create_temporary(target, bytes)?;
    let renamed = (|| {
        if let Ok(old) = fs::metadata(target) {
            // A file system without permissions can refuse this. That is no
            // reason to lose the save.
            let _ = file.set_permissions(old.permissions());
        }
        file.write_all(bytes)?;
        file.sync_all()?;
        // The file stays open, and so locked, until it has its own name.
        fs::rename(&temporary, target)
    })();
    if let Err(error) = renamed {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(flush(directory(target)))
}

fn directory(path: &Path) -> &Path {
    path.parent()
        .filter(|directory| !directory.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

/// Only Unix can flush a directory.
fn flush_directory(directory: &Path) -> io::Result<()> {
    #[cfg(unix)]
    File::open(directory)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = directory;
    Ok(())
}

/// Create the temporary file for saving `bytes` to `target`, locked so that
/// another running core doesn't take it for a leftover.
fn create_temporary(target: &Path, bytes: &[u8]) -> io::Result<(PathBuf, File)> {
    let names = (0..TEMPORARY_NAMES).map(|number| {
        target.with_added_extension(match number {
            0 => "p64".to_owned(),
            number => format!("p64-{number}"),
        })
    });
    for temporary in names.clone() {
        remove_leftover(&temporary, bytes);
    }
    for temporary in names {
        match File::create_new(&temporary) {
            Ok(file) => {
                // Without locks here, only a second core could mix this up.
                if !matches!(file.try_lock(), Err(TryLockError::WouldBlock)) {
                    return Ok((temporary, file));
                }
            }
            // Something has that name already.
            Err(_) if fs::symlink_metadata(&temporary).is_ok() => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        ErrorKind::AlreadyExists,
        "other files have the temporary names",
    ))
}

/// Remove `temporary` if it is what a save that was cut off left: an unlocked
/// file, empty or starting as `bytes` do.
fn remove_leftover(temporary: &Path, bytes: &[u8]) {
    if !fs::symlink_metadata(temporary).is_ok_and(|entry| entry.is_file()) {
        return;
    }
    let Ok(file) = File::open(temporary) else {
        return;
    };
    if matches!(file.try_lock(), Err(TryLockError::WouldBlock)) {
        return;
    }
    let mut start = Vec::new();
    let read = (&file).take(HEADER_BYTES).read_to_end(&mut start);
    if read.is_ok() && bytes.starts_with(&start) {
        // Locked until it is gone, which leaves two cores little time to
        // remove each other's. The one that loses reports it and tries again.
        let _ = fs::remove_file(temporary);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: &[u8] = b"P64 the same thirty-two byte start, then old";
    const NEW: &[u8] = b"P64 the same thirty-two byte start, then newer";

    fn scratch(name: &str) -> PathBuf {
        let directory =
            std::env::temp_dir().join(format!("pinch64-save-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).unwrap();
        directory
    }

    fn names(directory: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_save_leaves_the_files_around_it_alone() {
        let directory = scratch("neighbours");
        let path = directory.join("new/Game.sav");
        let mut save = SaveFile::new(path.clone());
        assert_eq!(save.write("it", OLD), (true, None));
        assert_eq!(names(&directory.join("new")), ["Game.sav"]);

        let others = ["Game.sav.p64", "Game.sav.partial", "Game.sav.tmp"];
        for other in others {
            fs::write(path.with_file_name(other), b"not a save").unwrap();
        }
        fs::create_dir(path.with_file_name("Game.sav.p64-1")).unwrap();
        assert_eq!(save.write("it", NEW), (true, None));
        assert_eq!(fs::read(&path).unwrap(), NEW);
        for other in others {
            let bytes = fs::read(path.with_file_name(other)).unwrap();
            assert_eq!(bytes, b"not a save", "{other}");
        }
        assert_eq!(names(&directory.join("new")).len(), 5);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_later_save_removes_what_a_cut_off_one_left() {
        let directory = scratch("leftover");
        let path = directory.join("Game.sav");
        let temporary = directory.join("Game.sav.p64");
        let mut save = SaveFile::new(path.clone());
        for left in [&b""[..], &NEW[..7], OLD] {
            fs::write(&temporary, left).unwrap();
            assert_eq!(save.write("it", NEW), (true, None));
            assert_eq!(names(&directory), ["Game.sav"]);
        }
        // Also one that had to use another name, now that the first is free.
        fs::write(directory.join("Game.sav.p64-1"), OLD).unwrap();
        assert_eq!(save.write("it", NEW), (true, None));
        assert_eq!(names(&directory), ["Game.sav"]);

        // Another running core is still writing this one.
        fs::write(&temporary, OLD).unwrap();
        let writing = File::open(&temporary).unwrap();
        writing.lock().unwrap();
        assert_eq!(save.write("it", OLD), (true, None));
        drop(writing);
        assert_eq!(fs::read(&temporary).unwrap(), OLD);
        assert_eq!(names(&directory), ["Game.sav", "Game.sav.p64"]);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_failed_save_keeps_the_old_file_and_is_reported_once() {
        let directory = scratch("failed");
        let path = directory.join("Game.sav");
        let mut save = SaveFile::new(path.clone());
        // Nothing can be renamed over a directory that isn't empty.
        fs::create_dir_all(path.join("kept")).unwrap();
        let (saved, warning) = save.write("the disk", NEW);
        let warning = warning.unwrap();
        assert!(!saved && warning.kind == Kind::Unsaved);
        assert!(warning.text.contains("the disk's writes were not saved"));
        assert_eq!(save.write("the disk", NEW), (false, None));
        assert_eq!(names(&directory), ["Game.sav"]);

        fs::remove_dir_all(&path).unwrap();
        assert_eq!(save.write("the disk", NEW), (true, None));
        assert_eq!(fs::read(&path).unwrap(), NEW);

        // It worked in between, so the next failure is news.
        fs::remove_file(&path).unwrap();
        fs::create_dir_all(path.join("kept")).unwrap();
        assert!(save.write("the disk", OLD).1.is_some());
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_save_that_cannot_be_confirmed_stays_and_is_reported_once() {
        let directory = scratch("unconfirmed");
        let path = directory.join("Game.sav");
        let mut save = SaveFile::new(path.clone()).without_flush();
        let (saved, warning) = save.write("the disk", OLD);
        let warning = warning.unwrap();
        assert!(saved && warning.kind == Kind::Unconfirmed);
        assert!(warning.text.contains("no flush: "));
        assert_eq!(fs::read(&path).unwrap(), OLD);
        assert_eq!(save.write("the disk", NEW), (true, None));
        assert_eq!(fs::read(&path).unwrap(), NEW);

        // A failure after that is still reported, as the worse one.
        let both = warning.and(Warning::unsaved("the other\n".to_owned()));
        assert!(both.kind == Kind::Unsaved && both.text.ends_with("the other\n"));
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_save_is_recognised_once_it_exists() {
        let directory = scratch("same");
        fs::create_dir(directory.join("sub")).unwrap();
        let mut first = SaveFile::new(directory.join("Game.sav"));
        let again = || SaveFile::new(directory.join("sub/../Game.sav"));
        let (early, other) = (again(), SaveFile::new(directory.join("Other.sav")));
        assert!(first.is_also(&early));
        assert_eq!(first.write("it", NEW), (true, None));
        for second in [early, again()] {
            assert!(first.is_also(&second) && second.is_also(&first));
        }
        assert!(!first.is_also(&other));
        fs::remove_dir_all(directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_save_stays_linked() {
        use std::os::unix::fs::symlink;

        let directory = scratch("link");
        let synced = directory.join("synced");
        fs::create_dir(&synced).unwrap();
        fs::write(synced.join("Game.sav"), OLD).unwrap();
        let path = directory.join("Game.sav");
        symlink("synced/Game.sav", &path).unwrap();
        // The temporary file and the flush belong in the linked file's folder.
        fs::write(synced.join("Game.sav.p64"), OLD).unwrap();
        let mut save = SaveFile::new(path.clone()).without_flush();
        let (saved, warning) = save.write("it", NEW);
        assert!(saved && warning.unwrap().text.contains("synced"));
        assert_eq!(fs::read(synced.join("Game.sav")).unwrap(), NEW);
        assert!(fs::symlink_metadata(&path).unwrap().is_symlink());
        assert_eq!(names(&synced), ["Game.sav"]);
        assert!(save.is_also(&SaveFile::new(synced.join("Game.sav"))));
        assert!(!save.is_also(&SaveFile::new(synced.join("Other.sav"))));

        // The linked file is gone, as on a drive that was unplugged. Progress
        // goes where the link was, and stays there when the file is back.
        fs::remove_dir_all(&synced).unwrap();
        let (saved, warning) = save.write("it", OLD);
        let warning = warning.unwrap();
        assert!(saved && warning.kind == Kind::Moved);
        assert!(warning.text.contains("synced/Game.sav, which is gone"));
        assert!(!synced.exists() && fs::symlink_metadata(&path).unwrap().is_file());
        fs::create_dir(&synced).unwrap();
        fs::write(synced.join("Game.sav"), b"P64 from before").unwrap();
        assert_eq!(save.write("it", NEW), (true, None));
        assert_eq!(fs::read(&path).unwrap(), NEW);
        let kept = fs::read(synced.join("Game.sav")).unwrap();
        assert_eq!(kept, b"P64 from before");
        fs::remove_dir_all(directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_turns_up_behind_a_link_is_not_replaced() {
        let directory = scratch("late");
        let path = directory.join("Game.sav");
        std::os::unix::fs::symlink("drive/Game.sav", &path).unwrap();
        let mut save = SaveFile::new(path.clone());
        assert_eq!(save.target(), path);
        // The drive is mounted after the game started without a save.
        let late = directory.join("drive/Game.sav");
        fs::create_dir(directory.join("drive")).unwrap();
        fs::write(&late, b"P64 hours of progress").unwrap();
        assert!(!save.is_also(&SaveFile::new(late.clone())));
        assert_eq!(save.write("it", NEW), (true, None));
        assert_eq!(fs::read(&late).unwrap(), b"P64 hours of progress");
        assert!(fs::symlink_metadata(&path).unwrap().is_file());
        assert_eq!(fs::read(&path).unwrap(), NEW);
        fs::remove_dir_all(directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_directory_that_cannot_be_flushed_is_noticed() {
        let directory = scratch("flush");
        assert!(flush_directory(&directory).is_ok());
        assert!(flush_directory(&directory.join("missing")).is_err());
        fs::remove_dir_all(directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_save_keeps_its_permissions_and_needs_no_readable_directory() {
        use std::os::unix::fs::PermissionsExt;

        let directory = scratch("mode");
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let set = |path: &Path, mode| {
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
        };
        // A new file is as readable as any other.
        let usual = directory.join("usual");
        fs::write(&usual, b"").unwrap();
        let path = directory.join("Game.sav");
        let mut save = SaveFile::new(path.clone());
        assert_eq!(save.write("it", OLD), (true, None));
        assert_eq!(mode(&path), mode(&usual));
        for kept in [0o640, 0o400] {
            set(&path, kept);
            assert_eq!(save.write("it", NEW), (true, None));
            assert_eq!(mode(&path), kept);
        }

        set(&directory, 0o300);
        // An administrator can read it anyway.
        let readable = File::open(&directory).is_ok();
        let (saved, warning) = save.write("it", OLD);
        set(&directory, 0o700);
        assert!(saved);
        assert_eq!(warning.is_none(), readable);
        assert!(warning.is_none_or(|warning| warning.kind == Kind::Unconfirmed));
        assert_eq!(fs::read(&path).unwrap(), OLD);
        fs::remove_dir_all(directory).unwrap();
    }
}
