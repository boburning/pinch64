// SPDX-License-Identifier: GPL-3.0-or-later

//! Games that recently started a session, newest first. This is portable
//! history, not an index: removing the file loses only the list.

use crate::{
    bindings::SettingsFile,
    portable::{self, encode_in},
};
use pinch64_host::{
    WriteStateError,
    native_path::{self, LONGEST, PLATFORM, encode},
};
use std::{
    io::{self, Read},
    path::{Path, PathBuf},
};

const SETTINGS: SettingsFile = SettingsFile {
    name: "recent.bin",
    kind: "recent games",
    header: *b"P64RCT\x08",
};

/// This version held paths only.
const FIRST: [u8; 7] = *b"P64RCT\x01";
/// This one had digests, but no patches.
const SECOND: [u8; 7] = *b"P64RCT\x02";
/// This one had patches, but no cheats.
const THIRD: [u8; 7] = *b"P64RCT\x03";
/// This one had cheat files, but no choice among their cheats.
const FOURTH: [u8; 7] = *b"P64RCT\x04";
/// This one had patches or cheats, but not both for one game.
const FIFTH: [u8; 7] = *b"P64RCT\x05";
/// This one had no digests of patched games.
const SIXTH: [u8; 7] = *b"P64RCT\x06";

const SEVENTH: [u8; 7] = *b"P64RCT\x07";

/// Only the selected cartridge location and identity travel with the game.
/// Save data and writable targets never come from this record.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Transfer {
    Empty,
    Cartridge {
        path: PathBuf,
        digest: [u8; 32],
        clock: bool,
    },
}
pub type Transfers = std::sync::Arc<[Option<Transfer>; 4]>;

/// The list keeps at most this many games.
pub const LIMIT: usize = 8;

/// No cheat file is longer, so the names chosen from one always fit here.
pub const CHEATS_LIMIT: usize = 4 << 20;
/// Those names, repaired to UTF-8 and made unique, and the length before each.
const LONGEST_CHOICE: usize = 4 + 5 * CHEATS_LIMIT;

/// The files that change how a game plays.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AddOn {
    /// A BPS patch, applied to the game before it starts.
    Patch(PathBuf),
    /// A file of cheats, applied while the game runs.
    Cheats {
        file: PathBuf,
        /// The names of the cheats that are on, or as the file has them.
        on: Option<Vec<String>>,
        /// A BPS patch the cheats are for, applied to the game first.
        patch: Option<PathBuf>,
    },
}

impl AddOn {
    pub fn patch(&self) -> Option<&Path> {
        match self {
            Self::Patch(patch) => Some(patch),
            Self::Cheats { patch, .. } => patch.as_deref(),
        }
    }

    pub fn cheats(&self) -> Option<&Path> {
        match self {
            Self::Patch(_) => None,
            Self::Cheats { file, .. } => Some(file),
        }
    }

    pub fn files(&self) -> impl Iterator<Item = &Path> {
        self.patch().into_iter().chain(self.cheats())
    }

    /// Whether these are the same files, whatever is chosen from them.
    pub fn same_files(&self, other: &Self) -> bool {
        self.patch() == other.patch() && self.cheats() == other.cheats()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Played {
    /// When a ZIP still needs the member picker, bind its Transfer Paks
    /// to the selected image without treating the archive as a single game.
    pub member: Option<[u8; 32]>,
    pub transfers: Transfers,
    pub path: PathBuf,
    /// SHA-256 of the normalized image in that file, before any patch, to
    /// find the game in another file.
    /// Unknown for a ZIP with several games and in a list from before it
    /// was kept.
    pub digest: Option<[u8; 32]>,
    /// The same after the patch, which names the game's saves and states.
    /// Unknown in a list from before it was kept, and without a patch.
    pub patched: Option<[u8; 32]>,
    /// What it was played with. The same game without it, or with other
    /// files, is another entry. Another choice from the same files is not.
    pub add_on: Option<AddOn>,
}

impl Played {
    pub fn new(path: PathBuf, add_on: Option<AddOn>) -> Self {
        Self {
            path,
            add_on,
            digest: None,
            patched: None,
            member: None,
            transfers: Default::default(),
        }
    }

    /// Match the recent row independently of the choices made from those files.
    pub fn is(&self, other: &Self) -> bool {
        self.path == other.path && self.same_add_on(other)
    }

    fn same_add_on(&self, other: &Self) -> bool {
        match (&self.add_on, &other.add_on) {
            (Some(add_on), Some(other)) => add_on.same_files(other),
            (None, None) => true,
            _ => false,
        }
    }

    /// The game with its files under the paths this profile keeps, for one
    /// that was just chosen. A listed game stays as listed.
    pub fn settled(&self, profile: &Path) -> Self {
        let settle = |path: &PathBuf| portable::settle(profile, path);
        Self {
            path: settle(&self.path),
            member: self.member,
            transfers: self.transfers.clone(),
            digest: self.digest,
            patched: self.patched,
            add_on: self.add_on.as_ref().map(|add_on| match add_on {
                AddOn::Patch(patch) => AddOn::Patch(settle(patch)),
                AddOn::Cheats { file, on, patch } => AddOn::Cheats {
                    file: settle(file),
                    on: on.clone(),
                    patch: patch.as_ref().map(settle),
                },
            }),
        }
    }

    fn fits(&self) -> bool {
        (self.digest.is_some()
            || self.member.is_some()
            || self.transfers.iter().all(Option::is_none))
            && encode(&self.path).is_some()
            && self.transfers.iter().all(|pak| match pak {
                Some(Transfer::Cartridge { path, .. }) => encode(path).is_some(),
                _ => true,
            })
            && self
                .add_on
                .as_ref()
                .is_none_or(|add_on| add_on.files().all(|file| encode(file).is_some()))
    }
}

/// Split off a digest, if one is known.
fn digest(bytes: &[u8]) -> Option<(Option<[u8; 32]>, &[u8])> {
    match bytes {
        [0, rest @ ..] => Some((None, rest)),
        [1, rest @ ..] => {
            let (digest, rest) = rest.split_first_chunk()?;
            Some((Some(*digest), rest))
        }
        _ => None,
    }
}

fn put_digest(payload: &mut Vec<u8>, digest: Option<[u8; 32]>) {
    payload.push(digest.is_some().into());
    payload.extend(digest.iter().flatten());
}

/// Split off a count and that many names, each after its length.
fn names(bytes: &[u8]) -> Option<(Vec<String>, &[u8])> {
    let (count, mut rest) = bytes.split_first_chunk()?;
    let mut names = Vec::new();
    for _ in 0..u32::from_le_bytes(*count) {
        let (length, tail) = rest.split_first_chunk()?;
        let (name, tail) = tail.split_at_checked(u32::from_le_bytes(*length) as usize)?;
        names.push(str::from_utf8(name).ok()?.to_owned());
        rest = tail;
    }
    Some((names, rest))
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Recent {
    games: Vec<Played>,
}

impl Recent {
    /// An absent list, or one written on another system, is empty.
    pub fn load(profile: &Path) -> io::Result<Self> {
        let Some(mut file) = SETTINGS.open(profile)? else {
            return Ok(Self::default());
        };
        let mut bytes = Vec::new();
        // Never trust the length of a damaged file.
        let limit = (SETTINGS.header.len()
            + 2
            + LIMIT * (7 * (2 + 2 * LONGEST) + 68 + 32 + 4 * 33 + LONGEST_CHOICE)
            + 1) as u64;
        file.by_ref().take(limit).read_to_end(&mut bytes)?;
        let (payload, version) = [
            FIRST,
            SECOND,
            THIRD,
            FOURTH,
            FIFTH,
            SIXTH,
            SEVENTH,
            SETTINGS.header,
        ]
        .iter()
        .zip(1..)
        .find_map(|(header, version)| Some((bytes.strip_prefix(&header[..])?, version)))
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
            let (encoded, tail) =
                native_path::split(rest, platform).ok_or_else(|| SETTINGS.invalid())?;
            let (digest, tail) = match version {
                1 => (None, tail),
                _ => digest(tail).ok_or_else(|| SETTINGS.invalid())?,
            };
            let (add_on, tail) = match tail {
                _ if version < 3 => (None, tail),
                [0, tail @ ..] => (None, tail),
                [kind @ 1..=3, tail @ ..] if version >= [3, 4, 6][usize::from(*kind) - 1] => {
                    native_path::split(tail, platform)
                        .map(|(path, tail)| (Some((*kind, path)), tail))
                        .ok_or_else(|| SETTINGS.invalid())?
                }
                _ => return Err(SETTINGS.invalid()),
            };
            let (on, tail) = match tail {
                _ if version < 5 || !matches!(add_on, Some((2 | 3, _))) => (None, tail),
                [0, tail @ ..] => (None, tail),
                [1, tail @ ..] => names(tail)
                    .map(|(on, tail)| (Some(on), tail))
                    .ok_or_else(|| SETTINGS.invalid())?,
                _ => return Err(SETTINGS.invalid()),
            };
            let (patch, tail) = match add_on {
                Some((3, _)) => native_path::split(tail, platform)
                    .map(|(path, tail)| (Some(path), tail))
                    .ok_or_else(|| SETTINGS.invalid())?,
                _ => (None, tail),
            };
            let (patched, tail) = match add_on {
                Some((1 | 3, _)) if version >= 7 => {
                    self::digest(tail).ok_or_else(|| SETTINGS.invalid())?
                }
                _ => (None, tail),
            };
            games.push((encoded, digest, patched, add_on, on, patch));
            rest = tail;
        }
        let mut bindings = Vec::with_capacity(count);
        for (_, source, _, _, _, _) in &games {
            let mut bound = false;
            let mut ports: [Option<Transfer>; 4] = std::array::from_fn(|_| None);
            if version >= 8 {
                for slot in &mut ports {
                    bound |= rest.first().is_some_and(|tag| *tag != 0);
                    rest = match rest {
                        [0, tail @ ..] => tail,
                        [1, tail @ ..] => {
                            *slot = Some(Transfer::Empty);
                            tail
                        }
                        [kind @ 2..=3, tail @ ..] => {
                            let (path, tail) = native_path::split(tail, platform)
                                .ok_or_else(|| SETTINGS.invalid())?;
                            let (digest, tail) = tail
                                .split_first_chunk::<32>()
                                .ok_or_else(|| SETTINGS.invalid())?;
                            if platform == PLATFORM {
                                *slot = Some(Transfer::Cartridge {
                                    path: portable::decode_in(profile, path),
                                    digest: *digest,
                                    clock: *kind == 3,
                                });
                            }
                            tail
                        }
                        _ => return Err(SETTINGS.invalid()),
                    };
                }
            }
            let member = if bound && source.is_none() {
                let (selected, tail) = rest
                    .split_first_chunk::<32>()
                    .ok_or_else(|| SETTINGS.invalid())?;
                rest = tail;
                Some(*selected)
            } else {
                None
            };
            bindings.push((ports, member));
        }
        if !rest.is_empty() || platform > 1 {
            return Err(SETTINGS.invalid());
        }
        if platform != PLATFORM {
            return Ok(Self::default());
        }
        let decode = |units| portable::decode_in(profile, units);
        let games = games
            .into_iter()
            .zip(bindings)
            .map(
                |((path, digest, patched, add_on, on, patch), (ports, member))| Played {
                    member,
                    transfers: ports.into(),
                    path: decode(path),
                    digest,
                    patched,
                    add_on: add_on.map(|(kind, path)| {
                        let path = decode(path);
                        if kind == 1 {
                            AddOn::Patch(path)
                        } else {
                            AddOn::Cheats {
                                file: path,
                                on,
                                patch: patch.map(decode),
                            }
                        }
                    }),
                },
            )
            .collect::<Vec<_>>();
        // The folder can have moved to where a file from outside it was.
        let mut listed = Vec::with_capacity(games.len());
        for game in games {
            if game.fits() && !listed.iter().any(|other: &Played| other.is(&game)) {
                listed.push(game);
            }
        }
        Ok(Self { games: listed })
    }

    pub fn games(&self) -> &[Played] {
        &self.games
    }

    /// The list with this game first, once. A path too long to keep is left
    /// out.
    pub fn with(&self, game: &Played) -> Self {
        let mut games = self.without(game).games;
        if game.fits() {
            games.retain(|known| {
                known.digest.is_none() || known.digest != game.digest || !known.same_add_on(game)
            });
            games.insert(0, game.clone());
            games.truncate(LIMIT);
        }
        Self { games }
    }

    pub fn without(&self, game: &Played) -> Self {
        let mut games = self.games.clone();
        games.retain(|known| !known.is(game));
        Self { games }
    }

    /// The list with these games at other paths, all at once, so that they
    /// can trade places. Two games at one path become one, in the higher
    /// place, and what moved there is what the file holds.
    pub fn moved(&self, moves: &[(Played, PathBuf)]) -> Self {
        let mut games: Vec<Played> = Vec::new();
        for game in &self.games {
            let path = moves
                .iter()
                .find(|(moving, path)| moving == game && encode(path).is_some())
                .map(|(_, path)| path);
            let listed = Played {
                path: path.unwrap_or(&game.path).clone(),
                ..game.clone()
            };
            match games.iter_mut().find(|other| other.is(&listed)) {
                Some(other) if path.is_some() => {
                    *other = listed;
                }
                Some(_) => {}
                None => games.push(listed),
            }
        }
        Self { games }
    }

    /// Put a game first. Returns the list as written.
    pub fn add(profile: &Path, game: &Played) -> Result<Self, WriteStateError> {
        Self::update(profile, |recent| recent.with(game))
    }

    /// Returns the list as written.
    pub fn relocate(profile: &Path, moves: &[(Played, PathBuf)]) -> Result<Self, WriteStateError> {
        Self::update(profile, |recent| recent.moved(moves))
    }

    /// Returns the list as written.
    pub fn forget(profile: &Path, game: &Played) -> Result<Self, WriteStateError> {
        Self::update(profile, |recent| recent.without(game))
    }

    fn update(profile: &Path, change: impl Fn(&Self) -> Self) -> Result<Self, WriteStateError> {
        SettingsFile::update(
            profile,
            || Self::load(profile),
            |current| Ok(change(current)),
            |next| next.record(profile),
        )
    }

    fn record(&self, profile: &Path) -> (SettingsFile<'static>, Vec<u8>) {
        let mut payload = vec![PLATFORM, self.games.len() as u8];
        for game in &self.games {
            payload.extend(encode_in(profile, &game.path).expect("only encodable paths are added"));
            put_digest(&mut payload, game.digest);
            payload.push(match game.add_on {
                None => 0,
                Some(AddOn::Patch(_)) => 1,
                Some(AddOn::Cheats { patch: None, .. }) => 2,
                Some(AddOn::Cheats { patch: Some(_), .. }) => 3,
            });
            if let Some(AddOn::Patch(file) | AddOn::Cheats { file, .. }) = &game.add_on {
                payload.extend(encode_in(profile, file).expect("only encodable paths are added"));
            }
            if let Some(AddOn::Cheats { on, patch, .. }) = &game.add_on {
                payload.push(on.is_some().into());
                if let Some(on) = on {
                    payload.extend((on.len() as u32).to_le_bytes());
                }
                for name in on.iter().flatten() {
                    payload.extend((name.len() as u32).to_le_bytes());
                    payload.extend(name.as_bytes());
                }
                if let Some(patch) = patch {
                    payload
                        .extend(encode_in(profile, patch).expect("only encodable paths are added"));
                }
            }
            if game.add_on.as_ref().and_then(AddOn::patch).is_some() {
                put_digest(&mut payload, game.patched);
            }
        }
        // Preview 25 can still open the whole list unless a game needs
        // Transfer Pak records. Even an explicitly empty Pak needs one.
        if self
            .games
            .iter()
            .all(|game| game.transfers.iter().all(Option::is_none))
        {
            return (
                SettingsFile {
                    header: SEVENTH,
                    ..SETTINGS
                },
                payload,
            );
        }
        // Version 8 appends a fixed number of port records per game.
        for game in &self.games {
            for pak in game.transfers.iter() {
                match pak {
                    None => payload.push(0),
                    Some(Transfer::Empty) => payload.push(1),
                    Some(Transfer::Cartridge {
                        path,
                        digest,
                        clock,
                    }) => {
                        payload.push(if *clock { 3 } else { 2 });
                        payload.extend(encode_in(profile, path).expect("encodable Game Boy path"));
                        payload.extend(digest);
                    }
                }
            }
            if game.digest.is_none() && game.transfers.iter().any(Option::is_some) {
                payload.extend(game.member.expect("a selected image for bound cartridges"));
            }
        }
        (SETTINGS, payload)
    }

    /// Write a list whose files move with this profile, but which does not
    /// say so yet.
    pub(crate) fn adopt(profile: &Path) -> Result<(), WriteStateError> {
        let recent = Self::load(profile)?;
        // It can be another system's list, which counts as empty here.
        if recent.games.is_empty() {
            return Ok(());
        }
        let (file, payload) = recent.record(profile);
        file.replace(profile, &payload, || Ok(Self::load(profile)? == recent))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PORTABLE_PROFILE, bindings::TestProfile};
    use std::fs;

    fn at(path: &Path) -> Played {
        Played {
            member: None,
            transfers: Default::default(),
            path: path.to_owned(),
            digest: None,
            patched: None,
            add_on: None,
        }
    }

    fn names(recent: &Recent) -> Vec<&str> {
        recent
            .games()
            .iter()
            .map(|game| game.path.to_str().unwrap())
            .collect()
    }

    #[test]
    fn the_newest_game_comes_first_once_and_the_oldest_leaves_past_the_limit() {
        let TestProfile(profile) = &TestProfile::new();
        assert_eq!(Recent::load(profile).unwrap(), Recent::default());
        for n in 0..LIMIT + 1 {
            Recent::add(profile, &at(Path::new(&format!("/games/{n}.z64")))).unwrap();
        }
        let added = Recent::add(profile, &at(Path::new("/games/3.z64"))).unwrap();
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
        let forgotten = Recent::forget(profile, &at(Path::new("/games/8.z64"))).unwrap();
        assert_eq!(forgotten.games().len(), LIMIT - 1);
        assert_eq!(names(&forgotten)[..2], ["/games/3.z64", "/games/7.z64"]);
        assert_eq!(Recent::load(profile).unwrap(), forgotten);
        // Forgetting a game that is not listed writes nothing.
        let before = fs::read(profile.join("recent.bin")).unwrap();
        Recent::forget(profile, &at(Path::new("/games/8.z64"))).unwrap();
        assert_eq!(fs::read(profile.join("recent.bin")).unwrap(), before);
    }

    #[test]
    fn the_record_is_versioned_and_keeps_native_path_units() {
        let TestProfile(profile) = &TestProfile::new();
        let known = Played {
            digest: Some([b'*'; 32]),
            patched: Some([b'+'; 32]),
            add_on: Some(AddOn::Patch("/b.bps".into())),
            ..at(Path::new("/a.z64"))
        };
        Recent::add(profile, &known).unwrap();
        Recent::add(profile, &at(Path::new("/é.v64"))).unwrap();
        assert_eq!(Recent::load(profile).unwrap().games()[1], known);
        #[cfg(unix)]
        assert_eq!(
            fs::read(profile.join("recent.bin")).unwrap(),
            b"P64RCT\x07\x00\x02\x07\x00/\xc3\xa9.v64\x00\x00\x06\x00/a.z64\x01********************************\x01\x06\x00/b.bps\x01++++++++++++++++++++++++++++++++"
        );
        #[cfg(windows)]
        assert_eq!(
            fs::read(profile.join("recent.bin")).unwrap(),
            b"P64RCT\x07\x01\x02\x06\x00/\0\xe9\0.\0v\x006\x004\0\x00\x00\x06\x00/\0a\0.\0z\x006\x004\0\x01********************************\x01\x06\x00/\0b\0.\0b\0p\0s\0\x01++++++++++++++++++++++++++++++++"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_path_that_is_not_unicode_is_kept_exactly() {
        use std::os::unix::ffi::OsStrExt;
        let TestProfile(profile) = &TestProfile::new();
        let game = Path::new(std::ffi::OsStr::from_bytes(b"/games/\xff.z64"));
        Recent::add(profile, &at(game)).unwrap();
        assert_eq!(Recent::load(profile).unwrap().games(), [at(game)]);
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
        Recent::add(profile, &at(Path::new("/b.z64"))).unwrap();
        assert_eq!(names(&Recent::load(profile).unwrap()), ["/b.z64"]);
    }

    #[test]
    fn a_damaged_or_newer_list_is_kept_and_refuses_changes() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("recent.bin");
        for bytes in [
            &b"P64RCT\x09\x00\x00"[..],
            b"P64RCT\x07\x00\x01\x02\x00/a\x00\x01\x02\x00/p",
            b"P64RCT\x07\x00\x01\x02\x00/a\x00\x01\x02\x00/p\x02",
            b"P64RCT\x07\x00\x01\x02\x00/a\x00\x01\x02\x00/p\x01*******************************",
            b"P64RCT\x06\x00\x01\x02\x00/a\x00\x01\x02\x00/p\x00",
            b"P64RCT\x06\x00\x01\x02\x00/a\x00\x03\x02\x00/c\x00",
            b"P64RCT\x06\x00\x01\x02\x00/a\x00\x03\x02\x00/c\x00\x00\x00",
            b"P64RCT\x06\x00\x01\x02\x00/a\x00\x04\x02\x00/c\x00\x02\x00/p",
            b"P64RCT\x05\x00\x01\x02\x00/a\x00\x03\x02\x00/c\x00\x02\x00/p",
            b"P64RCT\x05\x00\x01\x02\x00/a\x00\x02\x02\x00/c",
            b"P64RCT\x05\x00\x01\x02\x00/a\x00\x02\x02\x00/c\x02",
            b"P64RCT\x05\x00\x01\x02\x00/a\x00\x02\x02\x00/c\x01\xff\xff\xff\xff",
            b"P64RCT\x05\x00\x01\x02\x00/a\x00\x02\x02\x00/c\x01\x01\0\0\0\x02\0\0\0A",
            b"P64RCT\x05\x00\x01\x02\x00/a\x00\x02\x02\x00/c\x01\x01\0\0\0\x01\0\0\0\xff",
            b"P64RCT\x04\x00\x01\x02\x00/a\x00\x03\x02\x00/c",
            b"P64RCT\x04\x00\x01\x02\x00/a\x00\x02",
            b"P64RCT\x03\x00\x01\x02\x00/a\x00\x02\x02\x00/c",
            b"P64RCT\x03\x00\x01\x02\x00/a\x00",
            b"P64RCT\x03\x00\x01\x02\x00/a\x00\x02",
            b"P64RCT\x03\x00\x01\x02\x00/a\x00\x01\x00\x00",
            b"P64RCT\x02\x00\x01\x02\x00/a",
            b"P64RCT\x02\x00\x01\x02\x00/a\x02",
            b"P64RCT\x02\x00\x01\x02\x00/a\x01*******************************",
            b"P64RCT\x01",
            b"P64RCT\x01\x00",
            b"P64RCT\x01\x02\x00",
            b"P64RCT\x01\x00\x09",
            b"P64RCT\x01\x00\x01\x00\x00",
            b"P64RCT\x01\x00\x01\x03\x00/a",
            b"P64RCT\x01\x00\x01\x02\x00/a\x00",
        ] {
            fs::write(&path, bytes).unwrap();
            assert!(Recent::load(profile).is_err(), "{bytes:?}");
            assert!(Recent::add(profile, &at(Path::new("/b.z64"))).is_err());
            assert!(Recent::forget(profile, &at(Path::new("/a"))).is_err());
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
    }

    #[test]
    fn a_change_waits_briefly_for_another_writer() {
        let TestProfile(profile) = &TestProfile::new();
        Recent::add(profile, &at(Path::new("/a.z64"))).unwrap();
        let lock = fs::File::options()
            .write(true)
            .open(profile.join("recent.lock"))
            .unwrap();
        lock.try_lock().unwrap();
        let writer = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(10));
            drop(lock);
        });
        let added = Recent::add(profile, &at(Path::new("/b.z64"))).unwrap();
        writer.join().unwrap();
        assert_eq!(names(&added), ["/b.z64", "/a.z64"]);
        assert_eq!(Recent::load(profile).unwrap(), added);
    }

    #[test]
    fn a_portable_list_survives_a_move_of_its_folder() {
        let TestProfile(folder) = &TestProfile::new();
        let (old, new) = (folder.join("old"), folder.join("new \u{e9}"));
        let outside = folder.join("outside.z64");
        let list = |root: &Path| {
            let cheats = AddOn::Cheats {
                file: root.join("codes/c.txt"),
                on: Some(vec!["A".into()]),
                patch: Some(root.join("p.bps")),
            };
            let game = |path: PathBuf, add_on| Played {
                digest: Some([7; 32]),
                add_on,
                ..at(&path)
            };
            [
                game(root.join("roms/a.z64"), Some(cheats)),
                game(outside.clone(), Some(AddOn::Patch(root.join("p.bps")))),
                game(root.join("roms/a.z64"), None),
            ]
        };
        let profile = old.join(PORTABLE_PROFILE);
        for game in list(&old).iter().rev() {
            Recent::add(&profile, game).unwrap();
        }
        assert_eq!(Recent::load(&profile).unwrap().games(), list(&old));
        fs::rename(&old, &new).unwrap();
        let profile = new.join(PORTABLE_PROFILE);
        assert_eq!(Recent::load(&profile).unwrap().games(), list(&new));

        // The folder moves to where a file from outside it was.
        Recent::add(&profile, &at(&old.join("roms/a.z64"))).unwrap();
        fs::rename(&new, &old).unwrap();
        let profile = old.join(PORTABLE_PROFILE);
        let mut merged = list(&old);
        merged.rotate_right(1);
        merged[0].digest = None;
        assert_eq!(Recent::load(&profile).unwrap().games(), merged);
        Recent::forget(&profile, &merged[0]).unwrap();
        assert_eq!(Recent::load(&profile).unwrap().games(), &merged[1..]);
    }

    #[cfg(unix)]
    #[test]
    fn a_portable_list_changes_entries_under_either_name_of_its_folder() {
        let TestProfile(folder) = &TestProfile::new();
        let (real, link) = (folder.join("disk/App"), folder.join("link/App"));
        let profile = real.join(PORTABLE_PROFILE);
        fs::create_dir_all(&profile).unwrap();
        std::os::unix::fs::symlink(folder.join("disk"), folder.join("link")).unwrap();
        let game = |root: &Path, patch| Played {
            add_on: Some(AddOn::Cheats {
                file: root.join("c.txt"),
                on: None,
                patch: Some(root.join(patch)),
            }),
            ..at(&root.join("a.z64"))
        };
        assert_eq!(game(&link, "p").settled(&profile), game(&real, "p"));
        let patched = |root: &Path| Played {
            add_on: Some(AddOn::Patch(root.join("p"))),
            ..at(&root.join("a.z64"))
        };
        assert_eq!(patched(&link).settled(&profile), patched(&real));

        // An adopted list can have the other name.
        let [first, second] = ["p", "q"].map(|patch| game(&link, patch));
        for listed in [&first, &second] {
            Recent::add(&profile, listed).unwrap();
        }
        let moves = [(first.clone(), real.join("b.z64"))];
        let moved = Recent::relocate(&profile, &moves).unwrap();
        assert_eq!(moved.games()[1].path, real.join("b.z64"));
        assert_eq!(Recent::load(&profile).unwrap(), moved);
        let kept = Recent::forget(&profile, &second).unwrap();
        assert_eq!(kept.games(), &moved.games()[1..]);
    }

    #[test]
    fn a_path_that_a_move_makes_too_long_is_dropped() {
        let TestProfile(folder) = &TestProfile::new();
        let short = Path::new("/s").join(PORTABLE_PROFILE);
        let name = "a".repeat(LONGEST);
        let units = encode_in(&short, &Path::new("/s").join(&name)).unwrap();
        fs::write(
            folder.join("recent.bin"),
            [&b"P64RCT\x01"[..], &[PLATFORM, 1], &units].concat(),
        )
        .unwrap();
        assert!(Recent::load(folder).unwrap().games().is_empty());
        Recent::add(folder, &at(&folder.join("b.z64"))).unwrap();
    }

    #[test]
    fn an_empty_or_overlong_path_is_not_remembered() {
        let TestProfile(profile) = &TestProfile::new();
        let long = PathBuf::from("/".repeat(LONGEST + 1));
        assert_eq!(Recent::add(profile, &at(&long)).unwrap(), Recent::default());
        assert_eq!(
            Recent::add(profile, &at(Path::new(""))).unwrap(),
            Recent::default()
        );
        assert!(!profile.join("recent.bin").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_list_from_before_digests_is_read_and_brought_up_to_date() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("recent.bin");
        fs::write(&path, b"P64RCT\x01\x00\x02\x02\x00/a\x02\x00/b").unwrap();
        let (a, b) = (at(Path::new("/a")), at(Path::new("/b")));
        assert_eq!(Recent::load(profile).unwrap().games(), [a.clone(), b]);
        let known = Played {
            digest: Some([1; 32]),
            ..at(Path::new("/b"))
        };
        assert_eq!(Recent::add(profile, &known).unwrap().games(), [known, a]);
        assert!(fs::read(&path).unwrap().starts_with(b"P64RCT\x07"));
    }

    #[test]
    fn a_game_is_listed_once_and_keeps_its_place_when_it_moves() {
        let TestProfile(profile) = &TestProfile::new();
        let game = |path: &str, digest| Played {
            member: None,
            transfers: Default::default(),
            path: path.into(),
            digest: Some([digest; 32]),
            patched: Some([!digest; 32]),
            add_on: Some(AddOn::Patch("/p".into())),
        };
        for game in [game("/a", 1), game("/b", 2), game("/c", 3)] {
            Recent::add(profile, &game).unwrap();
        }
        let moved = Recent::relocate(profile, &[(game("/b", 2), "/d".into())]).unwrap();
        assert_eq!(names(&moved), ["/c", "/d", "/a"]);
        assert_eq!(Recent::load(profile).unwrap(), moved);
        // Another player replaced the file's entry in the meantime.
        let kept = Recent::relocate(profile, &[(game("/a", 9), "/e".into())]).unwrap();
        assert_eq!(kept, moved);
        // The new place is listed already, or was played from there.
        let merged = Recent::relocate(profile, &[(game("/c", 3), "/d".into())]).unwrap();
        assert_eq!(names(&merged), ["/d", "/a"]);
        assert_eq!(merged.games()[0], game("/d", 3));
        let again = Recent::add(profile, &game("/f", 1)).unwrap();
        assert_eq!(again.games(), [game("/f", 1), game("/d", 3)]);
        // One game took the name of another, which has a new one too.
        let moves = [(game("/f", 1), "/d".into()), (game("/d", 3), "/g".into())];
        let traded = Recent::relocate(profile, &moves).unwrap();
        assert_eq!(traded.games(), [game("/d", 1), game("/g", 3)]);
        // The place of the higher entry, and the game that moved there.
        let onto = Recent::relocate(profile, &[(game("/g", 3), "/d".into())]).unwrap();
        assert_eq!(onto.games(), [game("/d", 3)]);
    }

    #[cfg(unix)]
    #[test]
    fn a_list_from_before_patches_is_read() {
        let TestProfile(profile) = &TestProfile::new();
        let list =
            b"P64RCT\x02\x00\x02\x02\x00/a\x00\x02\x00/b\x01********************************";
        fs::write(profile.join("recent.bin"), list).unwrap();
        let known = Played {
            digest: Some([b'*'; 32]),
            ..at(Path::new("/b"))
        };
        assert_eq!(
            Recent::load(profile).unwrap().games(),
            [at(Path::new("/a")), known]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_list_from_before_cheats_is_read_and_a_game_with_cheats_joins_it() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("recent.bin");
        fs::write(&path, b"P64RCT\x03\x00\x01\x02\x00/a\x00\x01\x02\x00/x").unwrap();
        let game = |add_on| Played {
            add_on: Some(add_on),
            ..at(Path::new("/a"))
        };
        let patched = game(AddOn::Patch("/x".into()));
        assert_eq!(
            Recent::load(profile).unwrap().games(),
            std::slice::from_ref(&patched)
        );
        // One file can't be both, but the kind alone keeps entries apart.
        let cheating = game(AddOn::Cheats {
            file: "/x".into(),
            on: None,
            patch: None,
        });
        Recent::add(profile, &cheating).unwrap();
        assert_eq!(
            fs::read(&path).unwrap(),
            b"P64RCT\x07\x00\x02\x02\x00/a\x00\x02\x02\x00/x\x00\x02\x00/a\x00\x01\x02\x00/x\x00"
        );
        assert_eq!(Recent::load(profile).unwrap().games(), [cheating, patched]);
    }

    #[cfg(unix)]
    #[test]
    fn a_new_choice_of_cheats_replaces_the_last_one_from_the_file() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("recent.bin");
        let game = |file: &str, on: Option<&[&str]>| Played {
            add_on: Some(AddOn::Cheats {
                file: file.into(),
                on: on.map(|on| on.iter().map(|&name| name.to_owned()).collect()),
                patch: None,
            }),
            ..at(Path::new("/a"))
        };
        // Written before there was a choice.
        fs::write(&path, b"P64RCT\x04\x00\x01\x02\x00/a\x00\x02\x02\x00/x").unwrap();
        assert_eq!(Recent::load(profile).unwrap().games(), [game("/x", None)]);
        let other = game("/y", Some(&[]));
        Recent::add(profile, &other).unwrap();
        let chosen = game("/x", Some(&["Lives", "\u{e9}"]));
        Recent::add(profile, &chosen).unwrap();
        assert_eq!(
            fs::read(&path).unwrap(),
            b"P64RCT\x07\x00\x02\x02\x00/a\x00\x02\x02\x00/x\x01\x02\0\0\0\x05\0\0\0Lives\x02\0\0\0\xc3\xa9\x02\x00/a\x00\x02\x02\x00/y\x01\0\0\0\0"
        );
        assert_eq!(Recent::load(profile).unwrap().games(), [chosen, other]);
    }

    #[cfg(unix)]
    #[test]
    fn a_list_from_before_digests_of_patched_games_is_read() {
        let TestProfile(profile) = &TestProfile::new();
        let list = b"P64RCT\x06\x00\x03\x02\x00/a\x00\x01\x02\x00/p\x02\x00/a\x00\x02\x02\x00/c\x00\x02\x00/a\x00\x03\x02\x00/c\x01\0\0\0\0\x02\x00/p";
        fs::write(profile.join("recent.bin"), list).unwrap();
        let game = |add_on| Played {
            add_on: Some(add_on),
            ..at(Path::new("/a"))
        };
        let cheats = |on, patch| AddOn::Cheats {
            file: "/c".into(),
            on,
            patch,
        };
        assert_eq!(
            Recent::load(profile).unwrap().games(),
            [
                game(AddOn::Patch("/p".into())),
                game(cheats(None, None)),
                game(cheats(Some(vec![]), Some("/p".into()))),
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_patched_game_with_cheats_joins_a_list_from_before_both() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("recent.bin");
        let game = |add_on| Played {
            add_on: Some(add_on),
            ..at(Path::new("/a"))
        };
        let cheats = |on: Option<&str>, patch: Option<&str>| {
            game(AddOn::Cheats {
                file: "/c".into(),
                on: on.map(|name| vec![name.to_owned()]),
                patch: patch.map(PathBuf::from),
            })
        };
        fs::write(
            &path,
            b"P64RCT\x05\x00\x02\x02\x00/a\x00\x01\x02\x00/p\x02\x00/a\x00\x02\x02\x00/c\x01\x01\0\0\0\x01\0\0\0L",
        )
        .unwrap();
        let patched = game(AddOn::Patch("/p".into()));
        let old = [patched.clone(), cheats(Some("L"), None)];
        assert_eq!(Recent::load(profile).unwrap().games(), old);
        // The same cheats with one patch, another and none are three entries.
        let [first, other] = ["/p", "/q"].map(|patch| cheats(None, Some(patch)));
        Recent::add(profile, &other).unwrap();
        Recent::add(profile, &first).unwrap();
        let mut chosen = cheats(Some("L"), Some("/p"));
        chosen.patched = Some([b'+'; 32]);
        Recent::add(profile, &chosen).unwrap();
        let [_, plain] = old;
        let list = [chosen, other, patched, plain];
        assert_eq!(Recent::load(profile).unwrap().games(), list);
        let bytes = fs::read(&path).unwrap();
        let start = b"P64RCT\x07\x00\x04\x02\x00/a\x00\x03\x02\x00/c\x01\x01\0\0\0\x01\0\0\0L\x02\x00/p\x01++++++++++++++++++++++++++++++++\x02\x00/a\x00\x03\x02\x00/c\x00\x02\x00/q\x00\x02\x00/a";
        assert!(bytes.starts_with(start), "{bytes:?}");
        // A patch path that can't be kept keeps the entry out.
        let long = "/".repeat(LONGEST + 1);
        let kept = Recent::add(profile, &cheats(None, Some(&long))).unwrap();
        assert_eq!(kept.games(), list);
    }

    #[test]
    fn a_game_and_its_patched_versions_are_separate_entries() {
        let TestProfile(profile) = &TestProfile::new();
        let game = |path: &str, patch: Option<&str>| Played {
            member: None,
            transfers: Default::default(),
            path: path.into(),
            digest: Some([1; 32]),
            patched: None,
            add_on: patch.map(|patch| AddOn::Patch(patch.into())),
        };
        for patch in [None, Some("/x.bps"), Some("/y.bps"), None] {
            Recent::add(profile, &game("/a", patch)).unwrap();
        }
        let list = Recent::load(profile).unwrap();
        let [plain, y, x] = [None, Some("/y.bps"), Some("/x.bps")].map(|p| game("/a", p));
        assert_eq!(list.games(), [plain.clone(), y.clone(), x.clone()]);
        // The file moves for all of them.
        let moves = [&plain, &y, &x].map(|game| (game.clone(), PathBuf::from("/b")));
        let moved = Recent::relocate(profile, &moves).unwrap();
        let [plain, y, x] = [None, Some("/y.bps"), Some("/x.bps")].map(|p| game("/b", p));
        assert_eq!(moved.games(), [plain.clone(), y.clone(), x.clone()]);
        assert_eq!(Recent::forget(profile, &y).unwrap().games(), [plain, x]);
        // A patch path that can't be kept keeps the entry out.
        let long = "/".repeat(LONGEST + 1);
        let kept = Recent::add(profile, &game("/b", Some(&long))).unwrap();
        assert_eq!(kept.games().len(), 2);
    }

    #[test]
    fn only_lists_with_transfer_bindings_need_a_newer_player_than_preview_25() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("recent.bin");
        let plain = at(Path::new("/a"));
        let mut bound = at(Path::new("/b"));
        bound.digest = Some([1; 32]);
        bound.transfers = [None, Some(Transfer::Empty), None, None].into();

        Recent::add(profile, &bound).unwrap();
        Recent::add(profile, &plain).unwrap();
        assert_eq!(
            Recent::load(profile).unwrap().games(),
            [plain, bound.clone()]
        );
        Recent::forget(profile, &bound).unwrap();

        // Preview 25 needs the exact v7 record, with no port trailer.
        let mut expected = b"P64RCT\x07".to_vec();
        expected.extend([PLATFORM, 1]);
        expected.extend(encode_in(profile, Path::new("/a")).unwrap());
        expected.extend([0, 0]);
        assert_eq!(fs::read(path).unwrap(), expected);
    }

    #[test]
    fn a_recent_game_keeps_each_transfer_port_and_rejects_a_partial_binding() {
        let TestProfile(profile) = &TestProfile::new();
        let mut game = at(&profile.join("game.z64"));
        game.member = Some([22; 32]);
        game.transfers = std::sync::Arc::new([
            Some(Transfer::Empty),
            None,
            Some(Transfer::Cartridge {
                path: profile.join("raw.gb"),
                digest: [7; 32],
                clock: false,
            }),
            Some(Transfer::Cartridge {
                path: profile.join("timer.zip"),
                digest: [8; 32],
                clock: true,
            }),
        ]);
        Recent::add(profile, &game).unwrap();
        Recent::add(profile, &at(&profile.join("other.z64"))).unwrap();
        assert_eq!(Recent::load(profile).unwrap().games()[1], game);
        let path = profile.join("recent.bin");
        let mut bytes = fs::read(&path).unwrap();
        bytes.pop();
        fs::write(&path, bytes).unwrap();
        assert!(Recent::load(profile).is_err());
        let mut bytes = SEVENTH.to_vec();
        bytes.extend([PLATFORM, 1]);
        bytes.extend(encode_in(profile, &game.path).unwrap());
        bytes.extend([0, 0]);
        fs::write(&path, bytes).unwrap();
        assert_eq!(Recent::load(profile).unwrap().games(), [at(&game.path)]);
    }
}
