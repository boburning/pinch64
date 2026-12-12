// SPDX-License-Identifier: GPL-3.0-or-later

use crate::bindings::{SettingsFile, assign, valid_row};
use pinch64_host::WriteStateError;
use std::io;
use std::path::Path;

const HEADER: [u8; 7] = *b"P64KEY\x01";
const KEY_COUNT: usize = 18;
const SETTINGS: SettingsFile = SettingsFile {
    name: "keyboard.bin",
    kind: "keyboard",
    header: HEADER,
};

/// Keyboard controls in bridge bit order. Arrows use `<`, `>`, `v` and `^`,
/// and both Enter keys use carriage return.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Bindings(pub [u8; KEY_COUNT]);

impl Default for Bindings {
    fn default() -> Self {
        Self(*b"<>v^TGFHXCASZIKJL\r")
    }
}

impl Bindings {
    pub fn load(profile: &Path) -> io::Result<Self> {
        let mut bindings = Self::default();
        SETTINGS.load(profile, &mut bindings.0)?;
        if !bindings.valid() {
            return Err(SETTINGS.invalid());
        }
        Ok(bindings)
    }

    pub fn bind(mut self, index: usize, key: u8) -> Option<Self> {
        if index >= KEY_COUNT || !supported(key) || !self.valid() {
            return None;
        }
        assign(&mut self.0, index, key);
        Some(self)
    }

    /// Replace the settings only if they still match the editor's prior map.
    /// A directory-sync error reports that replacement already took place.
    pub fn save(self, profile: &Path, previous: Self) -> Result<(), WriteStateError> {
        if !self.valid() {
            return Err(SETTINGS.invalid().into());
        }
        SETTINGS.save(profile, &self.0, || Ok(Self::load(profile)? == previous))
    }

    fn valid(self) -> bool {
        valid_row(&self.0, supported)
    }
}

fn supported(key: u8) -> bool {
    matches!(key, b'A'..=b'Z' | b'0'..=b'9' | b' ' | b'\r' | b'<' | b'>' | b'v' | b'^')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bindings::TestProfile;
    use std::fs;

    #[test]
    fn bind_swaps_and_rejects_unrecognized_keys() {
        let defaults = Bindings::default();
        let swapped = defaults.bind(8, b'\r').unwrap();
        assert_eq!(swapped.0[8], b'\r');
        assert_eq!(swapped.0[17], b'X');
        assert_eq!(swapped.bind(8, b'5').unwrap().0[8], b'5');
        assert_eq!(swapped.bind(18, b'A'), None);
        assert_eq!(swapped.bind(8, b'\x1b'), None);
    }

    #[test]
    fn settings_reject_invalid_records_and_stale_updates() {
        let TestProfile(profile) = &TestProfile::new();
        let settings = profile.join("keyboard.bin");
        let defaults = Bindings::load(profile).unwrap();
        assert_eq!(defaults, Bindings::default());
        assert!(!settings.exists());

        let changed = defaults.bind(8, b'B').unwrap();
        changed.save(profile, defaults).unwrap();
        assert_eq!(Bindings::load(profile).unwrap(), changed);
        let stale = defaults.bind(8, b'Y').unwrap();
        assert!(
            matches!(stale.save(profile, defaults), Err(WriteStateError::BeforeReplacement(error))
            if error.kind() == io::ErrorKind::AlreadyExists)
        );
        assert_eq!(Bindings::load(profile).unwrap(), changed);

        let bytes = fs::read(&settings).unwrap();
        let mut future = bytes.clone();
        future[HEADER.len() - 1] = 2;
        let mut duplicate = bytes.clone();
        duplicate[HEADER.len()] = duplicate[HEADER.len() + 1];
        let mut oversized = bytes;
        oversized.push(0);
        for invalid in [future, duplicate, oversized] {
            fs::write(&settings, &invalid).unwrap();
            assert!(Bindings::load(profile).is_err());
            assert!(defaults.save(profile, defaults).is_err());
            assert_eq!(fs::read(&settings).unwrap(), invalid);
        }
    }

    #[cfg(unix)]
    #[test]
    fn settings_refuse_a_symlink_to_another_file() {
        let TestProfile(profile) = &TestProfile::new();
        let unrelated = profile.join("unrelated");
        let settings = profile.join("keyboard.bin");
        fs::write(&unrelated, b"keep").unwrap();
        std::os::unix::fs::symlink(&unrelated, &settings).unwrap();

        assert!(Bindings::load(profile).is_err());
        let defaults = Bindings::default();
        assert!(defaults.save(profile, defaults).is_err());
        assert!(fs::symlink_metadata(&settings).unwrap().is_symlink());
        assert_eq!(fs::read(unrelated).unwrap(), b"keep");
    }
}
