// SPDX-License-Identifier: GPL-3.0-or-later

use crate::bindings::SettingsFile;
use pinch64_host::WriteStateError;
use std::{
    io::{self, Read},
    path::Path,
};

const SETTINGS: SettingsFile = SettingsFile {
    name: "display.bin",
    kind: "display",
    header: *b"P64DSP\x02",
};
/// This version had no crop.
const VERSION_1: &[u8] = b"P64DSP\x01";

/// The choices for [`Settings::crop`], in the order of the editor.
const CROPS: [u8; 5] = [0, 2, 4, 6, 8];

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
    /// How much of the picture to leave out at each edge, in percent.
    pub crop: u8,
}

impl Settings {
    /// Load the settings, or the defaults without a file.
    pub fn load(profile: &Path) -> io::Result<Self> {
        let Some(file) = SETTINGS.open(profile)? else {
            return Ok(Self::default());
        };
        let mut bytes = Vec::new();
        file.take(11).read_to_end(&mut bytes)?;
        let (header, payload) = bytes
            .split_at_checked(SETTINGS.header.len())
            .ok_or_else(|| SETTINGS.invalid())?;
        let (size, sharp, crop) = match *payload {
            [size, sharp] if header == VERSION_1 => (size, sharp, 0),
            [size, sharp, crop] if header == SETTINGS.header => (size, sharp, crop),
            _ => return Err(SETTINGS.invalid()),
        };
        let size = match size {
            0 => Size::Fit,
            1 => Size::Whole,
            2 => Size::Stretch,
            _ => return Err(SETTINGS.invalid()),
        };
        let sharp = match sharp {
            0 => false,
            1 => true,
            _ => return Err(SETTINGS.invalid()),
        };
        if !CROPS.contains(&crop) {
            return Err(SETTINGS.invalid());
        }
        Ok(Self { size, sharp, crop })
    }

    /// Replace the settings if they still match the editor's prior settings.
    /// A directory-sync error reports that replacement already took place.
    pub fn save(self, profile: &Path, previous: Self) -> Result<(), WriteStateError> {
        let size = match self.size {
            Size::Fit => 0,
            Size::Whole => 1,
            Size::Stretch => 2,
        };
        SETTINGS.save(profile, &[size, u8::from(self.sharp), self.crop], || {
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

    pub fn next_crop(mut self) -> Self {
        let now = CROPS.iter().position(|&crop| crop == self.crop);
        self.crop = CROPS[now.map_or(0, |now| (now + 1) % CROPS.len())];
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
        assert_eq!(defaults.crop, 0);
        assert!(!path.exists());

        let mut current = defaults;
        for (size, byte, crop) in [
            (Size::Whole, 1, 2),
            (Size::Stretch, 2, 4),
            (Size::Fit, 0, 6),
            (Size::Whole, 1, 8),
            (Size::Stretch, 2, 0),
        ] {
            let next = current.next_size().toggle_sharp().next_crop();
            assert_eq!((next.size, next.crop), (size, crop));
            next.save(profile, current).unwrap();
            assert_eq!(Settings::load(profile).unwrap(), next);
            let mut bytes = b"P64DSP\x02".to_vec();
            bytes.extend([byte, u8::from(next.sharp), crop]);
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
    fn version_1_records_load_without_a_crop() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("display.bin");
        fs::write(&path, b"P64DSP\x01\x01\x01").unwrap();
        let loaded = Settings::load(profile).unwrap();
        let expected = Settings {
            size: Size::Whole,
            sharp: true,
            crop: 0,
        };
        assert_eq!(loaded, expected);
        loaded.next_crop().save(profile, loaded).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"P64DSP\x02\x01\x01\x02");
    }

    #[test]
    fn unknown_records_are_refused_and_kept() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("display.bin");
        let defaults = Settings::default();
        for bytes in [
            &b"P64DSP\x02\0\0"[..],
            b"P64DSP\x02\0\0\x01",
            b"P64DSP\x02\0\0\x0a",
            b"P64DSP\x02\0\0\0\0",
            b"P64DSP\x03\0\0\0",
            b"P64DSP",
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
