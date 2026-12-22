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
/// One game's own settings: its digest, whether it uses them, and the
/// settings as in the current version of the shared file.
const GAME_HEADER: [u8; 7] = *b"P64DSG\x01";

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
        Self::decode([size, sharp, crop]).ok_or_else(|| SETTINGS.invalid())
    }

    fn decode([size, sharp, crop]: [u8; 3]) -> Option<Self> {
        let size = match size {
            0 => Size::Fit,
            1 => Size::Whole,
            2 => Size::Stretch,
            _ => return None,
        };
        let sharp = match sharp {
            0 => false,
            1 => true,
            _ => return None,
        };
        CROPS.contains(&crop).then_some(Self { size, sharp, crop })
    }

    fn encode(self) -> [u8; 3] {
        let size = match self.size {
            Size::Fit => 0,
            Size::Whole => 1,
            Size::Stretch => 2,
        };
        [size, u8::from(self.sharp), self.crop]
    }

    /// Replace the settings if they still match the editor's prior settings.
    /// A directory-sync error reports that replacement already took place.
    pub fn save(self, profile: &Path, previous: Self) -> Result<(), WriteStateError> {
        SETTINGS.save(profile, &self.encode(), || {
            Ok(Self::load(profile)? == previous)
        })
    }

    /// The settings of the game with this SHA-256, or None if it uses the
    /// shared ones.
    pub fn load_game(profile: &Path, digest: [u8; 32]) -> io::Result<Option<Self>> {
        let name = game_name(digest);
        let file = game_file(&name);
        let mut payload = [0; 36];
        if !file.load(profile, &mut payload)? {
            return Ok(None);
        }
        let (stored, choices) = payload.split_at(32);
        let &[own, size, sharp, crop] = choices else {
            unreachable!("the payload has 36 bytes");
        };
        match (own, Self::decode([size, sharp, crop])) {
            (0 | 1, Some(settings)) if stored == digest => Ok((own == 1).then_some(settings)),
            _ => Err(file.invalid()),
        }
    }

    /// Give one game its own settings, or with None the shared ones again,
    /// if its file still has the editor's prior choice.
    pub fn save_game(
        next: Option<Self>,
        profile: &Path,
        digest: [u8; 32],
        previous: Option<Self>,
    ) -> Result<(), WriteStateError> {
        let mut payload = digest.to_vec();
        payload.push(u8::from(next.is_some()));
        payload.extend(next.unwrap_or_default().encode());
        game_file(&game_name(digest)).save(profile, &payload, || {
            Ok(Self::load_game(profile, digest)? == previous)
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

fn game_name(digest: [u8; 32]) -> String {
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("display-{hex}.bin")
}

fn game_file(name: &str) -> SettingsFile<'_> {
    SettingsFile {
        name,
        kind: "game display",
        header: GAME_HEADER,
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
    fn a_game_keeps_its_own_settings_until_it_shares_them_again() {
        let TestProfile(profile) = &TestProfile::new();
        let (game, other) = ([0xaf; 32], [0x03; 32]);
        let path = profile.join(format!("display-{}.bin", "af".repeat(32)));
        assert_eq!(Settings::load_game(profile, game).unwrap(), None);
        assert!(!path.exists());
        let own = Settings {
            size: Size::Stretch,
            sharp: true,
            crop: 6,
        };
        Settings::save_game(Some(own), profile, game, None).unwrap();
        let mut bytes = b"P64DSG\x01".to_vec();
        bytes.extend([0xaf; 32]);
        bytes.extend([1, 2, 1, 6]);
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(Settings::load_game(profile, game).unwrap(), Some(own));
        assert_eq!(Settings::load_game(profile, other).unwrap(), None);
        assert_eq!(Settings::load(profile).unwrap(), Settings::default());
        // Another window changed it first.
        assert!(Settings::save_game(None, profile, game, None).is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes);
        Settings::save_game(None, profile, game, Some(own)).unwrap();
        assert_eq!(Settings::load_game(profile, game).unwrap(), None);

        // Another game's file, unknown values and other lengths are kept.
        for (at, value) in [(6, 2), (7, 0), (39, 2), (40, 3), (41, 2), (42, 1)] {
            let mut bad = bytes.clone();
            bad[at] = value;
            fs::write(&path, &bad).unwrap();
            assert!(Settings::load_game(profile, game).is_err(), "byte {at}");
            assert!(Settings::save_game(None, profile, game, None).is_err());
            assert_eq!(fs::read(&path).unwrap(), bad);
        }
        for bad in [&bytes[..42], &[&bytes[..], &[0]].concat()] {
            fs::write(&path, bad).unwrap();
            assert!(Settings::load_game(profile, game).is_err());
        }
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
