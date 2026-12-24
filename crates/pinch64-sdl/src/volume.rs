// SPDX-License-Identifier: GPL-3.0-or-later

use crate::bindings::SettingsFile;
use pinch64_host::WriteStateError;
use std::{io, path::Path};

const SETTINGS: SettingsFile = SettingsFile {
    name: "volume.bin",
    kind: "volume",
    header: *b"P64VOL\x01",
};

const FULL: u8 = 100;
/// How far one press of a volume key goes, in percent.
const STEP: u8 = 10;
/// How far the pause menu's row goes, which only turns the volume down.
const ROW_STEP: u8 = 20;

/// How loud this computer plays the finished sound. The game never sees it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Volume {
    /// In percent, a multiple of [`STEP`].
    level: u8,
    /// Until the player closes, so that it never starts without sound for
    /// a reason that nobody remembers.
    muted: bool,
}

impl Default for Volume {
    fn default() -> Self {
        Self {
            level: FULL,
            muted: false,
        }
    }
}

impl Volume {
    /// Load the level, or full volume without a file.
    pub fn load(profile: &Path) -> io::Result<Self> {
        let mut level = [0];
        if !SETTINGS.load(profile, &mut level)? {
            return Ok(Self::default());
        }
        let [level] = level;
        if level > FULL || !level.is_multiple_of(STEP) {
            return Err(SETTINGS.invalid());
        }
        Ok(Self {
            level,
            muted: false,
        })
    }

    /// Save the level. The last window to change it wins. A file that can't
    /// be read is kept.
    pub fn save(self, profile: &Path) -> Result<(), WriteStateError> {
        SETTINGS.save(profile, &[self.level], || Self::load(profile).map(|_| true))
    }

    pub fn level(self) -> u8 {
        self.level
    }

    pub fn muted(self) -> bool {
        self.muted
    }

    /// One step up. Any change of the level also ends a mute.
    pub fn louder(self) -> Self {
        Self {
            level: (self.level + STEP).min(FULL),
            muted: false,
        }
    }

    pub fn quieter(self) -> Self {
        Self {
            level: self.level.saturating_sub(STEP),
            muted: false,
        }
    }

    pub fn toggle_mute(self) -> Self {
        Self {
            muted: !self.muted,
            ..self
        }
    }

    /// The next choice of a single button: down in larger steps to 0, then
    /// full again. While muted, the sound comes back first.
    pub fn next(self) -> Self {
        let level = match self.level {
            level if self.muted => level,
            0 => FULL,
            level => (level - 1) / ROW_STEP * ROW_STEP,
        };
        Self {
            level,
            muted: false,
        }
    }

    /// What to multiply the samples by. Squared, because equal steps of the
    /// samples would sound larger the quieter it gets.
    pub fn gain(self) -> f32 {
        if self.muted {
            return 0.0;
        }
        (f32::from(self.level) / f32::from(FULL)).powi(2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bindings::TestProfile;
    use std::fs;

    #[test]
    fn keys_step_mute_and_stop_at_both_ends() {
        let full = Volume::default();
        assert_eq!((full.level(), full.muted(), full.gain()), (100, false, 1.0));
        assert_eq!(full.louder(), full);
        let mut volume = full;
        for level in [90, 80, 70, 60, 50, 40, 30, 20, 10, 0, 0] {
            let next = volume.quieter();
            assert_eq!(next.level(), level);
            assert!(next.gain() < volume.gain() || volume.level() == 0);
            volume = next;
        }
        assert_eq!(volume.gain(), 0.0);
        assert_eq!(volume.louder().level(), 10);

        let muted = full.quieter().toggle_mute();
        assert_eq!((muted.level(), muted.gain()), (90, 0.0));
        assert_eq!(muted.toggle_mute(), full.quieter());
        for (changed, level) in [(muted.louder(), 100), (muted.quieter(), 80)] {
            assert_eq!((changed.level(), changed.muted()), (level, false));
        }
    }

    #[test]
    fn the_row_reaches_silence_and_full_volume() {
        let mut volume = Volume::default().quieter().quieter().quieter();
        for level in [60, 40, 20, 0, 100, 80] {
            volume = volume.next();
            assert_eq!(volume.level(), level);
        }
        let heard = volume.toggle_mute().next();
        assert_eq!(heard, volume);
    }

    #[test]
    fn the_level_is_kept_and_a_mute_is_not() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("volume.bin");
        assert_eq!(Volume::load(profile).unwrap(), Volume::default());
        assert!(!path.exists());
        let quiet = Volume::default().quieter();
        quiet.toggle_mute().save(profile).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"P64VOL\x01\x5a");
        assert_eq!(Volume::load(profile).unwrap(), quiet);
        // Another window's level doesn't stop this one.
        Volume::default().save(profile).unwrap();
        quiet.save(profile).unwrap();
        assert_eq!(Volume::load(profile).unwrap(), quiet);
    }

    #[test]
    fn unknown_records_are_refused_and_kept() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("volume.bin");
        for bytes in [
            &b"P64VOL\x01"[..],
            b"P64VOL\x01\x55",
            b"P64VOL\x01\x6e",
            b"P64VOL\x01\x5a\0",
            b"P64VOL\x02\x5a",
        ] {
            fs::write(&path, bytes).unwrap();
            assert!(Volume::load(profile).is_err());
            assert!(Volume::default().save(profile).is_err());
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
    }
}
