// SPDX-License-Identifier: GPL-3.0-or-later

use crate::bindings::SettingsFile;
use pinch64_host::WriteStateError;
use std::{io, path::Path};

const SETTINGS: SettingsFile = SettingsFile {
    name: "display.bin",
    kind: "display",
    header: *b"P64DSP\x01",
};

/// How the window sizes the game picture.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Size {
    /// The largest 4:3 picture that fits.
    #[default]
    Fit,
    /// The largest 4:3 picture whose height is a whole multiple of the
    /// game's lines.
    Whole,
    /// Fill the window, which changes the proportions.
    Stretch,
}

/// How the window draws the finished game picture. The game never sees it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Settings {
    pub size: Size,
    /// Enlarge the picture without blending neighboring pixels.
    pub sharp: bool,
}

impl Settings {
    /// Load the settings, or the defaults without a file.
    pub fn load(profile: &Path) -> io::Result<Self> {
        let mut bytes = [0; 2];
        SETTINGS.load(profile, &mut bytes)?;
        let size = match bytes[0] {
            0 => Size::Fit,
            1 => Size::Whole,
            2 => Size::Stretch,
            _ => return Err(SETTINGS.invalid()),
        };
        let sharp = match bytes[1] {
            0 => false,
            1 => true,
            _ => return Err(SETTINGS.invalid()),
        };
        Ok(Self { size, sharp })
    }

    /// Replace the settings if they still match the editor's prior settings.
    /// A directory-sync error reports that replacement already took place.
    pub fn save(self, profile: &Path, previous: Self) -> Result<(), WriteStateError> {
        let size = match self.size {
            Size::Fit => 0,
            Size::Whole => 1,
            Size::Stretch => 2,
        };
        SETTINGS.save(profile, &[size, u8::from(self.sharp)], || {
            Ok(Self::load(profile)? == previous)
        })
    }

    pub fn next_size(mut self) -> Self {
        self.size = match self.size {
            Size::Fit => Size::Whole,
            Size::Whole => Size::Stretch,
            Size::Stretch => Size::Fit,
        };
        self
    }

    pub fn toggle_sharp(mut self) -> Self {
        self.sharp = !self.sharp;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bindings::TestProfile;
    use std::fs;

    #[test]
    fn every_choice_round_trips_and_stale_updates_are_refused() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("display.bin");
        let defaults = Settings::load(profile).unwrap();
        assert_eq!((defaults.size, defaults.sharp), (Size::Fit, false));
        assert!(!path.exists());

        let mut current = defaults;
        for (size, byte) in [(Size::Whole, 1), (Size::Stretch, 2), (Size::Fit, 0)] {
            let next = current.next_size().toggle_sharp();
            assert_eq!(next.size, size);
            next.save(profile, current).unwrap();
            assert_eq!(Settings::load(profile).unwrap(), next);
            let mut bytes = b"P64DSP\x01".to_vec();
            bytes.extend([byte, u8::from(next.sharp)]);
            assert_eq!(fs::read(&path).unwrap(), bytes);
            current = next;
        }
        assert!(matches!(
            defaults.next_size().save(profile, defaults),
            Err(WriteStateError::BeforeReplacement(error))
                if error.kind() == io::ErrorKind::AlreadyExists
        ));
        assert_eq!(Settings::load(profile).unwrap(), current);
    }

    #[test]
    fn unknown_records_are_refused_and_kept() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("display.bin");
        let defaults = Settings::default();
        for bytes in [
            &b"P64DSP\x02\0\0"[..],
            b"P64DSP\x01\x03\0",
            b"P64DSP\x01\0\x02",
            b"P64DSP\x01\0",
            b"P64DSP\x01\0\0\0",
        ] {
            fs::write(&path, bytes).unwrap();
            assert!(Settings::load(profile).is_err());
            assert!(defaults.next_size().save(profile, defaults).is_err());
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
    }
}
