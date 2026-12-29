// SPDX-License-Identifier: GPL-3.0-or-later

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Refuse aliases among outputs and between outputs and protected inputs.
/// The caller still owns the destination directory for the duration of a run.
pub fn check_output_paths(
    inputs: &[(&str, &Path)],
    outputs: &[(&str, &Path)],
) -> Result<(), String> {
    if outputs.is_empty() {
        return Ok(());
    }
    let mut paths = Vec::new();
    for &(name, path) in inputs {
        paths.push((name, path_identity(path, false)?));
    }
    for &(name, path) in outputs {
        let (resolved, file) = path_identity(path, true)?;
        if let Some((other, _)) = paths.iter().find(|(_, (earlier, handle))| {
            equal_paths(earlier, &resolved)
                || file.as_ref().is_some_and(|f| Some(f) == handle.as_ref())
        }) {
            return Err(format!(
                "{other} and {name} both name {}: each needs its own file",
                path.display()
            ));
        }
        paths.push((name, (resolved, file)));
    }
    Ok(())
}

/// Whether the output `output`, which need not exist, names the same file
/// as `existing`, by the rules of [`check_output_paths`]. An `existing` path
/// that can no longer be identified matches nothing; an `output` that cannot
/// be identified is an error.
pub fn output_aliases(existing: &Path, output: &Path) -> Result<bool, String> {
    let (resolved, file) = path_identity(output, true)?;
    let Ok((earlier, handle)) = path_identity(existing, false) else {
        return Ok(false);
    };
    Ok(equal_paths(&earlier, &resolved)
        || file.as_ref().is_some_and(|f| Some(f) == handle.as_ref()))
}

/// Whether two resolved paths name the same file by name alone: exactly, or
/// on Windows by its ordinary case and suffix aliases.
pub fn same_path_name(a: &Path, b: &Path) -> bool {
    equal_paths(a, b)
}

fn path_identity(
    path: &Path,
    output: bool,
) -> Result<(PathBuf, Option<same_file::Handle>), String> {
    let identify = || -> io::Result<_> {
        match fs::metadata(path) {
            Ok(metadata) => {
                if output && !metadata.is_file() && !metadata.is_dir() {
                    return Err(io::Error::other(
                        "a diagnostic destination must be a regular file",
                    ));
                }
                let handle = metadata
                    .is_file()
                    .then(|| same_file::Handle::from_path(path))
                    .transpose()?;
                Ok((fs::canonicalize(path)?, handle))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if output && fs::symlink_metadata(path).is_ok_and(|m| m.is_symlink()) {
                    return Err(io::Error::other(
                        "a diagnostic destination cannot be a dangling link",
                    ));
                }
                let name = path.file_name().ok_or(e)?;
                let resolved = fs::canonicalize(parent(path))
                    .map(|dir| dir.join(name))
                    .unwrap_or_else(|_| path.to_path_buf());
                Ok((resolved, None))
            }
            Err(e) => Err(e),
        }
    };
    identify().map_err(|e| format!("cannot identify {}: {e}", path.display()))
}

fn equal_paths(a: &Path, b: &Path) -> bool {
    #[cfg(windows)]
    {
        // For new names, account for ordinary Win32 case and suffix aliases.
        // Existing names also have a filesystem identity.
        a.to_string_lossy()
            .trim_end_matches([' ', '.'])
            .to_uppercase()
            == b.to_string_lossy()
                .trim_end_matches([' ', '.'])
                .to_uppercase()
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

/// Exclusive ownership of a save target or a profile lock file.
#[derive(Debug)]
pub struct SaveLock(File);

impl SaveLock {
    /// Acquire without waiting. Only a successful owner releases the lock.
    pub fn acquire(file: File) -> io::Result<Self> {
        file.try_lock()?;
        Ok(Self(file))
    }

    /// Read the exact file whose ownership was established.
    pub fn file(&self) -> &File {
        &self.0
    }
}

impl Drop for SaveLock {
    fn drop(&mut self) {
        // A concurrent spawn can retain a duplicate until exec. Closing only
        // our descriptor would keep the Unix lock alive past the next save.
        // Close remains the fallback. Preserve the actual publication result.
        let _ = self.0.unlock();
    }
}

/// Serialize cooperating local Windows writers in this directory from
/// comparison through replacement. Pass the actual publication path,
/// resolving any final symlink the writer intends to follow beforehand.
/// Windows byte-range locks would also
/// block reads through other handles and cannot cover a missing target.
/// Create exclusively so we never open or delete a pre-existing entry.
/// The OS releases the reservation on last close, even on process exit.
#[cfg(windows)]
pub fn lock_save_target(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;

    const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
    File::options()
        .write(true)
        .create_new(true)
        .share_mode(0)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
        .open(parent(path).join(".pinch64-publish.lock"))
        .map_err(|error| match error.kind() {
            io::ErrorKind::AlreadyExists => io::Error::new(
                io::ErrorKind::WouldBlock,
                ".pinch64-publish.lock already exists",
            ),
            _ => error,
        })
}

/// Coordinate local Linux save writers without blocking a running session.
/// Keep the returned guard alive from before reading the destination through
/// publication. Requires stable directories and links. A first publication
/// briefly excludes all other first publications in this directory.
/// The handle is the regular file itself, or its directory for a missing file.
#[cfg(target_os = "linux")]
pub fn lock_save_target(path: &Path) -> io::Result<SaveLock> {
    use std::io::ErrorKind;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

    // Opening a FIFO can block before we even reach the advisory lock.
    match File::options()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => {
            if !file.metadata()?.is_file() {
                return Err(io::Error::new(
                    ErrorKind::InvalidInput,
                    "expected a regular save file",
                ));
            }
            let guard = SaveLock::acquire(file)?;
            // A concurrent rename between open and lock can leave us
            // holding a lock on a retired inode. Retry against the new one.
            let locked = guard.file().metadata()?;
            let named = fs::metadata(path)?;
            if (locked.dev(), locked.ino()) != (named.dev(), named.ino()) {
                return Err(ErrorKind::WouldBlock.into());
            }
            Ok(guard)
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {
            // No inode to lock yet. Coordinate first publications (also
            // new conflict files) in this directory, without a sidecar.
            let directory = lock_save_directory(path)?;
            match fs::symlink_metadata(path) {
                Err(error) if error.kind() == ErrorKind::NotFound => Ok(directory),
                Err(error) => Err(error),
                Ok(_) => Err(ErrorKind::WouldBlock.into()),
            }
        }
        Err(error) => Err(error),
    }
}

#[cfg(target_os = "linux")]
fn lock_save_directory(path: &Path) -> io::Result<SaveLock> {
    SaveLock::acquire(File::open(parent(path))?)
}

#[derive(Debug)]
pub enum WriteStateError {
    /// The old destination still holds its previous bytes.
    BeforeReplacement(io::Error),
    /// The replacement is visible, but its directory could not be synced.
    DirectorySync(io::Error),
}

impl From<io::Error> for WriteStateError {
    fn from(error: io::Error) -> Self {
        Self::BeforeReplacement(error)
    }
}

impl fmt::Display for WriteStateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BeforeReplacement(error) => error.fmt(f),
            Self::DirectorySync(error) => {
                write!(
                    f,
                    "file was replaced but its directory could not be synced: {error}"
                )
            }
        }
    }
}

impl std::error::Error for WriteStateError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::BeforeReplacement(error) | Self::DirectorySync(error) => Some(error),
        }
    }
}

/// Replace a state file with complete, flushed bytes. On Unix, sync its
/// directory before acknowledging durability. A directory sync failure is
/// reported after replacement, so callers must consider the on-disk version
/// unconfirmed and retry the desired bytes. The caller owns the destination.
pub fn write_state(path: &Path, bytes: &[u8]) -> Result<(), WriteStateError> {
    let resolved;
    let path = if fs::symlink_metadata(path).is_ok_and(|m| m.is_symlink()) {
        match fs::canonicalize(path) {
            Ok(target) => {
                resolved = target;
                &resolved
            }
            // A dangling link is replaced by the new file.
            Err(e) if e.kind() == io::ErrorKind::NotFound => path,
            Err(e) => return Err(e.into()),
        }
    } else {
        path
    };
    let permissions = match fs::metadata(path) {
        Ok(metadata) => Some(metadata.permissions()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    publish_state_file(path, bytes, permissions, |stage| fs::rename(stage, path))
}

/// Publish progress in an adapter-owned profile. The final path component is
/// never followed, so a substituted link cannot redirect a save to other media.
pub fn write_owned_state(path: &Path, bytes: &[u8]) -> Result<(), WriteStateError> {
    SaveHistory::default().write(path, bytes, None)
}

fn owned_permissions(path: &Path) -> io::Result<Option<fs::Permissions>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => Ok(Some(metadata.permissions())),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a regular progress file",
        )),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Publish a state like [`write_owned_state`], and keep the one it replaces
/// as `replaced`, a name in the same directory. `keep` can decline that for
/// the one there, once no other window can change it. The new state is complete on
/// disk before any name changes, so a full disk changes nothing, and neither
/// does a rename that the system refuses. If the process ends in between,
/// [`settle_owned_states`] finds the state that was on its way.
pub fn replace_owned_state(
    path: &Path,
    replaced: &Path,
    bytes: &[u8],
    keep: impl FnOnce() -> io::Result<bool>,
) -> Result<(), WriteStateError> {
    let permissions = owned_permissions(path)?;
    publish_state_file(path, bytes, permissions, |stage| {
        let _directory = lock_state_directory(path)?;
        settle(path, replaced)?;
        let aside = aside(replaced);
        let moved = keep()? && rename_if_there(path, &aside)?;
        // Until the last rename, there is still a way back from a refusal.
        let published = rename(stage, path).and_then(|()| {
            if moved {
                rename(&aside, replaced).inspect_err(|_| {
                    let _ = rename(path, stage);
                })?;
            }
            Ok(())
        });
        published.inspect_err(|_| {
            if moved {
                let _ = rename(&aside, path);
            }
        })
    })
}

/// Publish what `edit` makes of a small file about the states beside it, once
/// no other window can replace any of them. False if it makes nothing. The
/// file at `path` stays until the new one is complete on disk.
pub fn edit_owned_state(
    path: &Path,
    edit: impl FnOnce() -> io::Result<Option<Vec<u8>>>,
) -> Result<bool, WriteStateError> {
    let _directory = lock_state_directory(path)?;
    let Some(bytes) = edit()? else {
        return Ok(false);
    };
    let permissions = owned_permissions(path)?;
    publish_state_file(path, &bytes, permissions, |stage| rename(stage, path))?;
    Ok(true)
}

/// Exchange a state with the one that [`replace_owned_state`] kept, if
/// `unchanged` still says so once no other window can replace either. Nothing
/// is copied, so a full disk doesn't matter. `path` may be missing. If the
/// process ends before this returns, [`settle_owned_states`] finds both.
pub fn swap_owned_states(
    path: &Path,
    replaced: &Path,
    unchanged: impl FnOnce() -> io::Result<bool>,
) -> io::Result<bool> {
    let _directory = lock_state_directory(path)?;
    settle(path, replaced)?;
    if !unchanged()? {
        return Ok(false);
    }
    let aside = aside(replaced);
    let moved = rename_if_there(path, &aside)?;
    let swapped = rename(replaced, path).and_then(|()| {
        if moved {
            rename(&aside, replaced).inspect_err(|_| {
                let _ = rename(path, replaced);
            })?;
        }
        Ok(())
    });
    if let Err(error) = swapped {
        if moved {
            let _ = rename(&aside, path);
        }
        return Err(error);
    }
    // Both states are on disk already. After a power cut, either order will do.
    #[cfg(unix)]
    let _ = File::open(parent(path)).and_then(|directory| directory.sync_all());
    Ok(true)
}

/// Finish or take back what the end of a process interrupted in
/// [`replace_owned_state`] or [`swap_owned_states`], so that both states have
/// a name again.
pub fn settle_owned_states(path: &Path, replaced: &Path) -> io::Result<()> {
    if !fs::exists(aside(replaced))? {
        return Ok(());
    }
    let _directory = lock_state_directory(path)?;
    settle(path, replaced)
}

/// Where the state that leaves `path` waits until `replaced` is free.
fn aside(replaced: &Path) -> PathBuf {
    replaced.with_added_extension("aside")
}

/// The caller has the lock, so nothing else is under way.
fn settle(path: &Path, replaced: &Path) -> io::Result<()> {
    // With a state in `path`, either `replaced` went there, or a new one did.
    let name = if fs::exists(path)? { replaced } else { path };
    rename_if_there(&aside(replaced), name).map(|_| ())
}

fn rename(from: &Path, to: &Path) -> io::Result<()> {
    fs::rename(from, to)?;
    #[cfg(test)]
    tests::after_rename();
    Ok(())
}

fn rename_if_there(from: &Path, to: &Path) -> io::Result<bool> {
    match rename(from, to) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// Keep other windows from renaming states in this directory. Each holds it
/// for a few renames or one small file, so wait for that long.
fn lock_state_directory(path: &Path) -> io::Result<impl Sized> {
    let mut tries = 100;
    loop {
        #[cfg(not(windows))]
        let locked = File::open(parent(path)).and_then(SaveLock::acquire);
        #[cfg(windows)]
        let locked = lock_save_target(path);
        match locked {
            // Windows denies access to a lock file on its way out.
            Err(error)
                if tries > 0
                    && (error.kind() == io::ErrorKind::WouldBlock
                        || cfg!(windows) && error.kind() == io::ErrorKind::PermissionDenied) =>
            {
                tries -= 1;
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            locked => return locked,
        }
    }
}

/// Cleanup hint for one locked profile save. The on-disk contents are
/// always revalidated before removal, even for a remembered path.
#[derive(Default)]
pub struct SaveHistory {
    /// The version at mount and the latest copies of earlier mounts.
    mounted: Vec<PathBuf>,
    whole: Option<PathBuf>,
    /// The whole save before the one that a restart may have interrupted.
    interrupted: Option<PathBuf>,
    last: Option<PathBuf>,
    older: Option<PathBuf>,
}

impl SaveHistory {
    /// Requests for which a save must stand still to count as a whole one,
    /// about ten seconds. Games can pause between parts of the same save.
    /// Hexen does so for up to 211 requests on a Controller Pak. A longer
    /// interval only keeps an earlier whole save.
    pub const WHOLE_REQUESTS: u32 = 600;

    /// Publish the guest's progress using the same lock and comparison rules
    /// as [Self::write]. Protect a settled version through the successive
    /// writes of the next save, even on a mount that started with blank media.
    pub fn write_progress(
        &mut self,
        path: &Path,
        bytes: &[u8],
        previous: Option<&[u8]>,
        unchanged_requests: u32,
    ) -> Result<(), WriteStateError> {
        if let Some(old) =
            previous.filter(|old| unchanged_requests >= Self::WHOLE_REQUESTS && *old != bytes)
        {
            self.keep_whole(path, old);
        }
        self.write(path, bytes, previous)
    }

    /// Keep the existing file's recovery copy for this mount. A single guest
    /// save can span many publications before its final checksum or directory entry.
    /// The first replacement still creates and validates the copy as usual.
    ///
    /// The existing file can itself be part of a save that an earlier mount did
    /// not finish. That mount usually left up to three later parts beside the
    /// last whole save: the two it kept, and one it had no time to remove. Keep
    /// its latest four copies for this mount too.
    pub fn for_mounted_media(path: &Path, original: &[u8]) -> Self {
        let original = path
            .with_added_extension("previous")
            .join(previous_save_name(original));
        let mut mounted = earlier_generations(&original);
        mounted.truncate(4);
        mounted.push(original);
        Self {
            mounted,
            ..Self::default()
        }
    }

    /// Keep the recovery copy of these bytes, which the next [`Self::write`]
    /// replaces, until this names others. Call it for a version that the guest
    /// finished, so that the parts of its next save cannot rotate that out.
    pub fn keep_whole(&mut self, path: &Path, outgoing: &[u8]) {
        self.whole = Some(
            path.with_added_extension("previous")
                .join(previous_save_name(outgoing)),
        );
    }

    /// The guest restarted, perhaps in the middle of a save. What it left can
    /// then stand still like a whole one, so keep the last whole save apart
    /// from later ones, until the next such restart.
    pub fn interrupted(&mut self) {
        if self.whole.is_some() {
            self.interrupted.clone_from(&self.whole);
        }
    }

    /// Replace profile progress while retaining the supplied, previously confirmed
    /// raw bytes. The caller owns the profile and checks the destination under its
    /// publication lock. Supply confirmed bytes even if the active file has
    /// disappeared. Pass None for a first save with no prior file.
    pub fn write(
        &mut self,
        path: &Path,
        bytes: &[u8],
        previous: Option<&[u8]>,
    ) -> Result<(), WriteStateError> {
        let permissions = owned_permissions(path)?;
        let previous = previous.filter(|old| *old != bytes);
        let mut retained = None;
        let result = publish_state_file(path, bytes, permissions, |stage| {
            // Stage first. A full disk or failed flush must leave both the active
            // save and the last recovery copy alone.
            if let Some(old) = previous {
                retained = Some(retain_previous(path, old)?);
            }
            fs::rename(stage, path)
        });
        if let Some(copy) = retained {
            self.finish_replacement(copy, bytes.len(), &result);
        }
        result
    }

    fn keeps(&self, path: &Path) -> bool {
        self.whole
            .iter()
            .chain(&self.interrupted)
            .chain(&self.mounted)
            .any(|kept| kept == path)
    }

    fn finish_replacement(
        &mut self,
        copy: PathBuf,
        size: usize,
        result: &Result<(), WriteStateError>,
    ) {
        self.older = match result {
            Ok(()) => {
                let (last, older) = (self.last.take(), self.older.take());
                prune_previous(&copy, size, last, older, |path| self.keeps(path))
            }
            // Rename succeeded. Remember the new order even if the caller
            // retries with identical bytes, but never prune on a failed sync.
            Err(WriteStateError::DirectorySync(_)) => self.last.take(),
            Err(WriteStateError::BeforeReplacement(_)) => return,
        };
        self.last = Some(copy);
    }
}

/// Filename for the raw previous generation of a profile save.
pub fn previous_save_name(bytes: &[u8]) -> String {
    format!("pinch64-{}.raw", crate::sha256_hex(bytes))
}

fn read_generation(path: &Path, size: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(size as u64 + 1)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

// Content names let a retry reuse a complete copy without overwriting a
// different one. A failure here is always before the primary replacement.
fn retain_previous(path: &Path, bytes: &[u8]) -> io::Result<PathBuf> {
    let directory = path.with_added_extension("previous");
    match fs::create_dir(&directory) {
        Ok(()) => {}
        Err(error)
            if error.kind() == io::ErrorKind::AlreadyExists
                && fs::symlink_metadata(&directory)?.is_dir() => {}
        Err(error) => return Err(error),
    }
    let copy = directory.join(previous_save_name(bytes));
    match fs::symlink_metadata(&copy) {
        Ok(metadata)
            if metadata.is_file()
                && metadata.len() == bytes.len() as u64
                && read_generation(&copy, bytes.len())? == bytes =>
        {
            // It went out again now, which orders it after reopening.
            // That is only a hint, so go on without it.
            let _ = File::options()
                .write(true)
                .open(&copy)
                .and_then(|file| file.set_modified(std::time::SystemTime::now()));
            #[cfg(unix)]
            File::open(&directory)?.sync_all()?;
        }
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "occupied recovery file",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            // This private directory is covered by the same lifetime
            // profile lock. Use ordinary staging so autosave continues to
            // work on filesystems without hard links.
            write_owned_state(&copy, bytes).map_err(|error| match error {
                WriteStateError::BeforeReplacement(e) | WriteStateError::DirectorySync(e) => e,
            })?;
        }
        Err(error) => return Err(error),
    }
    #[cfg(unix)]
    File::open(parent(path))?.sync_all()?;
    Ok(copy)
}

/// Whether a recovery copy still holds the bytes it is named for.
fn is_generation(path: &Path, size: usize) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() == size as u64)
        && read_generation(path, size)
            .is_ok_and(|bytes| path == path.with_file_name(previous_save_name(&bytes)))
}

/// Intact copies beside this one, the latest first. Modification time is
/// only a hint, and a tied or missing one falls back to the filename.
fn earlier_generations(original: &Path) -> Vec<PathBuf> {
    /// More than any save has. A Game Boy save can change its length.
    const LARGEST: u64 = 1 << 20;

    let Ok(entries) = fs::read_dir(parent(original)) else {
        return Vec::new();
    };
    let mut found: Vec<_> = entries
        .take(16)
        .flatten()
        .filter_map(|entry| {
            let (path, metadata) = (entry.path(), entry.metadata().ok()?);
            (path != original
                && path.extension().is_some_and(|ext| ext == "raw")
                && metadata.len() <= LARGEST
                && is_generation(&path, metadata.len() as usize))
            .then(|| (metadata.modified().ok(), path))
        })
        .collect();
    found.sort_unstable();
    found.into_iter().rev().map(|(_, path)| path).collect()
}

// Only after confirmation. Leave interrupted stages, links, unrelated files
// and edited copies alone. Failed cleanup costs space, not a failed save.
fn prune_previous(
    retained: &Path,
    size: usize,
    last: Option<PathBuf>,
    older: Option<PathBuf>,
    keeps: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    // Spend up to two of the 16 checks on known generations. A stable
    // prefix of unrelated entries must not hide every new recovery file.
    let directory = parent(retained);
    let mut paths: Vec<_> = [last.clone(), older]
        .into_iter()
        .flatten()
        .filter(|path| parent(path) == directory)
        .collect();
    if let Ok(entries) = fs::read_dir(directory) {
        let budget = 16 - paths.len();
        paths.extend(entries.take(budget).flatten().map(|entry| entry.path()));
    }
    paths.sort_unstable();
    paths.dedup();
    paths.retain(|path| path != retained && path.extension().is_some_and(|ext| ext == "raw"));

    // Keep one more distinct copy in addition to the outgoing save.
    // Prefer known publication order. On reopen, modification time is
    // only a hint; a tied or missing timestamp falls back to filename.
    paths.sort_by_cached_key(|path| {
        let modified = fs::symlink_metadata(path).and_then(|m| m.modified()).ok();
        (Some(path) == last.as_ref(), modified)
    });
    let mut keep = None;
    for path in paths.into_iter().rev() {
        // One that stays anyway is only read as the candidate for `keep`.
        if keep.is_some() && keeps(&path) {
            continue;
        }
        if is_generation(&path, size) {
            if keep.is_none() {
                keep = Some(path);
            } else {
                let _ = fs::remove_file(path);
            }
        }
    }
    keep
}

/// Publish a complete new profile file without replacing even a racing
/// destination. An interrupted cleanup can leave an extra staging name, which
/// future writers never reuse.
pub fn create_owned_state(path: &Path, bytes: &[u8]) -> Result<(), WriteStateError> {
    // A no-clobber link alone cannot stop a concurrent first save from
    // replacing this import after it already checked for an absent file.
    #[cfg(target_os = "linux")]
    let _directory = lock_save_directory(path)?;
    #[cfg(windows)]
    let _directory = lock_save_target(path)?;
    publish_state_file(path, bytes, None, |stage| {
        publish_new(stage, path, |stage, path| fs::hard_link(stage, path))
    })
}

/// Give a complete staged file its name unless something already has it.
fn publish_new(
    stage: &Path,
    path: &Path,
    link: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> io::Result<()> {
    match link(stage, path) {
        Ok(()) => {
            // Once linked, the destination exists. A leftover temporary name
            // is not a failed publication and must not trigger another import.
            let _ = fs::remove_file(stage);
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Err(error),
        // FAT and exFAT have no hard links. Move the complete stage without
        // replacing an occupied name. Reserving it with an empty file can
        // strand an unusable card or owner record on process exit.
        Err(_) => {
            #[cfg(windows)]
            let (stage, path) = (publication_path(stage)?, publication_path(path)?);
            let mut staged = tempfile::TempPath::try_from_path(stage)?;
            // publish_state_file already owns cleanup on failure.
            staged.disable_cleanup(true);
            staged.persist_noclobber(path).map_err(io::Error::from)
        }
    }
}

#[cfg(windows)]
fn publication_path(file: &Path) -> io::Result<PathBuf> {
    use std::ffi::OsString;
    use std::path::{Component, Prefix};

    // tempfile passes names directly to Win32. Normalize the whole name
    // before extending it. Resolving the parent separately can trim a space,
    // and some writable volumes cannot resolve a final path by handle.
    let absolute = std::path::absolute(file)?;
    let name = file.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    // Require an ordinary file, with no stream, trailing separator or
    // change to the leaf under Win32 normalization.
    if name.as_encoded_bytes().contains(&b':')
        || !file
            .as_os_str()
            .as_encoded_bytes()
            .ends_with(name.as_encoded_bytes())
        || absolute.file_name() != Some(name)
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut parts = absolute.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    let mut extended = OsString::from(r"\\?\");
    match prefix.kind() {
        Prefix::Disk(_) => extended.push(&absolute),
        Prefix::UNC(server, share) => {
            extended.push(r"UNC\");
            extended.push(server);
            extended.push(r"\");
            extended.push(share);
            extended.push(parts.as_path());
        }
        kind if kind.is_verbatim() => return Ok(absolute),
        _ => return Err(io::ErrorKind::InvalidInput.into()),
    }
    Ok(extended.into())
}

fn publish_state_file(
    path: &Path,
    bytes: &[u8],
    permissions: Option<fs::Permissions>,
    publish: impl FnOnce(&Path) -> io::Result<()>,
) -> Result<(), WriteStateError> {
    #[cfg(unix)]
    let dir = File::open(parent(path))?;
    let (partial, mut file) = create_staging_file(path)?;
    // Give the replacement the old file's mode before writing any data.
    // The open handle can still write if the old file was read-only.
    let written = (|| {
        if let Some(permissions) = permissions {
            file.set_permissions(permissions)?;
        }
        file.write_all(bytes)?;
        file.sync_all()
    })();
    drop(file);
    if let Err(e) = written.and_then(|()| publish(&partial)) {
        let _ = fs::remove_file(&partial);
        return Err(e.into());
    }
    #[cfg(unix)]
    dir.sync_all().map_err(WriteStateError::DirectorySync)?;
    Ok(())
}

/// Open a live diagnostic stream after checking output paths. A new stream
/// replaces only the requested name, leaving other hard links intact. As with
/// File::create, readers may see an empty file or a prefix during the run.
pub fn create_output_stream(path: &Path) -> io::Result<File> {
    match OpenOptions::new().write(true).create_new(true).open(path) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        opened => return opened,
    }
    // Follow a file symlink and require write access even when the parent
    // directory permits replacement. Never truncate the original inode.
    let target = fs::canonicalize(path)?;
    let permissions = OpenOptions::new()
        .write(true)
        .open(&target)?
        .metadata()?
        .permissions();
    let (stage, file) = create_staging_file(&target)?;
    if let Err(error) = file
        .set_permissions(permissions)
        .and_then(|()| fs::rename(&stage, &target))
    {
        drop(file);
        let _ = fs::remove_file(stage);
        return Err(error);
    }
    Ok(file)
}

fn create_staging_file(path: &Path) -> io::Result<(PathBuf, File)> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);

    let partial = path.with_added_extension("partial");
    let first_error = match options.open(&partial) {
        // The destination can fit even when its added suffix does not.
        Err(e) if e.kind() == io::ErrorKind::InvalidFilename => e,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists && !partial.is_dir() => e,
        opened => return opened.map(|file| (partial, file)),
    };
    // An interrupted run or an unrelated file may occupy the normal stage.
    // Leave it intact. A new attempt needs a name it can create exclusively.
    for _ in 0..32 {
        let serial = NEXT.fetch_add(1, Ordering::Relaxed);
        let alternative =
            path.with_file_name(format!(".pinch64-{}-{serial}.partial", std::process::id()));
        match options.open(&alternative) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            opened => return opened.map(|file| (alternative, file)),
        }
    }
    Err(first_error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[cfg(windows)]
    #[test]
    fn a_reader_without_delete_sharing_holds_the_previous_save() {
        use std::os::windows::fs::OpenOptionsExt;

        // Editors, backup tools and scanners can open a save without
        // FILE_SHARE_DELETE. Windows then refuses to rename over it.
        const FILE_SHARE_READ: u32 = 1;
        let dir = std::env::temp_dir().join(format!("pinch64-held-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("save");
        let copy = path
            .with_added_extension("previous")
            .join(previous_save_name(b"old"));
        let names = || {
            let mut names: Vec<_> = fs::read_dir(&dir)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect();
            names.sort();
            names
        };
        fs::write(&path, b"old").unwrap();
        let reader = File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&path)
            .unwrap();

        // Both writers report the failure before replacement, keep the
        // previous bytes and remove their staging file.
        assert!(matches!(
            write_state(&path, b"new"),
            Err(WriteStateError::BeforeReplacement(_))
        ));
        assert_eq!(fs::read(&path).unwrap(), b"old");
        assert_eq!(names(), ["save"]);
        let mut history = SaveHistory::default();
        for _ in 0..2 {
            assert!(matches!(
                history.write(&path, b"new", Some(b"old")),
                Err(WriteStateError::BeforeReplacement(_))
            ));
            assert_eq!(fs::read(&path).unwrap(), b"old");
            assert_eq!(fs::read(&copy).unwrap(), b"old");
            assert_eq!(names(), ["save", "save.previous"]);
        }

        // The same writes succeed once the reader closes.
        drop(reader);
        history.write(&path, b"new", Some(b"old")).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new");
        assert_eq!(fs::read(&copy).unwrap(), b"old");
        write_state(&path, b"newer").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"newer");
        assert_eq!(names(), ["save", "save.previous"]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_failed_directory_sync_advances_history_without_pruning() {
        let dir = std::env::temp_dir().join(format!("pinch64-history-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("save");
        let raw = |bytes| {
            path.with_added_extension("previous")
                .join(previous_save_name(bytes))
        };
        let mut history = SaveHistory::default();
        fs::write(&path, b"0").unwrap();
        history.write(&path, b"A", Some(b"0")).unwrap();
        history.write(&path, b"B", Some(b"A")).unwrap();

        // The rename is visible even though its durability is uncertain.
        let copy = retain_previous(&path, b"B").unwrap();
        fs::write(&path, b"C").unwrap();
        history.finish_replacement(
            copy,
            1,
            &Err(WriteStateError::DirectorySync(io::Error::other("test"))),
        );
        assert_eq!(fs::read(raw(b"0")).unwrap(), b"0");
        assert_eq!(fs::read(raw(b"A")).unwrap(), b"A");
        assert_eq!(fs::read(raw(b"B")).unwrap(), b"B");
        history.write(&path, b"C", Some(b"C")).unwrap();
        history.write(&path, b"D", Some(b"C")).unwrap();
        assert_eq!(fs::read(raw(b"B")).unwrap(), b"B");
        assert_eq!(fs::read(raw(b"C")).unwrap(), b"C");
        assert!(!raw(b"A").exists());
        assert!(!raw(b"0").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn exit_during_first_publication() {
        use std::process::{self, Command};

        const CHILD: &str = "PINCH64_TEST_EXIT_AT_LINK";
        const EXIT: i32 = 73;
        let scratch = |pid, point| std::env::temp_dir().join(format!("pinch64-exit-{pid}-{point}"));
        let parent_pid = std::env::var(CHILD)
            .ok()
            .and_then(|s| s.parse::<u32>().ok());
        if let Some(pid) = parent_pid {
            // A stray environment variable must never allow writing into
            // the caller's working directory or recursively spawning children.
            let point = ["before", "after"]
                .into_iter()
                .find(|point| same_file::is_same_file(".", scratch(pid, *point)).unwrap_or(false))
                .expect("child must run inside the parent's scratch directory");
            let path = Path::new("save");
            let _owner = lock_save_target(path).unwrap();
            publish_state_file(path, b"import", None, |stage| {
                if point == "after" {
                    fs::hard_link(stage, path)?;
                }
                assert!(lock_save_target(Path::new("other")).is_err());
                // No Rust destructors or staging cleanup. The OS must release
                // the directory reservation even if the link is already live.
                process::exit(EXIT);
            })
            .unwrap();
            unreachable!();
        }
        for point in ["before", "after"] {
            let dir = scratch(process::id(), point);
            fs::create_dir(&dir).unwrap();
            let child = Command::new(std::env::current_exe().unwrap())
                .current_dir(&dir)
                .args(["--exact", "storage::tests::exit_during_first_publication"])
                .env(CHILD, process::id().to_string())
                // Resolve a relative Unix TMPDIR before changing the child cwd.
                .env("TMPDIR", std::path::absolute(std::env::temp_dir()).unwrap())
                .output()
                .unwrap();
            assert_eq!(child.status.code(), Some(EXIT), "{child:?}");

            let path = dir.join("save");
            let stage = path.with_added_extension("partial");
            assert_eq!(fs::read(&stage).unwrap(), b"import");
            if point == "before" {
                assert!(!path.try_exists().unwrap());
                create_owned_state(&path, b"retry!").unwrap();
                assert_eq!(fs::read(&path).unwrap(), b"retry!");
            } else {
                assert_eq!(fs::read(&path).unwrap(), b"import");
                assert!(matches!(
                    create_owned_state(&path, b"retry!"),
                    Err(WriteStateError::BeforeReplacement(error))
                        if error.kind() == io::ErrorKind::AlreadyExists
                ));
                assert_eq!(fs::read(&path).unwrap(), b"import");
                let _owner = lock_save_target(&path).unwrap();
                write_owned_state(&path, b"played").unwrap();
                assert_eq!(fs::read(&path).unwrap(), b"played");
            }
            assert_eq!(fs::read(&stage).unwrap(), b"import");
            fs::remove_dir_all(dir).unwrap();
        }
    }

    #[cfg(windows)]
    #[test]
    fn publication_reservation_preserves_existing_names_and_excludes_imports() {
        let dir = std::env::temp_dir().join(format!("pinch64-reserve-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("save");
        let marker = dir.join(".pinch64-publish.lock");
        fs::write(&marker, b"unrelated").unwrap();
        assert!(lock_save_target(&path).is_err());
        assert_eq!(fs::read(&marker).unwrap(), b"unrelated");
        fs::remove_file(&marker).unwrap();

        let owner = lock_save_target(&path).unwrap();
        assert!(create_owned_state(&path, b"import").is_err());
        assert!(!path.exists());
        drop(owner);
        assert!(!marker.exists());
        create_owned_state(&path, b"import").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"import");
        assert!(!marker.exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_duplicate_held_until_exec_does_not_extend_save_ownership() {
        let dir = std::env::temp_dir().join(format!("pinch64-spawn-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("progress");
        for existing in [false, true] {
            if existing {
                fs::write(&path, b"saved").unwrap();
            }
            let owner = lock_save_target(&path).unwrap();
            // try_clone shares the same open file description as an
            // inherited descriptor between fork and exec.
            let inherited = owner.file().try_clone().unwrap();
            for _ in 0..2 {
                assert_eq!(
                    lock_save_target(&path).unwrap_err().kind(),
                    io::ErrorKind::WouldBlock
                );
            }
            drop(owner);
            let next = lock_save_target(&path).unwrap();
            drop(inherited);
            assert_eq!(
                lock_save_target(&path).unwrap_err().kind(),
                io::ErrorKind::WouldBlock
            );
            drop(next);
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_new_file_needs_no_hard_links() {
        let dir = std::env::temp_dir().join(format!("pinch64-no-links-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let (stage, path) = (dir.join("stage"), dir.join("card.mpk"));
        let refused = |_: &Path, _: &Path| Err(io::ErrorKind::PermissionDenied.into());
        fs::write(&stage, b"new").unwrap();
        publish_new(&stage, &path, refused).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new");
        assert!(!stage.exists());
        // An existing file stays, whichever way the link fails.
        fs::write(&stage, b"other").unwrap();
        let error = publish_new(&stage, &path, refused).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&path).unwrap(), b"new");
        assert_eq!(fs::read(&stage).unwrap(), b"other");

        // Another writer takes the name after staging. Only our stage
        // belongs to the failed publication.
        let owner = dir.join("card.owner");
        let result = publish_state_file(&owner, b"ours", None, |stage| {
            fs::write(&owner, b"theirs")?;
            publish_new(stage, &owner, refused)
        });
        assert!(matches!(
            result,
            Err(WriteStateError::BeforeReplacement(error))
                if error.kind() == io::ErrorKind::AlreadyExists
        ));
        assert_eq!(fs::read(&owner).unwrap(), b"theirs");
        assert!(!owner.with_added_extension("partial").try_exists().unwrap());
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn publication_requires_a_plain_windows_filename() {
        for path in [
            r"D:\saves\C:card.mpk",
            r"D:\saves\slot:card.mpk",
            r"D:\saves\card.mpk.",
            r"D:\saves\card.mpk ",
            r"D:\saves\card.mpk\",
        ] {
            assert_eq!(
                publication_path(Path::new(path)).unwrap_err().kind(),
                io::ErrorKind::InvalidInput,
                "{path}"
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn publication_preserves_complete_windows_names_without_a_directory_lookup() {
        // Path conversion only. No drive, share or directory has to exist.
        for (path, extended) in [
            (r"D:\saves\..\dir \card.mpk", r"\\?\D:\dir \card.mpk"),
            (
                r"\\server\share\saves\card.mpk",
                r"\\?\UNC\server\share\saves\card.mpk",
            ),
        ] {
            for input in [path, extended] {
                assert_eq!(
                    publication_path(Path::new(input)).unwrap().as_os_str(),
                    extended
                );
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn publishing_without_links_keeps_the_directory_that_received_the_stage() {
        let root = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(root.path()).unwrap();
        let other = base.join("dir");
        let intended = base.join("dir ");
        fs::create_dir(&other).unwrap();
        fs::create_dir(&intended).unwrap();
        let unrelated = other.join("card.mpk.partial");
        fs::write(&unrelated, b"unrelated").unwrap();

        // In an ordinary Windows path the space in an intermediate component
        // matters, even though a final component can lose its trailing space.
        let path = root.path().join("dir ").join("card.mpk");
        publish_state_file(&path, b"ours", None, |stage| {
            publish_new(stage, &path, |_, _| {
                Err(io::ErrorKind::PermissionDenied.into())
            })
        })
        .unwrap();
        assert_eq!(fs::read(&unrelated).unwrap(), b"unrelated");
        assert!(!other.join("card.mpk").try_exists().unwrap());
        assert_eq!(fs::read(intended.join("card.mpk")).unwrap(), b"ours");
        assert!(!intended.join("card.mpk.partial").try_exists().unwrap());
        root.close().unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_new_file_without_links_can_have_a_long_stage_or_destination() {
        use std::os::windows::ffi::OsStrExt;

        let root = tempfile::tempdir().unwrap();
        let len = |path: &Path| path.as_os_str().encode_wide().count();
        // A normal profile path can put just the .partial name beyond
        // MAX_PATH. One more directory puts both names over the limit.
        let paks = root
            .path()
            .join("p".repeat(184usize.saturating_sub(len(root.path()))));
        for dir in [&paks, &paks.join("further")] {
            fs::create_dir_all(dir).unwrap();
            let path = dir.join(format!("{}.mpk", "a".repeat(64)));
            let partial = path.with_added_extension("partial");
            assert!(len(&partial) >= 260);
            let publish = |bytes| {
                publish_state_file(&path, bytes, None, |stage| {
                    publish_new(stage, &path, |_, _| {
                        Err(io::ErrorKind::PermissionDenied.into())
                    })
                })
            };
            publish(b"new").unwrap();
            assert!(matches!(
                publish(b"other"),
                Err(WriteStateError::BeforeReplacement(error))
                    if error.kind() == io::ErrorKind::AlreadyExists
            ));
            assert_eq!(fs::read(&path).unwrap(), b"new");
            assert!(!partial.try_exists().unwrap());
        }
        root.close().unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn first_publication_without_links_exposes_the_name_only_once() {
        use rustix::fs::inotify::{self, CreateFlags, WatchFlags};
        use std::mem::MaybeUninit;

        let dir = tempfile::tempdir().unwrap();
        let stage = dir.path().join("stage");
        let path = dir.path().join("card.mpk");
        fs::write(&stage, b"complete").unwrap();
        // A check after return misses an empty file created and then
        // replaced. Observe both ways a name can appear, without polling.
        let events = inotify::init(CreateFlags::NONBLOCK | CreateFlags::CLOEXEC).unwrap();
        inotify::add_watch(
            &events,
            dir.path(),
            WatchFlags::CREATE | WatchFlags::MOVED_TO,
        )
        .unwrap();
        publish_new(&stage, &path, |_, _| {
            Err(io::ErrorKind::PermissionDenied.into())
        })
        .unwrap();
        let mut buf = [MaybeUninit::uninit(); 1024];
        let mut reader = inotify::Reader::new(events, &mut buf);
        assert_eq!(reader.next().unwrap().file_name(), Some(c"card.mpk"));
        assert!(
            matches!(reader.next(), Err(rustix::io::Errno::WOULDBLOCK)),
            "the destination was published twice"
        );
        assert_eq!(fs::read(&path).unwrap(), b"complete");
    }

    #[test]
    fn creating_progress_never_replaces_a_destination_or_an_occupied_stage() {
        let dir = std::env::temp_dir().join(format!("pinch64-create-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("card");
        let stage = path.with_added_extension("partial");
        fs::write(&stage, b"interrupted").unwrap();
        create_owned_state(&path, b"first").unwrap();
        assert!(matches!(
            create_owned_state(&path, b"second"),
            Err(WriteStateError::BeforeReplacement(_))
        ));
        assert_eq!(fs::read(&path).unwrap(), b"first");
        assert_eq!(fs::read(&stage).unwrap(), b"interrupted");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn staging_can_replace_a_file_whose_name_has_no_room_for_a_suffix() {
        let dir = std::env::temp_dir().join(format!("pinch64-long-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("x".repeat(248));
        fs::write(&path, b"old").unwrap();
        create_output_stream(&path)
            .unwrap()
            .write_all(b"new")
            .unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new");
        write_state(&path, b"complete").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"complete");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_live_stream_follows_a_symlink_without_truncating_archived_links() {
        let dir = std::env::temp_dir().join(format!("pinch64-stream-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let target = dir.join("pcm");
        let archive = dir.join("previous");
        let link = dir.join("link");
        fs::write(&target, b"old").unwrap();
        fs::hard_link(&target, &archive).unwrap();
        std::os::unix::fs::symlink("pcm", &link).unwrap();
        let blocked = target.with_added_extension("partial");
        fs::create_dir(&blocked).unwrap();
        assert!(create_output_stream(&link).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"old");
        fs::remove_dir(blocked).unwrap();

        let mut stream = create_output_stream(&link).unwrap();
        stream.write_all(b"new").unwrap();
        assert!(link.is_symlink());
        assert_eq!(fs::read(&target).unwrap(), b"new");
        assert_eq!(fs::read(&archive).unwrap(), b"old");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn output_identity_covers_new_names_and_existing_symbolic_links() {
        let dir = std::env::temp_dir().join(format!("pinch64-output-{}", std::process::id()));
        let sub = dir.join("sub");
        fs::create_dir_all(&sub).unwrap();
        let state = dir.join("state");
        let respelled = sub.join("../state");
        assert!(check_output_paths(&[], &[("first", &state), ("second", &respelled)]).is_err());
        assert!(!state.exists());
        let distinct = sub.join("state");
        check_output_paths(&[], &[("first", &state), ("second", &distinct)]).unwrap();
        #[cfg(unix)]
        {
            fs::write(&state, b"original").unwrap();
            let link = sub.join("link");
            std::os::unix::fs::symlink(&state, &link).unwrap();
            assert!(check_output_paths(&[("source", &state)], &[("export", &link)]).is_err());
            assert_eq!(fs::read(&state).unwrap(), b"original");
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn output_aliases_matches_like_check_output_paths_and_ignores_lost_inputs() {
        let dir = std::env::temp_dir().join(format!("pinch64-aliases-{}", std::process::id()));
        let sub = dir.join("sub");
        fs::create_dir_all(&sub).unwrap();
        let new = dir.join("new");
        assert!(output_aliases(&new, &sub.join("../new")).unwrap());
        assert!(!output_aliases(&new, &sub.join("new")).unwrap());
        #[cfg(unix)]
        {
            let held = dir.join("held");
            fs::write(&held, b"held").unwrap();
            let link = dir.join("link");
            std::os::unix::fs::symlink(&held, &link).unwrap();
            assert!(output_aliases(&held, &link).unwrap());
        }
        // An input whose directory is gone matches nothing, without error.
        let lost = sub.join("lost");
        fs::remove_dir_all(&sub).unwrap();
        fs::write(&sub, b"a file now").unwrap();
        assert!(!output_aliases(&lost, &dir.join("other")).unwrap());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_replaced_state_and_its_successor_change_places() {
        let dir = tempfile::tempdir().unwrap();
        let [slot, replaced] = ["slot", "replaced"].map(|name| dir.path().join(name));
        let read = |path: &Path| fs::read(path).ok();
        let replace = |bytes: &[u8]| replace_owned_state(&slot, &replaced, bytes, || Ok(true));
        replace(b"first").unwrap();
        assert_eq!(read(&replaced), None);
        replace(b"second").unwrap();
        replace(b"third").unwrap();
        let kept = || [read(&slot), read(&replaced)].map(Option::unwrap);
        assert_eq!(kept(), [&b"third"[..], b"second"]);

        assert!(!swap_owned_states(&slot, &replaced, || Ok(false)).unwrap());
        assert_eq!(kept(), [&b"third"[..], b"second"]);
        assert!(swap_owned_states(&slot, &replaced, || Ok(true)).unwrap());
        assert_eq!(kept(), [&b"second"[..], b"third"]);
        replace_owned_state(&slot, &replaced, b"same", || Ok(false)).unwrap();
        assert_eq!(kept(), [&b"same"[..], b"third"]);
        fs::remove_file(&slot).unwrap();
        assert!(swap_owned_states(&slot, &replaced, || Ok(true)).unwrap());
        assert_eq!(
            [read(&slot), read(&replaced)],
            [Some(b"third".into()), None]
        );

        // Nothing to go back to, and nowhere to keep the old one.
        assert!(swap_owned_states(&slot, &replaced, || Ok(true)).is_err());
        assert_eq!(read(&slot).unwrap(), b"third");
        fs::create_dir_all(replaced.join("in the way")).unwrap();
        assert!(matches!(
            replace(b"fourth"),
            Err(WriteStateError::BeforeReplacement(_))
        ));
        assert_eq!(read(&slot).unwrap(), b"third");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
    }

    thread_local! {
        /// Ends the process after so many more renames of this thread.
        static RENAMES: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
    }

    pub(super) fn after_rename() {
        match RENAMES.get() {
            // As a kill would: no destructor runs and no stage is removed.
            Some(1) => std::process::exit(EXIT),
            left => RENAMES.set(left.map(|left| left - 1)),
        }
    }

    const EXIT: i32 = 78;

    #[test]
    fn a_process_that_ends_after_any_rename_leaves_two_whole_states() {
        use std::process::Command;
        const CHILD: &str = "PINCH64_TEST_EXIT_AFTER_RENAME";
        const NAME: &str =
            "storage::tests::a_process_that_ends_after_any_rename_leaves_two_whole_states";
        let [slot, replaced] = ["slot", "replaced"].map(Path::new);
        if let Ok(child) = std::env::var(CHILD) {
            // Never outside the directory that the parent made for this.
            assert_eq!(fs::read(slot).unwrap(), b"second");
            let (saves, after) = child.split_once(' ').unwrap();
            RENAMES.set(Some(after.parse().unwrap()));
            if saves == "true" {
                replace_owned_state(slot, replaced, b"third", || Ok(true)).unwrap();
            } else {
                assert!(swap_owned_states(slot, replaced, || Ok(true)).unwrap());
            }
            return;
        }
        let old = [&b"second"[..], b"first"];
        for (saves, done) in [
            (true, [&b"third"[..], b"second"]),
            (false, [old[1], old[0]]),
        ] {
            for (after, settled) in [(1, old), (2, done), (3, done)] {
                let dir = tempfile::tempdir().unwrap();
                let [slot, replaced] = [slot, replaced].map(|name| dir.path().join(name));
                for bytes in [old[1], old[0]] {
                    replace_owned_state(&slot, &replaced, bytes, || Ok(true)).unwrap();
                }
                let child = Command::new(std::env::current_exe().unwrap())
                    .current_dir(&dir)
                    .args(["--exact", NAME])
                    .env(CHILD, format!("{saves} {after}"))
                    .output()
                    .unwrap();
                assert_eq!(child.status.code(), Some(EXIT), "{child:?}");
                settle_owned_states(&slot, &replaced).unwrap();
                let kept = [&slot, &replaced].map(|path| fs::read(path).unwrap());
                assert_eq!(kept, settled, "saves: {saves}, after {after}");
                assert!(!aside(&replaced).exists());
            }
        }
    }

    #[test]
    fn a_refused_rename_keeps_both_states() {
        let dir = tempfile::tempdir().unwrap();
        let [slot, replaced] = ["slot", "replaced"].map(|name| dir.path().join(name));
        for bytes in [b"first", b"other"] {
            replace_owned_state(&slot, &replaced, bytes, || Ok(true)).unwrap();
        }
        let kept = || [&slot, &replaced].map(|path| fs::read(path).unwrap());
        // The old state moved, but the new one is gone.
        let refused = replace_owned_state(&slot, &replaced, b"third", || {
            fs::remove_file(slot.with_added_extension("partial"))?;
            Ok(true)
        });
        assert!(matches!(
            refused,
            Err(WriteStateError::BeforeReplacement(_))
        ));
        assert_eq!(kept(), [b"other", b"first"]);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);

        // A reader that doesn't share deletion, as a scanner might be.
        #[cfg(windows)]
        for held in [&slot, &replaced] {
            use std::os::windows::fs::OpenOptionsExt;
            const FILE_SHARE_READ: u32 = 1;
            let reader = File::options()
                .read(true)
                .share_mode(FILE_SHARE_READ)
                .open(held)
                .unwrap();
            assert!(replace_owned_state(&slot, &replaced, b"third", || Ok(true)).is_err());
            assert_eq!(kept(), [b"other", b"first"]);
            assert!(swap_owned_states(&slot, &replaced, || Ok(true)).is_err());
            assert_eq!(kept(), [b"other", b"first"]);
            drop(reader);
            assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        }
    }

    #[test]
    fn an_interrupted_exchange_loses_neither_state() {
        let dir = tempfile::tempdir().unwrap();
        let [slot, replaced] = ["slot", "replaced"].map(|name| dir.path().join(name));
        let kept = || [&slot, &replaced].map(|path| fs::read(path).unwrap());
        // It ended after the first rename, or after the second.
        for (missing, settled) in [(&slot, [b"new", b"old"]), (&replaced, [b"old", b"new"])] {
            let interrupt = || {
                for path in [&slot, &replaced] {
                    fs::write(path, b"old").unwrap();
                }
                fs::remove_file(missing).unwrap();
                fs::write(aside(&replaced), b"new").unwrap();
            };
            interrupt();
            settle_owned_states(&slot, &replaced).unwrap();
            assert_eq!(kept(), settled);
            assert!(!aside(&replaced).exists());
            // What comes next settles it too.
            interrupt();
            assert!(swap_owned_states(&slot, &replaced, || Ok(true)).unwrap());
            assert_eq!(kept(), [settled[1], settled[0]]);
            interrupt();
            replace_owned_state(&slot, &replaced, b"newer", || Ok(true)).unwrap();
            assert_eq!(kept(), [&b"newer"[..], settled[0]]);
        }
    }

    #[test]
    fn two_windows_never_lose_a_state_while_they_change_places() {
        let dir = tempfile::tempdir().unwrap();
        let [slot, replaced] = ["slot", "replaced"].map(|name| dir.path().join(name));
        replace_owned_state(&slot, &replaced, b"one", || Ok(true)).unwrap();
        replace_owned_state(&slot, &replaced, b"two", || Ok(true)).unwrap();
        std::thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| {
                    for _ in 0..10 {
                        assert!(swap_owned_states(&slot, &replaced, || Ok(true)).unwrap());
                    }
                });
            }
        });
        let mut kept = [&slot, &replaced].map(|path| fs::read(path).unwrap());
        kept.sort();
        assert_eq!(kept, [&b"one"[..], b"two"]);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
    }

    #[test]
    fn a_preexisting_staging_alias_does_not_change_the_original() {
        let dir = std::env::temp_dir().join(format!("pinch64-stage-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let original = dir.join("original");
        let destination = dir.join("export");
        fs::write(&original, b"confirmed").unwrap();
        let occupied = destination.with_added_extension("partial");
        fs::hard_link(&original, &occupied).unwrap();

        let result = write_state(&destination, b"exported");
        let old = fs::read(&original).unwrap();
        let staged = fs::read(&occupied);
        let new = fs::read(&destination);
        fs::remove_dir_all(&dir).unwrap();

        result.unwrap();
        assert_eq!(old, b"confirmed");
        assert_eq!(staged.unwrap(), b"confirmed");
        assert_eq!(new.unwrap(), b"exported");
    }
}
