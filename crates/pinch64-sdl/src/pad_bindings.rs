// SPDX-License-Identifier: GPL-3.0-or-later

use crate::bindings::{SettingsFile, Unusable, assign, game_name, valid_row};
use crate::gamepad::PORTS;
use pinch64_host::WriteStateError;
use std::io;
use std::path::Path;

const ACTIONS: usize = 14;
/// The controller button each action drives: A, B, Z, Start, the D-pad
/// (up, down, left, right), L, R and the C buttons (up, down, left, right).
pub const ACTION_BUTTONS: [u16; ACTIONS] = [
    0x8000, 0x4000, 0x2000, 0x1000, 0x0800, 0x0400, 0x0200, 0x0100, 0x0020, 0x0010, 0x0008, 0x0004,
    0x0002, 0x0001,
];
const DEFAULT_ROW: [u8; ACTIONS] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13];
const SETTINGS: SettingsFile = SettingsFile {
    name: "gamepads.bin",
    kind: "gamepad",
    header: *b"P64PAD\x01",
};

/// One game's own map: its digest, whether it uses the map, and the map as in
/// the shared file.
const GAME_HEADER: [u8; 7] = *b"P64PAG\x01";

/// Digital source codes in action order, one row per zero-based controller port.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Bindings(pub [[u8; ACTIONS]; PORTS]);

impl Default for Bindings {
    fn default() -> Self {
        Self([DEFAULT_ROW; PORTS])
    }
}

impl Bindings {
    pub fn load(profile: &Path) -> io::Result<Self> {
        let mut bindings = Self::default();
        SETTINGS.load(profile, bindings.0.as_flattened_mut())?;
        if !bindings.valid() {
            return Err(SETTINGS.invalid());
        }
        Ok(bindings)
    }

    /// Assign a source to an action, swapping the two sources when the
    /// chosen source is already assigned on this port.
    pub fn bind(mut self, port: usize, action: usize, source: u8) -> Option<Self> {
        if action >= ACTIONS || !supported(source) || !self.valid() {
            return None;
        }
        assign(self.0.get_mut(port)?, action, source);
        Some(self)
    }

    pub fn reset(mut self, port: usize) -> Option<Self> {
        *self.0.get_mut(port)? = DEFAULT_ROW;
        self.valid().then_some(self)
    }

    /// Replace the settings only if they still match the editor's prior map.
    /// A directory-sync error reports that replacement already took place.
    pub fn save(self, profile: &Path, previous: Self) -> Result<(), WriteStateError> {
        if !self.valid() {
            return Err(SETTINGS.invalid().into());
        }
        SETTINGS.save(profile, self.0.as_flattened(), || {
            Ok(Self::load(profile)? == previous)
        })
    }

    fn valid(self) -> bool {
        self.0.iter().all(|row| valid_row(row, supported))
    }
}

/// The map one game has for itself. It keeps the map while it uses the
/// shared one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GameBindings {
    pub in_use: bool,
    pub map: Bindings,
}

impl GameBindings {
    /// The map of the game with this SHA-256, or None if it never had one.
    pub fn load(profile: &Path, digest: [u8; 32]) -> io::Result<Option<Self>> {
        let name = game_name("gamepads", digest);
        let file = game_file(&name);
        let mut payload = [0; 33 + ACTIONS * PORTS];
        if !file.load(profile, &mut payload)? {
            return Ok(None);
        }
        let mut map = Bindings::default();
        map.0.as_flattened_mut().copy_from_slice(&payload[33..]);
        let in_use = payload[32];
        if payload[..32] != digest || in_use > 1 || !map.valid() {
            return Err(file.invalid());
        }
        Ok(Some(Self {
            in_use: in_use == 1,
            map,
        }))
    }

    /// Replace the game's record if it still matches the editor's prior one.
    /// A directory-sync error reports that replacement already took place.
    pub fn save(
        self,
        profile: &Path,
        digest: [u8; 32],
        previous: Option<Self>,
    ) -> Result<(), WriteStateError> {
        let name = game_name("gamepads", digest);
        let file = game_file(&name);
        if !self.map.valid() {
            return Err(file.invalid().into());
        }
        let mut payload = digest.to_vec();
        payload.push(u8::from(self.in_use));
        payload.extend(self.map.0.as_flattened());
        file.save(profile, &payload, || {
            Ok(Self::load(profile, digest)? == previous)
        })
    }

    /// Delete the game's record if it is still this one, so that it has none.
    pub fn delete(self, profile: &Path, digest: [u8; 32]) -> Result<(), WriteStateError> {
        game_file(&game_name("gamepads", digest))
            .delete(profile, || Ok(Self::load(profile, digest)? == Some(self)))
    }
}

impl GameBindings {
    /// Why [`Self::load`] failed.
    pub fn unusable(profile: &Path, digest: [u8; 32]) -> Unusable {
        game_file(&game_name("gamepads", digest)).unusable(profile)
    }

    /// Return a game to the shared map if its own can't be used, for this
    /// reason. Its file is kept under another name.
    pub fn set_aside(
        profile: &Path,
        digest: [u8; 32],
        reason: Unusable,
    ) -> Result<(), WriteStateError> {
        game_file(&game_name("gamepads", digest))
            .set_aside(profile, reason, || Self::load(profile, digest).is_ok())
    }
}

fn game_file(name: &str) -> SettingsFile<'_> {
    SettingsFile {
        name,
        kind: "game gamepad",
        header: GAME_HEADER,
    }
}

fn supported(source: u8) -> bool {
    source <= 16
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bindings::TestProfile;
    use std::fs;

    #[test]
    fn bind_swaps_only_within_the_selected_port() {
        let defaults = Bindings::default();
        let swapped = defaults.bind(2, 0, 4).unwrap();
        assert_eq!(swapped.0[2], [4, 1, 2, 3, 0, 5, 6, 7, 8, 9, 10, 11, 12, 13]);
        for port in [0, 1, 3] {
            assert_eq!(swapped.0[port], defaults.0[port]);
        }
        let changed = swapped.bind(1, 5, 16).unwrap();
        assert_eq!(
            changed.0[1],
            [0, 1, 2, 3, 4, 16, 6, 7, 8, 9, 10, 11, 12, 13]
        );
        assert_eq!(changed.0[2], swapped.0[2]);
        assert_eq!(changed.bind(1, 5, 16), Some(changed));
        assert_eq!(changed.bind(1, 5, 17), None);
        assert_eq!(changed.bind(1, 14, 0), None);
        assert_eq!(changed.bind(4, 0, 0), None);
        assert_eq!(changed.reset(4), None);
        assert_eq!(changed.reset(1), Some(swapped));
    }

    #[test]
    fn settings_round_trip_and_refuse_a_stale_update_to_another_port() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("gamepads.bin");
        let defaults = Bindings::load(profile).unwrap();
        let row = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13];
        assert_eq!(defaults.0, [row; 4]);
        assert!(!path.exists());

        let changed = defaults.bind(3, 13, 16).unwrap();
        changed.save(profile, defaults).unwrap();
        let mut expected = b"P64PAD\x01".to_vec();
        expected.extend([row; 4].into_iter().flatten());
        *expected.last_mut().unwrap() = 16;
        assert_eq!(fs::read(&path).unwrap(), expected);
        assert_eq!(Bindings::load(profile).unwrap(), changed);

        let stale = defaults.bind(0, 0, 15).unwrap();
        assert!(matches!(
            stale.save(profile, defaults),
            Err(WriteStateError::BeforeReplacement(error))
                if error.kind() == io::ErrorKind::AlreadyExists
        ));
        let refreshed = changed.bind(0, 0, 15).unwrap();
        refreshed.save(profile, changed).unwrap();
        let loaded = Bindings::load(profile).unwrap();
        assert_eq!(loaded, refreshed);
        assert_eq!(loaded.0[0][0], 15);
        assert_eq!(loaded.0[3][13], 16);
    }

    #[test]
    fn a_game_keeps_its_own_map_while_it_uses_the_shared_one() {
        let TestProfile(profile) = &TestProfile::new();
        let (game, other) = ([0xaf; 32], [0x03; 32]);
        let path = profile.join(format!("gamepads-{}.bin", "af".repeat(32)));
        assert_eq!(GameBindings::load(profile, game).unwrap(), None);
        assert!(!path.exists());
        let own = GameBindings {
            in_use: true,
            map: Bindings::default().bind(3, 13, 16).unwrap(),
        };
        own.save(profile, game, None).unwrap();
        let mut bytes = b"P64PAG\x01".to_vec();
        bytes.extend([0xaf; 32]);
        bytes.push(1);
        bytes.extend([DEFAULT_ROW; 4].into_iter().flatten());
        *bytes.last_mut().unwrap() = 16;
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(GameBindings::load(profile, game).unwrap(), Some(own));
        assert_eq!(GameBindings::load(profile, other).unwrap(), None);
        assert_eq!(Bindings::load(profile).unwrap(), Bindings::default());

        let shared = GameBindings {
            in_use: false,
            ..own
        };
        // Another window changed it first.
        assert!(shared.save(profile, game, None).is_err());
        shared.save(profile, game, Some(own)).unwrap();
        assert_eq!(GameBindings::load(profile, game).unwrap(), Some(shared));
        assert!(own.delete(profile, game).is_err());
        assert_eq!(GameBindings::load(profile, game).unwrap(), Some(shared));
        shared.delete(profile, game).unwrap();
        assert!(!path.exists() && shared.delete(profile, game).is_err());

        // Another version or game, unknown values and other lengths are kept.
        let mut wrong = Vec::new();
        for (at, value) in [(6, 2), (7, 0), (39, 2), (40, 17), (41, 0)] {
            let mut bad = bytes.clone();
            bad[at] = value;
            wrong.push(bad);
        }
        wrong.push(bytes[..bytes.len() - 1].to_vec());
        wrong.push([&bytes[..], &[0]].concat());
        for bad in wrong {
            fs::write(&path, &bad).unwrap();
            assert!(GameBindings::load(profile, game).is_err());
            assert!(own.save(profile, game, None).is_err());
            assert_eq!(fs::read(&path).unwrap(), bad);
        }
    }

    #[test]
    fn settings_reject_invalid_maps_without_replacing_the_record() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("gamepads.bin");
        let defaults = Bindings::default();
        defaults.save(profile, defaults).unwrap();
        let bytes = fs::read(&path).unwrap();

        for invalid_source in [17, 255] {
            let mut invalid = defaults;
            invalid.0[1][0] = invalid_source;
            assert!(matches!(
                invalid.save(profile, defaults),
                Err(WriteStateError::BeforeReplacement(error))
                    if error.kind() == io::ErrorKind::InvalidData
            ));
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }

        let mut unknown_version = bytes.clone();
        unknown_version[6] = 2;
        let mut unknown_source = bytes.clone();
        unknown_source[7] = 17;
        let mut duplicate = bytes.clone();
        duplicate[8] = 0;
        let mut trailing = bytes.clone();
        trailing.push(0);
        for invalid in [
            unknown_version,
            unknown_source,
            duplicate,
            trailing,
            bytes[..bytes.len() - 1].to_vec(),
        ] {
            fs::write(&path, &invalid).unwrap();
            assert!(Bindings::load(profile).is_err());
            assert!(defaults.save(profile, defaults).is_err());
            assert_eq!(fs::read(&path).unwrap(), invalid);
        }
    }
}
