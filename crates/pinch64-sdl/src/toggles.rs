// SPDX-License-Identifier: GPL-3.0-or-later

use crate::bindings::SettingsFile;
use crate::gamepad::PORTS;
use pinch64_host::{LATCHABLE_BUTTONS, WriteStateError};
use std::io;
use std::path::Path;

const SETTINGS: SettingsFile = SettingsFile {
    name: "toggles.bin",
    kind: "toggle button",
    header: *b"P64TGL\x01",
};

/// The controller buttons that toggle instead of needing to be held, as a
/// button mask for each zero-based controller port. Stored little-endian.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Settings(pub [u16; PORTS]);

impl Settings {
    pub fn load(profile: &Path) -> io::Result<Self> {
        let mut bytes = [0; 2 * PORTS];
        SETTINGS.load(profile, &mut bytes)?;
        let settings = Self(std::array::from_fn(|port| {
            u16::from_le_bytes([bytes[2 * port], bytes[2 * port + 1]])
        }));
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
        let bytes: Vec<u8> = self.0.iter().flat_map(|mask| mask.to_le_bytes()).collect();
        SETTINGS.save(profile, &bytes, || Ok(Self::load(profile)? == previous))
    }

    /// Set one port's toggle buttons, if the mask holds only controller buttons.
    pub fn with(mut self, port: usize, mask: u16) -> Option<Self> {
        *self.0.get_mut(port)? = mask;
        self.valid().then_some(self)
    }

    fn valid(self) -> bool {
        self.0.iter().all(|mask| mask & !LATCHABLE_BUTTONS == 0)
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
        assert_eq!(defaults, Settings([0; PORTS]));
        assert!(!path.exists());

        let changed = defaults.with(1, 0x8020).unwrap();
        assert_eq!(changed.0, [0, 0x8020, 0, 0]);
        changed.save(profile, defaults).unwrap();
        assert_eq!(
            fs::read(&path).unwrap(),
            b"P64TGL\x01\0\0\x20\x80\0\0\0\0".to_vec()
        );
        assert_eq!(Settings::load(profile).unwrap(), changed);

        let stale = defaults.with(0, 0x8000).unwrap();
        assert!(matches!(
            stale.save(profile, defaults),
            Err(WriteStateError::BeforeReplacement(error))
                if error.kind() == io::ErrorKind::AlreadyExists
        ));
        assert_eq!(Settings::load(profile).unwrap(), changed);
        assert_eq!(changed.with(4, 0x8000), None);
        assert_eq!(changed.with(0, 0x0040), None);
        assert_eq!(changed.with(0, 0x0080), None);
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
        version[6] = 2;
        let mut trailing = bytes.clone();
        trailing.push(0);
        for invalid in [
            reserved,
            version,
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
