// SPDX-License-Identifier: GPL-3.0-or-later

use crate::bindings::SettingsFile;
use crate::gamepad::PORTS;
use pinch64_host::{LATCHABLE_BUTTONS, WriteStateError};
use std::io::{self, Read};
use std::path::Path;

const SETTINGS: SettingsFile = SettingsFile {
    name: "toggles.bin",
    kind: "toggle and repeat button",
    header: *b"P64TGL\x02",
};
/// This version had no repeating buttons.
const VERSION_1: &[u8] = b"P64TGL\x01";

/// The controller buttons that work differently from an ordinary one, as
/// button masks for each zero-based controller port. No button is in both.
/// Stored little-endian, every toggle mask before the first repeat mask.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Settings {
    /// Buttons that toggle instead of needing to be held.
    pub toggles: [u16; PORTS],
    /// Buttons that press again and again while held.
    pub repeats: [u16; PORTS],
}

impl Settings {
    pub fn load(profile: &Path) -> io::Result<Self> {
        let Some(file) = SETTINGS.open(profile)? else {
            return Ok(Self::default());
        };
        const TOGGLES: usize = 2 * PORTS;
        const BOTH: usize = 2 * TOGGLES;
        let mut bytes = Vec::new();
        file.take((SETTINGS.header.len() + BOTH + 1) as u64)
            .read_to_end(&mut bytes)?;
        let (header, payload) = bytes
            .split_at_checked(SETTINGS.header.len())
            .ok_or_else(|| SETTINGS.invalid())?;
        let (toggles, repeats) = match payload.len() {
            TOGGLES if header == VERSION_1 => (payload, &[0; TOGGLES][..]),
            BOTH if header == SETTINGS.header => payload.split_at(TOGGLES),
            _ => return Err(SETTINGS.invalid()),
        };
        let masks = |bytes: &[u8]| {
            std::array::from_fn(|port| u16::from_le_bytes([bytes[2 * port], bytes[2 * port + 1]]))
        };
        let settings = Self {
            toggles: masks(toggles),
            repeats: masks(repeats),
        };
        settings
            .valid()
            .then_some(settings)
            .ok_or_else(|| SETTINGS.invalid())
    }

    /// Replace the settings if they still match the editor's prior settings.
    /// A directory-sync error reports that replacement already took place.
    pub fn save(self, profile: &Path, previous: Self) -> Result<(), WriteStateError> {
        if !self.valid() {
            return Err(SETTINGS.invalid().into());
        }
        let bytes: Vec<u8> = self
            .toggles
            .iter()
            .chain(&self.repeats)
            .flat_map(|mask| mask.to_le_bytes())
            .collect();
        SETTINGS.save(profile, &bytes, || Ok(Self::load(profile)? == previous))
    }

    /// Set one port's toggle and repeat buttons, if the masks hold only
    /// controller buttons and share none.
    pub fn with(mut self, port: usize, toggles: u16, repeats: u16) -> Option<Self> {
        *self.toggles.get_mut(port)? = toggles;
        *self.repeats.get_mut(port)? = repeats;
        self.valid().then_some(self)
    }

    fn valid(self) -> bool {
        self.toggles
            .iter()
            .zip(&self.repeats)
            .all(|(toggles, repeats)| {
                (toggles | repeats) & !LATCHABLE_BUTTONS == 0 && toggles & repeats == 0
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bindings::TestProfile;
    use std::fs;

    #[test]
    fn settings_round_trip_per_port_and_refuse_stale_updates() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("toggles.bin");
        let defaults = Settings::load(profile).unwrap();
        assert_eq!(defaults, Settings::default());
        assert!(!path.exists());

        let changed = defaults.with(1, 0x8020, 0x4000).unwrap();
        assert_eq!(changed.toggles, [0, 0x8020, 0, 0]);
        assert_eq!(changed.repeats, [0, 0x4000, 0, 0]);
        changed.save(profile, defaults).unwrap();
        assert_eq!(
            fs::read(&path).unwrap(),
            b"P64TGL\x02\0\0\x20\x80\0\0\0\0\0\0\0\x40\0\0\0\0".to_vec()
        );
        assert_eq!(Settings::load(profile).unwrap(), changed);

        let stale = defaults.with(0, 0x8000, 0).unwrap();
        assert!(matches!(
            stale.save(profile, defaults),
            Err(WriteStateError::BeforeReplacement(error))
                if error.kind() == io::ErrorKind::AlreadyExists
        ));
        assert_eq!(Settings::load(profile).unwrap(), changed);
        assert_eq!(changed.with(4, 0x8000, 0), None);
        for reserved in [0x0040, 0x0080] {
            assert_eq!(changed.with(0, reserved, 0), None);
            assert_eq!(changed.with(0, 0, reserved), None);
        }
        assert_eq!(changed.with(0, 0x8000, 0xC000), None, "A can't do both");
    }

    #[test]
    fn a_file_from_before_repeating_buttons_keeps_its_toggles() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("toggles.bin");
        fs::create_dir_all(profile).unwrap();
        fs::write(&path, b"P64TGL\x01\0\0\x20\x80\0\0\0\0").unwrap();
        let old = Settings::load(profile).unwrap();
        assert_eq!(old, Settings::default().with(1, 0x8020, 0).unwrap());
        old.with(0, 0, 0x8000).unwrap().save(profile, old).unwrap();
        assert_eq!(
            fs::read(&path).unwrap(),
            b"P64TGL\x02\0\0\x20\x80\0\0\0\0\0\x80\0\0\0\0\0\0".to_vec()
        );
    }

    #[test]
    fn settings_reject_invalid_records_without_replacing_them() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("toggles.bin");
        let defaults = Settings::default();
        defaults.save(profile, defaults).unwrap();
        let bytes = fs::read(&path).unwrap();

        let mut reserved = bytes.clone();
        reserved[7] = 0x40;
        let mut version = bytes.clone();
        version[6] = 3;
        let mut both = bytes.clone();
        both[8] = 0x80;
        both[16] = 0x80;
        let mut trailing = bytes.clone();
        trailing.push(0);
        for invalid in [
            reserved,
            version,
            both,
            b"P64TGL\x01\0\0".to_vec(),
            [b"P64TGL\x01", &bytes[7..]].concat(),
            [b"P64TGL\x02", &bytes[..8]].concat(),
            trailing,
            bytes[..bytes.len() - 1].to_vec(),
        ] {
            fs::write(&path, &invalid).unwrap();
            assert!(Settings::load(profile).is_err());
            assert!(defaults.save(profile, defaults).is_err());
            assert_eq!(fs::read(&path).unwrap(), invalid);
        }
    }
}
