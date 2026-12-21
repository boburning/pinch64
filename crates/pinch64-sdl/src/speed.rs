// SPDX-License-Identifier: GPL-3.0-or-later

use crate::bindings::SettingsFile;
use pinch64_host::WriteStateError;
use std::io::{self, Read};
use std::path::Path;

const SETTINGS: SettingsFile = SettingsFile {
    name: "speed.bin",
    kind: "speed",
    header: *b"P64SPD\x02",
};
/// Version 1 held only the limit and slow-motion speed. It still loads.
const VERSION_1: [u8; 7] = *b"P64SPD\x01";
const LENGTH: usize = 6;

/// Keys a speed control can use. None of them can drive a game control,
/// so the two key sets never collide. Escape pauses, F1 and F2 load and save
/// the temporary state, F9 steps frames, F10 is reserved for screenshots and
/// F11 toggles fullscreen.
pub mod key {
    pub const TAB: u8 = b'\t';
    pub const BACKQUOTE: u8 = b'`';
    /// F1 to F12 are 0xF1 to 0xFC.
    pub const F1: u8 = 0xF1;
    pub const F8: u8 = 0xF8;
    pub const F2: u8 = 0xF2;
    pub const F9: u8 = 0xF9;
    pub const F10: u8 = 0xFA;
    pub const F11: u8 = 0xFB;
    /// Keys the player reserves for its other hotkeys.
    pub const RESERVED: [u8; 5] = [F1, F2, F9, F10, F11];
    pub const F12: u8 = 0xFC;
    pub const PUNCTUATION: &[u8] = b"-=[]\\;',./";

    pub fn supported(key: u8) -> bool {
        matches!(key, TAB | BACKQUOTE)
            || (F1..=F12).contains(&key) && !RESERVED.contains(&key)
            || PUNCTUATION.contains(&key)
    }
}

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
    /// Play sound during fast-forward instead of muting it.
    pub fast_audio: bool,
    /// The keys that hold fast-forward and slow motion. With Shift they
    /// toggle. See [`key`].
    pub fast_key: u8,
    pub slow_key: u8,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            fast_limit: 0,
            slow_speed: 50,
            fast_audio: false,
            fast_key: key::TAB,
            slow_key: key::F8,
        }
    }
}

impl Settings {
    pub fn load(profile: &Path) -> io::Result<Self> {
        let Some(file) = SETTINGS.open(profile)? else {
            return Ok(Self::default());
        };
        let mut bytes = Vec::new();
        // One byte past the longest record shows a longer file is invalid.
        file.take((SETTINGS.header.len() + LENGTH + 1) as u64)
            .read_to_end(&mut bytes)?;
        let (header, payload) = bytes
            .split_at_checked(SETTINGS.header.len())
            .ok_or_else(|| SETTINGS.invalid())?;
        let mut record = Self::default().bytes();
        if header == SETTINGS.header && payload.len() == LENGTH {
            record.copy_from_slice(payload);
        } else if header == VERSION_1 && payload.len() == 3 {
            // Keep the default sound and keys after an older record.
            record[..3].copy_from_slice(payload);
        } else {
            return Err(SETTINGS.invalid());
        }
        let settings = Self {
            fast_limit: u16::from_le_bytes([record[0], record[1]]),
            slow_speed: record[2],
            fast_audio: match record[3] {
                0 => false,
                1 => true,
                _ => return Err(SETTINGS.invalid()),
            },
            fast_key: record[4],
            slow_key: record[5],
        };
        let settings = settings.release_hotkeys();
        settings
            .valid()
            .then_some(settings)
            .ok_or_else(|| SETTINGS.invalid())
    }

    /// F1, F2 and F10 became player hotkeys after version 2 shipped. A
    /// record that binds one keeps its other settings, and that control
    /// takes its default key, or the other default if that one is taken.
    fn release_hotkeys(mut self) -> Self {
        const TAKEN: [u8; 3] = [key::F1, key::F2, key::F10];
        let defaults = Self::default();
        if TAKEN.contains(&self.fast_key) {
            self.fast_key = if self.slow_key == defaults.fast_key {
                defaults.slow_key
            } else {
                defaults.fast_key
            };
        }
        if TAKEN.contains(&self.slow_key) {
            self.slow_key = if self.fast_key == defaults.slow_key {
                defaults.fast_key
            } else {
                defaults.slow_key
            };
        }
        self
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

    /// The settings with fast-forward sound switched.
    pub fn toggle_fast_audio(self) -> Self {
        Self {
            fast_audio: !self.fast_audio,
            ..self
        }
    }

    /// Assign a key to fast-forward (`fast`) or slow motion. Choosing the
    /// other control's key swaps them. None for an unsupported key.
    pub fn bind(mut self, fast: bool, key: u8) -> Option<Self> {
        if !key::supported(key) {
            return None;
        }
        let (target, other) = if fast {
            (&mut self.fast_key, &mut self.slow_key)
        } else {
            (&mut self.slow_key, &mut self.fast_key)
        };
        if *other == key {
            *other = *target;
        }
        *target = key;
        Some(self)
    }

    /// Default keys, keeping the other settings.
    pub fn default_keys(self) -> Self {
        let defaults = Self::default();
        Self {
            fast_key: defaults.fast_key,
            slow_key: defaults.slow_key,
            ..self
        }
    }

    fn bytes(self) -> [u8; LENGTH] {
        let [low, high] = self.fast_limit.to_le_bytes();
        [
            low,
            high,
            self.slow_speed,
            u8::from(self.fast_audio),
            self.fast_key,
            self.slow_key,
        ]
    }

    fn valid(self) -> bool {
        FAST_LIMITS.contains(&self.fast_limit)
            && SLOW_SPEEDS.contains(&self.slow_speed)
            && key::supported(self.fast_key)
            && key::supported(self.slow_key)
            && self.fast_key != self.slow_key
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
        assert_eq!(
            fs::read(&path).unwrap(),
            b"P64SPD\x02\xc8\x00\x4b\x00\x09\xf8".to_vec()
        );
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
        let mut audio = bytes.clone();
        audio[10] = 2;
        let mut game_key = bytes.clone();
        game_key[11] = b'A';
        let mut frame_advance = bytes.clone();
        frame_advance[12] = key::F9;
        let mut same = bytes.clone();
        same[12] = same[11];
        let mut version = bytes.clone();
        version[6] = 3;
        let mut trailing = bytes.clone();
        trailing.push(0);
        for invalid in [
            limit,
            slow,
            audio,
            game_key,
            frame_advance,
            same,
            b"P64SPD\x01\x96\x00\x32\x00".to_vec(),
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

    #[test]
    fn version_1_records_load_with_default_sound_and_keys() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("speed.bin");
        fs::create_dir_all(profile).unwrap();
        fs::write(&path, b"P64SPD\x01\x96\x00\x19").unwrap();
        let loaded = Settings::load(profile).unwrap();
        assert_eq!(
            loaded,
            Settings {
                fast_limit: 150,
                slow_speed: 25,
                ..Settings::default()
            }
        );
        // The next save writes version 2.
        let next = loaded.toggle_fast_audio();
        next.save(profile, loaded).unwrap();
        assert_eq!(
            fs::read(&path).unwrap(),
            b"P64SPD\x02\x96\x00\x19\x01\x09\xf8".to_vec()
        );
    }

    #[test]
    fn records_with_keys_now_reserved_load_with_default_keys() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("speed.bin");
        fs::create_dir_all(profile).unwrap();
        let kept = Settings {
            fast_limit: 300,
            slow_speed: 75,
            fast_audio: true,
            ..Settings::default()
        };
        for ((fast, slow), expected) in [
            ((key::F2, b'`'), (key::TAB, b'`')),
            ((key::F1, key::TAB), (key::F8, key::TAB)),
            ((b'`', key::F10), (b'`', key::F8)),
            ((key::F8, key::F1), (key::F8, key::TAB)),
            ((key::F1, key::F2), (key::TAB, key::F8)),
        ] {
            let mut record = b"P64SPD\x02\x2c\x01\x4b\x01".to_vec();
            record.extend([fast, slow]);
            fs::write(&path, &record).unwrap();
            let loaded = Settings::load(profile).unwrap();
            assert_eq!(
                loaded,
                Settings {
                    fast_key: expected.0,
                    slow_key: expected.1,
                    ..kept
                }
            );
            // The next save writes the replacement keys.
            loaded.save(profile, loaded).unwrap();
            assert_eq!(fs::read(&path).unwrap()[11..], [expected.0, expected.1]);
        }
    }

    #[test]
    fn speed_keys_swap_and_refuse_game_and_reserved_keys() {
        let defaults = Settings::default();
        let swapped = defaults.bind(true, key::F8).unwrap();
        assert_eq!((swapped.fast_key, swapped.slow_key), (key::F8, key::TAB));
        let moved = defaults.bind(false, b'`').unwrap();
        assert_eq!((moved.fast_key, moved.slow_key), (key::TAB, b'`'));
        for refused in [
            b'A',
            b'5',
            b' ',
            b'\r',
            b'<',
            key::F1,
            key::F2,
            key::F9,
            key::F10,
            key::F11,
            0x1b,
            0xFD,
        ] {
            assert_eq!(defaults.bind(true, refused), None, "{refused:#x}");
        }
        assert!(moved.toggle_fast_audio().default_keys().fast_audio);
        assert_eq!(moved.default_keys(), defaults);
    }
}
