// SPDX-License-Identifier: GPL-3.0-or-later

//! Games that recently started a session, newest first. This is portable
//! history, not an index: removing the file loses only the list.

use crate::bindings::SettingsFile;
use pinch64_host::WriteStateError;
use std::{
    io::{self, Read},
    path::{Path, PathBuf},
};

const SETTINGS: SettingsFile = SettingsFile {
    name: "recent.bin",
    kind: "recent games",
    header: *b"P64RCT\x01",
};

/// The list keeps at most this many games.
pub const LIMIT: usize = 8;

// A path from another operating system names nothing here.
#[cfg(unix)]
const PLATFORM: u8 = 0;
#[cfg(windows)]
const PLATFORM: u8 = 1;

// Longer paths are not remembered.
const LONGEST: usize = 4096;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Recent {
    games: Vec<PathBuf>,
}

impl Recent {
    /// An absent list, or one written on another system, is empty.
    pub fn load(profile: &Path) -> io::Result<Self> {
        let Some(mut file) = SETTINGS.open(profile)? else {
            return Ok(Self::default());
        };
        let mut bytes = Vec::new();
        // Never trust the length of a damaged file.
        let limit = (SETTINGS.header.len() + 2 + LIMIT * (2 + 2 * LONGEST) + 1) as u64;
        file.by_ref().take(limit).read_to_end(&mut bytes)?;
        let payload = bytes
            .strip_prefix(&SETTINGS.header[..])
            .ok_or_else(|| SETTINGS.invalid())?;
        let [platform, count, rest @ ..] = payload else {
            return Err(SETTINGS.invalid());
        };
        let (platform, mut rest) = (*platform, rest);
        let count = usize::from(*count);
        if count > LIMIT {
            return Err(SETTINGS.invalid());
        }
        let mut games = Vec::with_capacity(count);
        for _ in 0..count {
            let [low, high, tail @ ..] = rest else {
                return Err(SETTINGS.invalid());
            };
            let length = usize::from(u16::from_le_bytes([*low, *high]));
            let unit = if platform == 1 { 2 } else { 1 };
            if length == 0 || length > LONGEST || tail.len() < length * unit {
                return Err(SETTINGS.invalid());
            }
            let (encoded, tail) = tail.split_at(length * unit);
            games.push(encoded);
            rest = tail;
        }
        if !rest.is_empty() || platform > 1 {
            return Err(SETTINGS.invalid());
        }
        if platform != PLATFORM {
            return Ok(Self::default());
        }
        let games = games.into_iter().map(decode).collect::<Vec<_>>();
        if games
            .iter()
            .enumerate()
            .any(|(i, game)| games[..i].contains(game))
        {
            return Err(SETTINGS.invalid());
        }
        Ok(Self { games })
    }

    pub fn games(&self) -> &[PathBuf] {
        &self.games
    }

    /// The list with this game first. A path too long to keep is left out.
    pub fn with(&self, game: &Path) -> Self {
        let mut games = self.without(game).games;
        if encode(game).is_some() {
            games.insert(0, game.to_owned());
            games.truncate(LIMIT);
        }
        Self { games }
    }

    pub fn without(&self, game: &Path) -> Self {
        let mut games = self.games.clone();
        games.retain(|known| known != game);
        Self { games }
    }

    /// Put a game first. Returns the list as written.
    pub fn add(profile: &Path, game: &Path) -> Result<Self, WriteStateError> {
        Self::update(profile, |recent| recent.with(game))
    }

    /// Returns the list as written.
    pub fn forget(profile: &Path, game: &Path) -> Result<Self, WriteStateError> {
        Self::update(profile, |recent| recent.without(game))
    }

    // Another player on the same profile can write between the read and
    // the write. Apply the change to its list instead of replacing it.
    // A writer holding the lock is retried briefly too.
    fn update(profile: &Path, change: impl Fn(&Self) -> Self) -> Result<Self, WriteStateError> {
        let mut attempts = 0;
        loop {
            let current = Self::load(profile)?;
            let next = change(&current);
            if next == current {
                return Ok(next);
            }
            let mut payload = vec![PLATFORM, next.games.len() as u8];
            for game in &next.games {
                payload.extend(encode(game).expect("only encodable paths are added"));
            }
            match SETTINGS.save(profile, &payload, || Ok(Self::load(profile)? == current)) {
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
                // The new list is visible. History needs no stronger promise.
                Ok(()) | Err(WriteStateError::DirectorySync(_)) => return Ok(next),
                Err(error) => return Err(error),
            }
        }
    }
}

/// The length in units, then the path's native units in little-endian order.
fn encode(game: &Path) -> Option<Vec<u8>> {
    #[cfg(unix)]
    let units: Vec<u8> = std::os::unix::ffi::OsStrExt::as_bytes(game.as_os_str()).to_vec();
    #[cfg(windows)]
    let units: Vec<u16> = std::os::windows::ffi::OsStrExt::encode_wide(game.as_os_str()).collect();
    if units.is_empty() || units.len() > LONGEST {
        return None;
    }
    let mut bytes = (units.len() as u16).to_le_bytes().to_vec();
    #[cfg(unix)]
    bytes.extend(units);
    #[cfg(windows)]
    bytes.extend(units.into_iter().flat_map(u16::to_le_bytes));
    Some(bytes)
}

fn decode(encoded: &[u8]) -> PathBuf {
    #[cfg(unix)]
    return PathBuf::from(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(encoded));
    #[cfg(windows)]
    {
        let wide = encoded
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect::<Vec<_>>();
        <std::ffi::OsString as std::os::windows::ffi::OsStringExt>::from_wide(&wide).into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bindings::TestProfile;
    use std::fs;

    fn names(recent: &Recent) -> Vec<&str> {
        recent.games().iter().map(|p| p.to_str().unwrap()).collect()
    }

    #[test]
    fn the_newest_game_comes_first_once_and_the_oldest_leaves_past_the_limit() {
        let TestProfile(profile) = &TestProfile::new();
        assert_eq!(Recent::load(profile).unwrap(), Recent::default());
        for n in 0..LIMIT + 1 {
            Recent::add(profile, Path::new(&format!("/games/{n}.z64"))).unwrap();
        }
        let added = Recent::add(profile, Path::new("/games/3.z64")).unwrap();
        let loaded = Recent::load(profile).unwrap();
        assert_eq!(added, loaded);
        assert_eq!(
            names(&loaded),
            [
                "/games/3.z64",
                "/games/8.z64",
                "/games/7.z64",
                "/games/6.z64",
                "/games/5.z64",
                "/games/4.z64",
                "/games/2.z64",
                "/games/1.z64",
            ]
        );
        let forgotten = Recent::forget(profile, Path::new("/games/8.z64")).unwrap();
        assert_eq!(forgotten.games().len(), LIMIT - 1);
        assert_eq!(names(&forgotten)[..2], ["/games/3.z64", "/games/7.z64"]);
        assert_eq!(Recent::load(profile).unwrap(), forgotten);
        // Forgetting a game that is not listed writes nothing.
        let before = fs::read(profile.join("recent.bin")).unwrap();
        Recent::forget(profile, Path::new("/games/8.z64")).unwrap();
        assert_eq!(fs::read(profile.join("recent.bin")).unwrap(), before);
    }

    #[test]
    fn the_record_is_versioned_and_keeps_native_path_units() {
        let TestProfile(profile) = &TestProfile::new();
        Recent::add(profile, Path::new("/a.z64")).unwrap();
        Recent::add(profile, Path::new("/é.v64")).unwrap();
        #[cfg(unix)]
        assert_eq!(
            fs::read(profile.join("recent.bin")).unwrap(),
            b"P64RCT\x01\x00\x02\x07\x00/\xc3\xa9.v64\x06\x00/a.z64"
        );
        #[cfg(windows)]
        assert_eq!(
            fs::read(profile.join("recent.bin")).unwrap(),
            b"P64RCT\x01\x01\x02\x06\x00/\0\xe9\0.\0v\x006\x004\0\x06\x00/\0a\0.\0z\x006\x004\0"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_path_that_is_not_unicode_is_kept_exactly() {
        use std::os::unix::ffi::OsStrExt;
        let TestProfile(profile) = &TestProfile::new();
        let game = Path::new(std::ffi::OsStr::from_bytes(b"/games/\xff.z64"));
        Recent::add(profile, game).unwrap();
        assert_eq!(Recent::load(profile).unwrap().games(), [game]);
    }

    #[test]
    fn a_list_from_another_system_is_empty_and_the_next_game_replaces_it() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("recent.bin");
        let other = if PLATFORM == 0 {
            &b"P64RCT\x01\x01\x01\x02\x00C\0:\0"[..]
        } else {
            b"P64RCT\x01\x00\x01\x02\x00/a"
        };
        fs::write(&path, other).unwrap();
        assert_eq!(Recent::load(profile).unwrap(), Recent::default());
        Recent::add(profile, Path::new("/b.z64")).unwrap();
        assert_eq!(names(&Recent::load(profile).unwrap()), ["/b.z64"]);
    }

    #[test]
    fn a_damaged_or_newer_list_is_kept_and_refuses_changes() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("recent.bin");
        for bytes in [
            &b"P64RCT\x02\x00\x00"[..],
            b"P64RCT\x01",
            b"P64RCT\x01\x00",
            b"P64RCT\x01\x02\x00",
            b"P64RCT\x01\x00\x09",
            b"P64RCT\x01\x00\x01\x00\x00",
            b"P64RCT\x01\x00\x01\x03\x00/a",
            b"P64RCT\x01\x00\x01\x02\x00/a\x00",
            b"P64RCT\x01\x00\x02\x02\x00/a\x02\x00/a",
        ] {
            fs::write(&path, bytes).unwrap();
            assert!(Recent::load(profile).is_err(), "{bytes:?}");
            assert!(Recent::add(profile, Path::new("/b.z64")).is_err());
            assert!(Recent::forget(profile, Path::new("/a")).is_err());
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
    }

    #[test]
    fn a_change_waits_briefly_for_another_writer() {
        let TestProfile(profile) = &TestProfile::new();
        Recent::add(profile, Path::new("/a.z64")).unwrap();
        let lock = fs::File::options()
            .write(true)
            .open(profile.join("recent.lock"))
            .unwrap();
        lock.try_lock().unwrap();
        let writer = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(30));
            drop(lock);
        });
        let added = Recent::add(profile, Path::new("/b.z64")).unwrap();
        writer.join().unwrap();
        assert_eq!(names(&added), ["/b.z64", "/a.z64"]);
        assert_eq!(Recent::load(profile).unwrap(), added);
    }

    #[test]
    fn an_empty_or_overlong_path_is_not_remembered() {
        let TestProfile(profile) = &TestProfile::new();
        let long = PathBuf::from("/".repeat(LONGEST + 1));
        assert_eq!(Recent::add(profile, &long).unwrap(), Recent::default());
        assert_eq!(
            Recent::add(profile, Path::new("")).unwrap(),
            Recent::default()
        );
        assert!(!profile.join("recent.bin").exists());
    }
}
