// SPDX-License-Identifier: GPL-3.0-or-later

use crate::bindings::SettingsFile;
use pinch64_host::WriteStateError;
use std::io::{self, Read};
use std::path::Path;

const HEADER_V1: [u8; 7] = *b"P64SET\x01";
const HEADER_V2: [u8; 7] = *b"P64SET\x02";
const HEADER_V3: [u8; 7] = *b"P64SET\x03";
const EXPANSION_AUTO: u8 = 2;
const SETTINGS_V1: SettingsFile = SettingsFile {
    name: "setup.bin",
    kind: "game setup",
    header: HEADER_V1,
};
const SETTINGS_V2: SettingsFile = SettingsFile {
    header: HEADER_V2,
    ..SETTINGS_V1
};
const SETTINGS_V3: SettingsFile = SettingsFile {
    header: HEADER_V3,
    ..SETTINGS_V1
};

/// Preferences for the next launch. Arrays use zero-based controller ports.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Setup {
    /// Auto (`None`), standard memory (`Some(false)`), or Expansion Pak (`Some(true)`).
    pub expansion: Option<bool>,
    /// Auto (0), Connected (1), or Empty (2).
    pub presence: [u8; 4],
    /// No Pak (0), Controller Pak (1), or Rumble Pak (2), including Empty ports.
    pub paks: [u8; 4],
    pub pause_on_disconnect: bool,
}

impl Setup {
    pub fn load(profile: &Path) -> io::Result<Self> {
        let Some(mut file) = SETTINGS_V1.open(profile)? else {
            return Ok(Self::default());
        };
        let mut header = [0; 7];
        file.read_exact(&mut header)?;
        let payload_len = match header {
            HEADER_V1 => 9,
            HEADER_V2 | HEADER_V3 => 10,
            _ => return Err(SETTINGS_V1.invalid()),
        };
        let mut payload = [0; 10];
        file.read_exact(&mut payload[..payload_len])?;
        let expansion = match (header, payload[0], payload[9]) {
            (HEADER_V1, 0 | 1, 0) | (HEADER_V2, 0 | 1, 1) => Some(payload[0] == 1),
            (HEADER_V3, EXPANSION_AUTO, 0 | 1) => None,
            _ => return Err(SETTINGS_V1.invalid()),
        };
        let setup = Self {
            expansion,
            presence: payload[1..5].try_into().unwrap(),
            paks: payload[5..9].try_into().unwrap(),
            pause_on_disconnect: payload[9] == 1,
        };
        if !setup.valid() || file.read(&mut [0])? != 0 {
            return Err(SETTINGS_V1.invalid());
        }
        Ok(setup)
    }

    /// Replace settings only if they still match the editor's prior setup.
    /// A directory-sync error reports that replacement already took place.
    pub fn save(&self, profile: &Path, previous: &Self) -> Result<(), WriteStateError> {
        if !self.valid() {
            return Err(SETTINGS_V1.invalid().into());
        }
        let mut payload = [0; 10];
        payload[0] = self.expansion.map_or(EXPANSION_AUTO, u8::from);
        payload[1..5].copy_from_slice(&self.presence);
        payload[5..9].copy_from_slice(&self.paks);
        payload[9] = u8::from(self.pause_on_disconnect);
        let (settings, payload) = match (self.expansion, self.pause_on_disconnect) {
            (None, _) => (&SETTINGS_V3, &payload[..]),
            (Some(_), true) => (&SETTINGS_V2, &payload[..]),
            (Some(_), false) => (&SETTINGS_V1, &payload[..9]),
        };
        settings.save(profile, payload, || Ok(Self::load(profile)? == *previous))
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
    const PAUSE_RECORD: &[u8; 17] = b"P64SET\x02\x01\x02\x00\x01\x02\x01\x02\x00\x02\x01";
    const AUTO_RECORD: &[u8; 17] = b"P64SET\x03\x02\x02\x00\x01\x02\x01\x02\x00\x02\x00";
    const AUTO_PAUSE_RECORD: &[u8; 17] = b"P64SET\x03\x02\x02\x00\x01\x02\x01\x02\x00\x02\x01";
    const CHANGED: Setup = Setup {
        expansion: Some(true),
        presence: [2, 0, 1, 2],
        paks: [1, 2, 0, 2],
        pause_on_disconnect: false,
    };

    #[test]
    fn setup_round_trips_from_disk_with_paks_on_empty_ports() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("setup.bin");
        let defaults = Setup::load(profile).unwrap();
        assert_eq!(defaults, Setup::default());
        assert_eq!(defaults.expansion, None);
        assert_eq!(defaults.presence, [0; 4]);
        assert_eq!(defaults.paks, [0; 4]);
        assert!(!defaults.pause_on_disconnect);
        assert!(!path.exists());

        CHANGED.save(profile, &defaults).unwrap();
        assert_eq!(fs::read(&path).unwrap().as_slice(), RECORD);
        assert_eq!(Setup::load(profile).unwrap(), CHANGED);
    }

    #[test]
    fn setup_enabling_pause_upgrades_v1_and_disabling_it_restores_v1() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("setup.bin");
        fs::write(&path, RECORD).unwrap();
        let before = Setup::load(profile).unwrap();
        assert_eq!(before, CHANGED);

        let with_pause = Setup {
            pause_on_disconnect: true,
            ..before
        };
        with_pause.save(profile, &before).unwrap();
        assert_eq!(fs::read(&path).unwrap().as_slice(), PAUSE_RECORD);
        let after = Setup::load(profile).unwrap();
        assert_eq!(after, with_pause);

        assert!(matches!(
            before.save(profile, &before),
            Err(WriteStateError::BeforeReplacement(error))
                if error.kind() == io::ErrorKind::AlreadyExists
        ));
        assert_eq!(fs::read(&path).unwrap().as_slice(), PAUSE_RECORD);
        before.save(profile, &after).unwrap();
        assert_eq!(fs::read(&path).unwrap().as_slice(), RECORD);
        assert_eq!(Setup::load(profile).unwrap(), before);
    }

    #[test]
    fn setup_preserves_explicit_standard_and_round_trips_auto_with_either_pause_choice() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("setup.bin");
        for (explicit, pause_on_disconnect, auto_record) in [
            (&RECORD[..], false, AUTO_RECORD),
            (&PAUSE_RECORD[..], true, AUTO_PAUSE_RECORD),
        ] {
            let mut standard_record = explicit.to_vec();
            standard_record[7] = 0;
            fs::write(&path, &standard_record).unwrap();
            let standard = Setup {
                expansion: Some(false),
                pause_on_disconnect,
                ..CHANGED
            };
            assert_eq!(Setup::load(profile).unwrap(), standard);

            let auto = Setup {
                expansion: None,
                ..standard
            };
            auto.save(profile, &standard).unwrap();
            assert_eq!(fs::read(&path).unwrap().as_slice(), auto_record);
            assert_eq!(Setup::load(profile).unwrap(), auto);
            assert!(matches!(
                standard.save(profile, &standard),
                Err(WriteStateError::BeforeReplacement(error))
                    if error.kind() == io::ErrorKind::AlreadyExists
            ));
            assert_eq!(fs::read(&path).unwrap().as_slice(), auto_record);
            standard.save(profile, &auto).unwrap();
            assert_eq!(fs::read(&path).unwrap(), standard_record);
        }
    }

    #[test]
    fn setup_versions_share_the_profile_write_lock() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("setup.bin");
        let lock = fs::File::create(profile.join("setup.lock")).unwrap();
        lock.try_lock().unwrap();

        fs::write(&path, RECORD).unwrap();
        for (expansion, pause_on_disconnect) in
            [(Some(false), false), (Some(false), true), (None, false)]
        {
            let changed = Setup {
                expansion,
                pause_on_disconnect,
                ..CHANGED
            };
            assert!(matches!(
                changed.save(profile, &CHANGED),
                Err(WriteStateError::BeforeReplacement(error))
                    if error.kind() == io::ErrorKind::WouldBlock
            ));
        }
        assert_eq!(fs::read(path).unwrap().as_slice(), RECORD);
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
        for (index, invalid) in [(6, 3), (7, 2), (11, 3), (15, 3), (16, 0), (16, 2)] {
            let mut bytes = PAUSE_RECORD.to_vec();
            bytes[index] = invalid;
            malformed.push(bytes);
        }
        malformed.push(PAUSE_RECORD[..16].to_vec());
        let mut oversized = PAUSE_RECORD.to_vec();
        oversized.push(0);
        malformed.push(oversized);
        for (index, invalid) in [(6, 4), (7, 0), (7, 1), (7, 3), (11, 3), (15, 3), (16, 2)] {
            let mut bytes = AUTO_RECORD.to_vec();
            bytes[index] = invalid;
            malformed.push(bytes);
        }
        malformed.push(AUTO_RECORD[..16].to_vec());
        let mut oversized = AUTO_RECORD.to_vec();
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
            expansion: Some(true),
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
