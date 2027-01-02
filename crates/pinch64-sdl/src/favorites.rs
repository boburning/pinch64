// SPDX-License-Identifier: GPL-3.0-or-later

//! The person's favorite games, by content. The SHA-256 covers the
//! normalized image, so a favorite outlives a renamed or moved file and an
//! index that is built again.

use crate::bindings::SettingsFile;
use pinch64_host::WriteStateError;
use std::{
    collections::BTreeSet,
    io::{self, Read},
    path::Path,
};

const SETTINGS: SettingsFile = SettingsFile {
    name: "favorites.bin",
    kind: "favorites",
    header: *b"P64FAV\x01",
};

/// More than any known collection, and a bound for the file.
const LIMIT: usize = 20_000;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Favorites {
    games: BTreeSet<[u8; 32]>,
}

impl Favorites {
    pub fn load(profile: &Path) -> io::Result<Self> {
        let Some(mut file) = SETTINGS.open(profile)? else {
            return Ok(Self::default());
        };
        let mut bytes = Vec::new();
        // Never trust the length of a damaged file.
        let limit = (SETTINGS.header.len() + LIMIT * 32 + 1) as u64;
        file.by_ref().take(limit).read_to_end(&mut bytes)?;
        let (games, []) = bytes
            .strip_prefix(&SETTINGS.header[..])
            .ok_or_else(|| SETTINGS.invalid())?
            .as_chunks::<32>()
        else {
            return Err(SETTINGS.invalid());
        };
        Ok(Self {
            games: games.iter().copied().collect(),
        })
    }

    pub fn contains(&self, game: &[u8; 32]) -> bool {
        self.games.contains(game)
    }

    /// Add or remove one game. Returns the favorites as written.
    pub fn set(profile: &Path, game: [u8; 32], favorite: bool) -> Result<Self, WriteStateError> {
        SettingsFile::update(
            profile,
            || Self::load(profile),
            |current| {
                let mut next = current.clone();
                if !favorite {
                    next.games.remove(&game);
                } else if next.games.insert(game) && next.games.len() > LIMIT {
                    return Err(io::Error::other("too many favorites"));
                }
                Ok(next)
            },
            |next| (SETTINGS, next.games.iter().flatten().copied().collect()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bindings::TestProfile;
    use std::fs;

    #[test]
    fn favorites_are_kept_and_changes_apply_to_what_is_stored() {
        let TestProfile(profile) = &TestProfile::new();
        assert_eq!(Favorites::load(profile).unwrap(), Favorites::default());
        Favorites::set(profile, [2; 32], true).unwrap();
        // A second player on this profile adds to the same list.
        let both = Favorites::set(profile, [1; 32], true).unwrap();
        assert!(both.contains(&[1; 32]) && both.contains(&[2; 32]));
        assert_eq!(Favorites::load(profile).unwrap(), both);
        assert_eq!(Favorites::set(profile, [1; 32], true).unwrap(), both);
        let one = Favorites::set(profile, [2; 32], false).unwrap();
        assert!(one.contains(&[1; 32]) && !one.contains(&[2; 32]));
        assert_eq!(Favorites::load(profile).unwrap(), one);
    }

    #[test]
    fn damaged_favorites_are_never_replaced() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("favorites.bin");
        let mut cut = b"P64FAV\x01".to_vec();
        cut.extend([1; 33]);
        for bytes in [&b"P64FAV\x02"[..], b"P64", b"", &cut] {
            fs::write(&path, bytes).unwrap();
            assert!(Favorites::load(profile).is_err(), "{bytes:?}");
            assert!(Favorites::set(profile, [3; 32], true).is_err());
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
    }

    #[test]
    fn a_full_list_refuses_another_game() {
        let TestProfile(profile) = &TestProfile::new();
        let mut bytes = b"P64FAV\x01".to_vec();
        for index in 0..LIMIT as u32 {
            let mut game = [0; 32];
            game[..4].copy_from_slice(&index.to_be_bytes());
            bytes.extend(game);
        }
        fs::write(profile.join("favorites.bin"), &bytes).unwrap();
        assert!(Favorites::set(profile, [9; 32], true).is_err());
        assert_eq!(fs::read(profile.join("favorites.bin")).unwrap(), bytes);
        Favorites::set(profile, [0; 32], false).unwrap();
        Favorites::set(profile, [9; 32], true).unwrap();
    }
}
