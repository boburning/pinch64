// SPDX-License-Identifier: GPL-3.0-or-later

use crate::bindings::{SettingsFile, assign, valid_row};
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
