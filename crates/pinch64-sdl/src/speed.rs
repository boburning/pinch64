// SPDX-License-Identifier: GPL-3.0-or-later

use crate::bindings::SettingsFile;
use pinch64_host::WriteStateError;
use std::io;
use std::path::Path;

const SETTINGS: SettingsFile = SettingsFile {
    name: "speed.bin",
    kind: "speed",
    header: *b"P64SPD\x01",
};

/// Fast-forward limits the player can choose, in percent of normal speed.
/// Zero is unlimited, the default, as in other emulators.
pub const FAST_LIMITS: [u16; 6] = [0, 150, 200, 300, 400, 500];
/// Slow-motion speeds the player can choose, in percent of normal speed.
pub const SLOW_SPEEDS: [u8; 3] = [25, 50, 75];

/// Speed controls shared by every game in a profile.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Settings {
    /// Fast-forward limit in percent of normal speed. Zero is unlimited.
    pub fast_limit: u16,
    /// Slow-motion speed in percent of normal speed.
    pub slow_speed: u8,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            fast_limit: 0,
            slow_speed: 50,
        }
    }
}

impl Settings {
    pub fn load(profile: &Path) -> io::Result<Self> {
        let mut bytes = Self::default().bytes();
        SETTINGS.load(profile, &mut bytes)?;
        let settings = Self {
            fast_limit: u16::from_le_bytes([bytes[0], bytes[1]]),
            slow_speed: bytes[2],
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
        SETTINGS.save(profile, &self.bytes(), || {
            Ok(Self::load(profile)? == previous)
        })
    }

    /// The settings with the next fast-forward limit in [`FAST_LIMITS`].
    pub fn next_fast_limit(self) -> Self {
        Self {
            fast_limit: next(&FAST_LIMITS, self.fast_limit),
            ..self
        }
    }

    /// The settings with the next slow-motion speed in [`SLOW_SPEEDS`].
    pub fn next_slow_speed(self) -> Self {
        Self {
            slow_speed: next(&SLOW_SPEEDS, self.slow_speed),
            ..self
        }
    }

    fn bytes(self) -> [u8; 3] {
        let [low, high] = self.fast_limit.to_le_bytes();
        [low, high, self.slow_speed]
    }

    fn valid(self) -> bool {
        FAST_LIMITS.contains(&self.fast_limit) && SLOW_SPEEDS.contains(&self.slow_speed)
    }
}

fn next<T: Copy + PartialEq>(choices: &[T], current: T) -> T {
    let index = choices.iter().position(|&choice| choice == current);
    choices[index.map_or(0, |index| (index + 1) % choices.len())]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bindings::TestProfile;
    use std::fs;

    #[test]
    fn choices_cycle_and_round_trip_and_stale_updates_are_refused() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("speed.bin");
        let defaults = Settings::load(profile).unwrap();
        assert_eq!(defaults, Settings::default());
        assert_eq!((defaults.fast_limit, defaults.slow_speed), (0, 50));
        assert!(!path.exists());

        let limits: Vec<u16> = std::iter::successors(Some(defaults), |s| Some(s.next_fast_limit()))
            .skip(1)
            .take(FAST_LIMITS.len())
            .map(|s| s.fast_limit)
            .collect();
        assert_eq!(limits, [150, 200, 300, 400, 500, 0]);
        assert_eq!(defaults.next_slow_speed().slow_speed, 75);
        assert_eq!(defaults.next_slow_speed().next_slow_speed().slow_speed, 25);

        let changed = defaults
            .next_fast_limit()
            .next_fast_limit()
            .next_slow_speed();
        changed.save(profile, defaults).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"P64SPD\x01\xc8\x00\x4b".to_vec());
        assert_eq!(Settings::load(profile).unwrap(), changed);

        let stale = defaults.next_slow_speed();
        assert!(matches!(
            stale.save(profile, defaults),
            Err(WriteStateError::BeforeReplacement(error))
                if error.kind() == io::ErrorKind::AlreadyExists
        ));
        assert_eq!(Settings::load(profile).unwrap(), changed);
    }

    #[test]
    fn settings_reject_invalid_records_without_replacing_them() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("speed.bin");
        let defaults = Settings::default();
        defaults.save(profile, defaults).unwrap();
        let bytes = fs::read(&path).unwrap();

        let mut limit = bytes.clone();
        limit[7] = 1;
        let mut slow = bytes.clone();
        slow[9] = 100;
        let mut version = bytes.clone();
        version[6] = 2;
        let mut trailing = bytes.clone();
        trailing.push(0);
        for invalid in [
            limit,
            slow,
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
