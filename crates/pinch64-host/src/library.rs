// SPDX-License-Identifier: GPL-3.0-or-later

//! An index of the games in one folder. It is a cache: opening a game always
//! reads the file itself, and a deleted or damaged index is built again. It
//! owns no progress, settings or folder choice.

use crate::content::{self, Content};
use crate::{WriteStateError, native_path, write_state};
use std::collections::{BTreeMap, HashMap};
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::UNIX_EPOCH;

const NAME: &str = "library.bin";
/// Raise the version when more files are recognized: files that held no game
/// are not read again.
const HEADER: [u8; 7] = *b"P64LIB\x02";
/// More candidates than any known collection, and a bound for the file.
const FILE_LIMIT: usize = 20_000;
const DEPTH_LIMIT: usize = 8;

/// What a file held when it was last read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    /// One game. The digest covers the normalized image, so byte orders and
    /// an archive around it do not matter.
    Game { digest: [u8; 32], version: u8 },
    /// An archive with several games. Opening it asks which one.
    Several,
    /// Nothing that can be played. Kept so it is not read each time.
    Other,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Entry {
    length: u64,
    /// Nanoseconds since 1970, or before. Zero when the system has none.
    modified: i64,
    kind: Kind,
    /// Not there at the last scan.
    missing: bool,
}

/// Files by their path below the folder.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Index {
    folder: PathBuf,
    files: BTreeMap<PathBuf, Entry>,
}

/// One game to list. Copies of it are one entry.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Game {
    /// The file to open.
    pub path: PathBuf,
    pub kind: Kind,
    /// No copy was there at the last scan.
    pub missing: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Summary {
    /// Something below could not be read, or was past a limit.
    pub partial: bool,
    /// No known file and no other game is there, as with an unmounted drive.
    pub absent: bool,
}

#[derive(Debug)]
pub enum ScanError {
    /// The folder can't be read. The index is unchanged.
    Folder(io::Error),
    /// Finished files stay in the index.
    Cancelled,
}

struct Found {
    length: u64,
    modified: i64,
}

impl Index {
    /// The stored index of this folder. Anything else is an empty one.
    pub fn load(profile: &Path, folder: &Path) -> Self {
        fs::read(profile.join(NAME))
            .ok()
            .and_then(|bytes| Self::decode(&bytes))
            .filter(|index| index.folder == folder)
            .unwrap_or_else(|| Self {
                folder: folder.to_owned(),
                files: BTreeMap::new(),
            })
    }

    pub fn save(&self, profile: &Path) -> Result<(), WriteStateError> {
        let path = profile.join(NAME);
        fs::create_dir_all(profile)?;
        write_state(&path, &self.encode())
    }

    /// Bring the index up to date. Files with the same length and time are
    /// not read again. `progress` sees the index after each file that was
    /// read, with the number of files done and in all.
    pub fn scan(
        &mut self,
        cancel: &AtomicBool,
        mut progress: impl FnMut(&Self, usize, usize),
    ) -> Result<Summary, ScanError> {
        let mut unread = Vec::new();
        let (found, full) = walk(&self.folder, cancel, &mut unread)?;
        let mut summary = Summary {
            partial: full || !unread.is_empty(),
            absent: false,
        };
        // An unmounted drive can leave an empty folder behind. Keep the
        // whole index then. Otherwise a file that is gone was removed.
        let absent = self.files.values().any(|entry| entry.kind != Kind::Other)
            && !self.files.keys().any(|path| found.contains_key(path));
        self.files.retain(|path, entry| {
            entry.missing = !found.contains_key(path);
            !entry.missing || absent || full || unread.iter().any(|below| path.starts_with(below))
        });
        let total = found.len();
        progress(self, 0, total);
        for (done, (path, found)) in found.into_iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                return Err(ScanError::Cancelled);
            }
            if self.files.get(&path).is_some_and(|entry| {
                (entry.length, entry.modified) == (found.length, found.modified)
            }) {
                continue;
            }
            match identify(&self.folder.join(&path), cancel) {
                Ok(kind) => {
                    let entry = Entry {
                        length: found.length,
                        modified: found.modified,
                        kind,
                        missing: false,
                    };
                    self.files.insert(path, entry);
                }
                Err(content::Error::Cancelled) => return Err(ScanError::Cancelled),
                // Reading failed, which says nothing about the content. A known
                // file keeps its old entry, so the next scan tries again.
                Err(_) => summary.partial = true,
            }
            progress(self, done + 1, total);
        }
        // The only game may just have a new name.
        summary.absent = absent
            && self
                .files
                .values()
                .all(|entry| entry.missing || entry.kind == Kind::Other);
        Ok(summary)
    }

    /// The folder can't be reached, so neither can any game in it.
    pub fn set_missing(&mut self) {
        for entry in self.files.values_mut() {
            entry.missing = true;
        }
    }

    /// The games by file name.
    pub fn games(&self) -> Vec<Game> {
        let mut games: Vec<Game> = Vec::new();
        let mut known: HashMap<[u8; 32], usize> = HashMap::new();
        for (path, entry) in &self.files {
            let game = Game {
                path: self.folder.join(path),
                kind: entry.kind,
                missing: entry.missing,
            };
            if let Kind::Game { digest, .. } = entry.kind {
                if let Some(&row) = known.get(&digest) {
                    if games[row].missing && !game.missing {
                        games[row] = game;
                    }
                    continue;
                }
                known.insert(digest, games.len());
            } else if entry.kind == Kind::Other {
                continue;
            }
            games.push(game);
        }
        games.sort_by_cached_key(|game| {
            let name = game.path.file_name().unwrap_or_default();
            (name.to_string_lossy().to_lowercase(), game.path.clone())
        });
        games
    }

    fn encode(&self) -> Vec<u8> {
        let mut bytes = HEADER.to_vec();
        bytes.push(native_path::PLATFORM);
        // A folder that can't be stored makes an index that loads as empty.
        bytes.extend(native_path::encode(&self.folder).unwrap_or_default());
        for (path, entry) in &self.files {
            let Some(path) = native_path::encode(path) else {
                continue;
            };
            bytes.extend(path);
            bytes.extend(entry.length.to_le_bytes());
            bytes.extend(entry.modified.to_le_bytes());
            bytes.push(entry.missing.into());
            match entry.kind {
                Kind::Other => bytes.push(0),
                Kind::Several => bytes.push(1),
                Kind::Game { digest, version } => {
                    bytes.push(2);
                    bytes.push(version);
                    bytes.extend(digest);
                }
            }
        }
        bytes
    }

    fn decode(bytes: &[u8]) -> Option<Self> {
        let (&platform, bytes) = bytes.strip_prefix(&HEADER)?.split_first()?;
        if platform != native_path::PLATFORM {
            return None;
        }
        let (folder, mut bytes) = native_path::split(bytes, platform)?;
        let mut files = BTreeMap::new();
        while !bytes.is_empty() {
            let (path, rest) = native_path::split(bytes, platform)?;
            let (length, rest) = rest.split_first_chunk()?;
            let (modified, rest) = rest.split_first_chunk()?;
            let (&missing, rest) = rest.split_first()?;
            let (&kind, rest) = rest.split_first()?;
            let (kind, rest) = match kind {
                0 => (Kind::Other, rest),
                1 => (Kind::Several, rest),
                2 => {
                    let (&version, rest) = rest.split_first()?;
                    let (&digest, rest) = rest.split_first_chunk()?;
                    (Kind::Game { digest, version }, rest)
                }
                _ => return None,
            };
            let entry = Entry {
                length: u64::from_le_bytes(*length),
                modified: i64::from_le_bytes(*modified),
                kind,
                missing: missing != 0,
            };
            // Never let a damaged index name a file outside its folder.
            let path = native_path::decode(path);
            if !path
                .components()
                .all(|part| matches!(part, std::path::Component::Normal(_)))
            {
                return None;
            }
            files.insert(path, entry);
            bytes = rest;
        }
        Some(Self {
            folder: native_path::decode(folder),
            files,
        })
    }
}

fn identify(path: &Path, cancel: &AtomicBool) -> Result<Kind, content::Error> {
    match content::open(path, cancel) {
        Ok(Content::Ready(image)) => Ok(Kind::Game {
            digest: image.sha256(),
            version: image.header().version,
        }),
        Ok(Content::Choose(_)) => Ok(Kind::Several),
        Err(error) if error.is_transient() => Err(error),
        Err(_) => Ok(Kind::Other),
    }
}

/// Whether the name of a file says that it may be a game.
pub fn is_candidate(path: &Path) -> bool {
    path.extension().and_then(OsStr::to_str).is_some_and(|ext| {
        ["z64", "n64", "v64", "zip", "7z"]
            .iter()
            .any(|known| ext.eq_ignore_ascii_case(known))
    })
}

/// Every candidate file below the folder, and whether there were too many.
/// What could not be read, or is too deep, goes to `unread`.
/// Links to folders are not followed, so there is no way around in circles.
fn walk(
    folder: &Path,
    cancel: &AtomicBool,
    unread: &mut Vec<PathBuf>,
) -> Result<(BTreeMap<PathBuf, Found>, bool), ScanError> {
    let mut found = BTreeMap::new();
    let mut folders = vec![(PathBuf::new(), 0)];
    while let Some((below, depth)) = folders.pop() {
        let entries = match fs::read_dir(folder.join(&below)) {
            Ok(entries) => entries,
            Err(error) if depth == 0 => return Err(ScanError::Folder(error)),
            Err(_) => {
                unread.push(below);
                continue;
            }
        };
        for entry in entries {
            if cancel.load(Ordering::Relaxed) {
                return Err(ScanError::Cancelled);
            }
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) if depth == 0 => return Err(ScanError::Folder(error)),
                Err(_) => {
                    unread.push(below.clone());
                    break;
                }
            };
            let path = below.join(entry.file_name());
            let Ok(kind) = entry.file_type() else {
                unread.push(path);
                continue;
            };
            if kind.is_dir() {
                if depth < DEPTH_LIMIT {
                    folders.push((path, depth + 1));
                } else {
                    unread.push(path);
                }
                continue;
            }
            if !is_candidate(&path) {
                continue;
            }
            // Follows a link to a file.
            let metadata = match fs::metadata(entry.path()) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(_) => {
                    unread.push(path);
                    continue;
                }
            };
            if !metadata.is_file() {
                continue;
            }
            if found.len() == FILE_LIMIT {
                return Ok((found, true));
            }
            let modified = metadata.modified().map_or(0, |time| {
                let nanos = |span: std::time::Duration| i64::try_from(span.as_nanos()).ok();
                match time.duration_since(UNIX_EPOCH) {
                    Ok(after) => nanos(after).unwrap_or(0),
                    Err(before) => nanos(before.duration()).map_or(0, |nanos| -nanos),
                }
            });
            let length = metadata.len();
            found.insert(path, Found { length, modified });
        }
    }
    Ok((found, false))
}

#[cfg(test)]
mod tests;
