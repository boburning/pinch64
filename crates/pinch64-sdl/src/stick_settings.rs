// SPDX-License-Identifier: GPL-3.0-or-later

use crate::bindings::SettingsFile;
use crate::gamepad::PORTS;
use pinch64_core::ControllerState;
use pinch64_host::{StickTravel, WriteStateError};
use std::io;
use std::path::Path;

const SETTINGS: SettingsFile = SettingsFile {
    name: "sticks.bin",
    kind: "stick travel",
    header: *b"P64STK\x01",
};

/// Stick travel settings for each zero-based controller port in the profile.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Settings([StickTravel; PORTS]);

impl Settings {
    pub fn load(profile: &Path) -> io::Result<Self> {
        let mut settings = Self::default();
        let mut rows = settings.0.map(StickTravel::limits);
        SETTINGS.load(profile, rows.as_flattened_mut())?;
        for (travel, [dead, full]) in settings.0.iter_mut().zip(rows) {
            *travel = StickTravel::new(dead, full).ok_or_else(|| SETTINGS.invalid())?;
        }
        Ok(settings)
    }

    /// Replace the settings if they still match the editor's prior settings.
    /// A directory-sync error reports that replacement already took place.
    pub fn save(self, profile: &Path, previous: Self) -> Result<(), WriteStateError> {
        SETTINGS.save(
            profile,
            self.0.map(StickTravel::limits).as_flattened(),
            || Ok(Self::load(profile)? == previous),
        )
    }

    /// Return the dead zone and full-travel threshold, in that order.
    pub fn get(&self, port: usize) -> Option<[u8; 2]> {
        self.0.get(port).copied().map(StickTravel::limits)
    }

    /// Set a port's raw dead-zone and full-travel thresholds to supported values.
    pub fn with(mut self, port: usize, dead: u8, full: u8) -> Option<Self> {
        *self.0.get_mut(port)? = StickTravel::new(dead, full)?;
        Some(self)
    }

    /// Shape a cartridge gameplay sample with the selected port's settings.
    /// A port outside the settings table uses the default travel.
    pub fn gameplay(
        &self,
        port: usize,
        pad: ControllerState,
        keyboard: ControllerState,
    ) -> ControllerState {
        self.0
            .get(port)
            .copied()
            .unwrap_or_default()
            .gameplay(pad, keyboard)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bindings::TestProfile;
    use crate::pad_bindings::Bindings;
    use std::fs;

    #[test]
    fn individual_ports_use_their_own_travel_with_the_same_keyboard_range() {
        let defaults = Settings::default();
        let settings = defaults.with(1, 24, 95).unwrap().with(3, 0, 111).unwrap();
        for (port, limits, axes) in [
            (0, [12, 127], [17, 22]),
            (1, [24, 95], [19, 25]),
            (2, [12, 127], [17, 22]),
            (3, [0, 111], [23, 31]),
        ] {
            assert_eq!(settings.get(port), Some(limits));
            // The raw radius is 50, with components 3/5 and 4/5 of the radius.
            let pad = ControllerState {
                buttons: 0x8000,
                x: 30,
                y: 40,
            };
            let output = settings.gameplay(port, pad, ControllerState::default());
            assert_eq!([output.x, output.y], axes);

            let keyboard = ControllerState {
                buttons: 0x4000,
                x: -127,
                y: 127,
            };
            let output = settings.gameplay(port, pad, keyboard);
            assert_eq!(
                output,
                ControllerState {
                    buttons: 0xc000,
                    x: -60,
                    y: 60
                },
            );
        }
        assert_eq!(settings.get(4), None);
        assert_eq!(settings.with(4, 0, 95), None);
        assert_eq!(settings.with(0, 13, 95), None);
        assert_eq!(settings.with(0, 0, 128), None);
    }

    #[test]
    fn settings_round_trip_and_refuse_stale_updates() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("sticks.bin");
        let defaults = Settings::load(profile).unwrap();
        assert_eq!(defaults, Settings::default());
        assert!(!path.exists());

        let digital_bindings = Bindings::default().bind(0, 0, 16).unwrap();
        digital_bindings.save(profile, Bindings::default()).unwrap();

        let changed = defaults.with(3, 24, 95).unwrap();
        changed.save(profile, defaults).unwrap();
        assert_eq!(
            fs::read(&path).unwrap().as_slice(),
            b"P64STK\x01\x0c\x7f\x0c\x7f\x0c\x7f\x18\x5f",
        );
        assert_eq!(Settings::load(profile).unwrap(), changed);

        let stale = defaults.with(0, 0, 111).unwrap();
        assert!(matches!(
            stale.save(profile, defaults),
            Err(WriteStateError::BeforeReplacement(error))
                if error.kind() == io::ErrorKind::AlreadyExists
        ));
        let refreshed = changed.with(0, 0, 111).unwrap();
        refreshed.save(profile, changed).unwrap();
        let loaded = Settings::load(profile).unwrap();
        assert_eq!(loaded.get(0), Some([0, 111]));
        assert_eq!(loaded.get(3), Some([24, 95]));
        assert_eq!(Bindings::load(profile).unwrap(), digital_bindings);
    }

    #[test]
    fn malformed_settings_are_rejected_and_preserved() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("sticks.bin");
        let defaults = Settings::default();
        let valid = b"P64STK\x01\x0c\x7f\x0c\x7f\x0c\x7f\x0c\x7f";

        let mut unknown_version = valid.to_vec();
        unknown_version[6] = 2;
        let mut unknown_dead_zone = valid.to_vec();
        unknown_dead_zone[7] = 13;
        let mut unknown_full_travel = valid.to_vec();
        unknown_full_travel[14] = 126;
        let mut trailing = valid.to_vec();
        trailing.push(0);
        for invalid in [
            unknown_version,
            unknown_dead_zone,
            unknown_full_travel,
            trailing,
            valid[..valid.len() - 1].to_vec(),
        ] {
            fs::write(&path, &invalid).unwrap();
            assert!(Settings::load(profile).is_err());
            assert!(defaults.save(profile, defaults).is_err());
            assert_eq!(fs::read(&path).unwrap(), invalid);
        }
    }
}
