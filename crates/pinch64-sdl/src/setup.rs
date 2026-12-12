// SPDX-License-Identifier: GPL-3.0-or-later

use crate::bindings::SettingsFile;
use pinch64_host::WriteStateError;
use std::io;
use std::path::Path;

const SETTINGS: SettingsFile = SettingsFile {
    name: "setup.bin",
    kind: "game setup",
    header: *b"P64SET\x01",
};

/// Preferences for the next launch. Arrays use zero-based controller ports.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Setup {
    pub expansion: bool,
    /// Auto (0), Connected (1), or Empty (2).
    pub presence: [u8; 4],
    /// No Pak (0), Controller Pak (1), or Rumble Pak (2), including Empty ports.
    pub paks: [u8; 4],
}

impl Setup {
    pub fn load(profile: &Path) -> io::Result<Self> {
        let mut payload = [0; 9];
        SETTINGS.load(profile, &mut payload)?;
        let setup = Self {
            expansion: payload[0] != 0,
            presence: payload[1..5].try_into().unwrap(),
            paks: payload[5..9].try_into().unwrap(),
        };
        if payload[0] > 1 || !setup.valid() {
            return Err(SETTINGS.invalid());
        }
        Ok(setup)
    }

    /// Replace settings only if they still match the editor's prior setup.
    /// A directory-sync error reports that replacement already took place.
    pub fn save(&self, profile: &Path, previous: &Self) -> Result<(), WriteStateError> {
        if !self.valid() {
            return Err(SETTINGS.invalid().into());
        }
        let mut payload = [0; 9];
        payload[0] = u8::from(self.expansion);
        payload[1..5].copy_from_slice(&self.presence);
        payload[5..9].copy_from_slice(&self.paks);
        SETTINGS.save(profile, &payload, || Ok(Self::load(profile)? == *previous))
    }

    fn valid(&self) -> bool {
        self.presence
            .iter()
            .chain(&self.paks)
            .all(|&code| code <= 2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bindings::TestProfile;
    use std::fs;

    const RECORD: &[u8; 16] = b"P64SET\x01\x01\x02\x00\x01\x02\x01\x02\x00\x02";
    const CHANGED: Setup = Setup {
        expansion: true,
        presence: [2, 0, 1, 2],
        paks: [1, 2, 0, 2],
    };

    #[test]
    fn setup_round_trips_from_disk_with_paks_on_empty_ports() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("setup.bin");
        let defaults = Setup::load(profile).unwrap();
        assert_eq!(defaults, Setup::default());
        assert!(!defaults.expansion);
        assert_eq!(defaults.presence, [0; 4]);
        assert_eq!(defaults.paks, [0; 4]);
        assert!(!path.exists());

        CHANGED.save(profile, &defaults).unwrap();
        assert_eq!(fs::read(&path).unwrap().as_slice(), RECORD);
        assert_eq!(Setup::load(profile).unwrap(), CHANGED);
    }

    #[test]
    fn setup_preserves_malformed_and_future_records() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("setup.bin");
        let defaults = Setup::default();
        let mut malformed = Vec::new();
        for (index, invalid) in [(0, b'X'), (6, 2), (7, 2), (11, 3), (15, 3)] {
            let mut bytes = RECORD.to_vec();
            bytes[index] = invalid;
            malformed.push(bytes);
        }
        malformed.push(RECORD[..15].to_vec());
        let mut oversized = RECORD.to_vec();
        oversized.push(0);
        malformed.push(oversized);

        for bytes in malformed {
            fs::write(&path, &bytes).unwrap();
            assert!(Setup::load(profile).is_err(), "accepted {bytes:?}");
            assert!(CHANGED.save(profile, &defaults).is_err());
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
    }

    #[test]
    fn setup_preserves_current_record_on_invalid_or_stale_save() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("setup.bin");
        let previous = Setup::load(profile).unwrap();
        CHANGED.save(profile, &previous).unwrap();

        let stale = Setup {
            expansion: true,
            ..previous
        };
        assert!(matches!(
            stale.save(profile, &previous),
            Err(WriteStateError::BeforeReplacement(error))
                if error.kind() == io::ErrorKind::AlreadyExists
        ));

        let mut invalid = CHANGED;
        invalid.paks[3] = 3;
        assert!(matches!(
            invalid.save(profile, &CHANGED),
            Err(WriteStateError::BeforeReplacement(error))
                if error.kind() == io::ErrorKind::InvalidData
        ));
        assert_eq!(fs::read(&path).unwrap().as_slice(), RECORD);
        assert_eq!(Setup::load(profile).unwrap(), CHANGED);
    }
}
