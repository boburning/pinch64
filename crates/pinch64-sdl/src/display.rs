// SPDX-License-Identifier: GPL-3.0-or-later

use crate::bindings::{SettingsFile, Unusable, game_name};
use pinch64_host::WriteStateError;
use std::{
    io::{self, Read},
    path::Path,
};

const SETTINGS: SettingsFile = SettingsFile {
    name: "display.bin",
    kind: "display",
    header: *b"P64DSP\x05",
};
/// This version had no crop.
const VERSION_1: &[u8] = b"P64DSP\x01";
/// This version had no television lines.
const VERSION_2: &[u8] = b"P64DSP\x02";
/// This version had no softer flashing.
const VERSION_3: &[u8] = b"P64DSP\x03";
/// This version had no double resolution.
const VERSION_4: &[u8] = b"P64DSP\x04";
/// One game's own settings: its digest, whether it uses them, and the
/// settings as in the current version of the shared file.
const GAME_HEADER: [u8; 7] = *b"P64DSG\x05";
/// This version had no television lines.
const GAME_VERSION_1: &[u8] = b"P64DSG\x01";
/// This version had no softer flashing.
const GAME_VERSION_2: &[u8] = b"P64DSG\x02";
/// This version had no double resolution.
const GAME_VERSION_3: &[u8] = b"P64DSG\x03";
/// This version and the older ones kept no settings that weren't in use.
const GAME_VERSION_4: &[u8] = b"P64DSG\x04";

/// The choices for [`Settings::crop`], in the order of the editor.
const CROPS: [u8; 5] = [0, 2, 4, 6, 8];

/// How the window sizes the game picture.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Size {
    /// The largest 4:3 picture that fits, or 16:9 with a wider view.
    #[default]
    Fit,
    /// The largest such picture whose height is a whole multiple of the
    /// game's lines.
    Whole,
    /// Fill the window, which changes the proportions.
    Stretch,
}

/// How dark the gaps between the game's lines are, as on a television.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Lines {
    #[default]
    Off,
    Light,
    Strong,
}

/// How the player draws the game's picture. The game never sees it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Settings {
    pub size: Size,
    /// Enlarge the picture without blending neighboring pixels.
    pub sharp: bool,
    /// How much of the picture to leave out at each edge, in percent.
    pub crop: u8,
    pub lines: Lines,
    /// Dim the picture while a large part of it flashes fast.
    pub soften_flashing: bool,
    /// Draw the game at twice its own resolution, from its next start.
    pub double_resolution: bool,
}

/// The settings one game has for itself. It keeps them while it uses the
/// shared ones.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GameSettings {
    pub in_use: bool,
    pub settings: Settings,
}

impl Settings {
    /// Load the settings, or the defaults without a file.
    pub fn load(profile: &Path) -> io::Result<Self> {
        let Some(file) = SETTINGS.open(profile)? else {
            return Ok(Self::default());
        };
        let mut bytes = Vec::new();
        file.take(14).read_to_end(&mut bytes)?;
        let (header, payload) = bytes
            .split_at_checked(SETTINGS.header.len())
            .ok_or_else(|| SETTINGS.invalid())?;
        let choices = match *payload {
            [size, sharp] if header == VERSION_1 => [size, sharp, 0, 0, 0, 0],
            [size, sharp, crop] if header == VERSION_2 => [size, sharp, crop, 0, 0, 0],
            [size, sharp, crop, lines] if header == VERSION_3 => [size, sharp, crop, lines, 0, 0],
            [size, sharp, crop, lines, soften] if header == VERSION_4 => {
                [size, sharp, crop, lines, soften, 0]
            }
            [size, sharp, crop, lines, soften, double] if header == SETTINGS.header => {
                [size, sharp, crop, lines, soften, double]
            }
            _ => return Err(SETTINGS.invalid()),
        };
        Self::decode(choices).ok_or_else(|| SETTINGS.invalid())
    }

    fn decode([size, sharp, crop, lines, soften, double]: [u8; 6]) -> Option<Self> {
        let size = match size {
            0 => Size::Fit,
            1 => Size::Whole,
            2 => Size::Stretch,
            _ => return None,
        };
        let switch = |value| match value {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        };
        let lines = match lines {
            0 => Lines::Off,
            1 => Lines::Light,
            2 => Lines::Strong,
            _ => return None,
        };
        CROPS.contains(&crop).then_some(Self {
            size,
            sharp: switch(sharp)?,
            crop,
            lines,
            soften_flashing: switch(soften)?,
            double_resolution: switch(double)?,
        })
    }

    fn encode(self) -> [u8; 6] {
        let size = match self.size {
            Size::Fit => 0,
            Size::Whole => 1,
            Size::Stretch => 2,
        };
        let lines = match self.lines {
            Lines::Off => 0,
            Lines::Light => 1,
            Lines::Strong => 2,
        };
        [
            size,
            u8::from(self.sharp),
            self.crop,
            lines,
            u8::from(self.soften_flashing),
            u8::from(self.double_resolution),
        ]
    }

    /// Replace the settings if they still match the editor's prior settings.
    /// A directory-sync error reports that replacement already took place.
    pub fn save(self, profile: &Path, previous: Self) -> Result<(), WriteStateError> {
        SETTINGS.save(profile, &self.encode(), || {
            Ok(Self::load(profile)? == previous)
        })
    }

    /// The settings of the game with this SHA-256, or None if it has none.
    pub fn load_game(profile: &Path, digest: [u8; 32]) -> io::Result<Option<GameSettings>> {
        let name = game_name("display", digest);
        let file = game_file(&name);
        let Some(open) = file.open(profile)? else {
            return Ok(None);
        };
        let mut bytes = Vec::new();
        open.take(47).read_to_end(&mut bytes)?;
        // Older versions are shorter. Their missing choices are Off.
        let older = [
            (43, GAME_VERSION_1),
            (44, GAME_VERSION_2),
            (45, GAME_VERSION_3),
            (46, GAME_VERSION_4),
        ]
        .into_iter()
        .any(|(length, version)| bytes.len() == length && bytes.starts_with(version));
        if older {
            bytes[..7].copy_from_slice(&GAME_HEADER);
            bytes.resize(46, 0);
        }
        let choices = bytes
            .strip_prefix(&GAME_HEADER)
            .and_then(|payload| payload.strip_prefix(&digest));
        let Some(&[own @ (0 | 1), size, sharp, crop, lines, soften, double]) = choices else {
            return Err(file.invalid());
        };
        let settings = Self::decode([size, sharp, crop, lines, soften, double])
            .ok_or_else(|| file.invalid())?;
        let in_use = own == 1;
        Ok((in_use || !older).then_some(GameSettings { in_use, settings }))
    }

    /// Replace a game's record if it still matches the editor's prior one.
    pub fn save_game(
        next: GameSettings,
        profile: &Path,
        digest: [u8; 32],
        previous: Option<GameSettings>,
    ) -> Result<(), WriteStateError> {
        let mut payload = digest.to_vec();
        payload.push(u8::from(next.in_use));
        payload.extend(next.settings.encode());
        game_file(&game_name("display", digest)).save(profile, &payload, || {
            Ok(Self::load_game(profile, digest)? == previous)
        })
    }

    /// Delete a game's record if it is still this one, so that it has none.
    pub fn delete_game(
        profile: &Path,
        digest: [u8; 32],
        previous: GameSettings,
    ) -> Result<(), WriteStateError> {
        game_file(&game_name("display", digest)).delete(profile, || {
            Ok(Self::load_game(profile, digest)? == Some(previous))
        })
    }

    /// Why [`Self::load_game`] failed.
    pub fn unusable_game(profile: &Path, digest: [u8; 32]) -> Unusable {
        game_file(&game_name("display", digest)).unusable(profile)
    }

    /// Return a game to the shared settings if its own can't be used, for
    /// this reason. Its file is kept under another name.
    pub fn set_aside_game(
        profile: &Path,
        digest: [u8; 32],
        reason: Unusable,
    ) -> Result<(), WriteStateError> {
        game_file(&game_name("display", digest))
            .set_aside(profile, reason, || Self::load_game(profile, digest).is_ok())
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

    pub fn next_lines(mut self) -> Self {
        self.lines = match self.lines {
            Lines::Off => Lines::Light,
            Lines::Light => Lines::Strong,
            Lines::Strong => Lines::Off,
        };
        self
    }

    pub fn toggle_sharp(mut self) -> Self {
        self.sharp = !self.sharp;
        self
    }

    pub fn toggle_soften_flashing(mut self) -> Self {
        self.soften_flashing = !self.soften_flashing;
        self
    }

    pub fn toggle_double_resolution(mut self) -> Self {
        self.double_resolution = !self.double_resolution;
        self
    }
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
        assert_eq!((defaults.crop, defaults.lines), (0, Lines::Off));
        assert!(!defaults.soften_flashing && !defaults.double_resolution);
        assert!(!path.exists());

        let mut current = defaults;
        for (size, byte, crop, lines, line_byte) in [
            (Size::Whole, 1, 2, Lines::Light, 1),
            (Size::Stretch, 2, 4, Lines::Strong, 2),
            (Size::Fit, 0, 6, Lines::Off, 0),
            (Size::Whole, 1, 8, Lines::Light, 1),
            (Size::Stretch, 2, 0, Lines::Strong, 2),
        ] {
            let next = current
                .next_size()
                .toggle_sharp()
                .next_crop()
                .next_lines()
                .toggle_soften_flashing();
            // Not in step with the switches above.
            let next = if size == Size::Fit {
                next
            } else {
                next.toggle_double_resolution()
            };
            assert_ne!(next.soften_flashing, current.soften_flashing);
            assert_eq!((next.size, next.crop, next.lines), (size, crop, lines));
            next.save(profile, current).unwrap();
            assert_eq!(Settings::load(profile).unwrap(), next);
            let mut bytes = b"P64DSP\x05".to_vec();
            let soften = u8::from(next.soften_flashing);
            let double = u8::from(next.double_resolution);
            bytes.extend([byte, u8::from(next.sharp), crop, line_byte, soften, double]);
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
    fn older_records_load_with_the_newer_choices_off() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("display.bin");
        fs::write(&path, b"P64DSP\x01\x01\x01").unwrap();
        let loaded = Settings::load(profile).unwrap();
        let expected = Settings {
            size: Size::Whole,
            sharp: true,
            crop: 0,
            lines: Lines::Off,
            soften_flashing: false,
            double_resolution: false,
        };
        assert_eq!(loaded, expected);
        loaded.next_crop().save(profile, loaded).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"P64DSP\x05\x01\x01\x02\0\0\0");

        fs::write(&path, b"P64DSP\x02\x01\x01\x06").unwrap();
        let expected = Settings {
            crop: 6,
            ..expected
        };
        assert_eq!(Settings::load(profile).unwrap(), expected);

        fs::write(&path, b"P64DSP\x03\x01\x01\x06\x02").unwrap();
        let strong = Settings {
            lines: Lines::Strong,
            ..expected
        };
        assert_eq!(Settings::load(profile).unwrap(), strong);

        fs::write(&path, b"P64DSP\x04\x01\x01\x06\x02\x01").unwrap();
        let soft = Settings {
            soften_flashing: true,
            ..strong
        };
        assert_eq!(Settings::load(profile).unwrap(), soft);

        let digest = [0xaf; 32];
        let path = profile.join(format!("display-{}.bin", "af".repeat(32)));
        let own = |settings| GameSettings {
            in_use: true,
            settings,
        };
        let double = soft.toggle_double_resolution();
        for (header, choices, expected) in [
            (b"P64DSG\x04", &[1, 1, 6, 2, 1, 1][..], double),
            (b"P64DSG\x03", &[1, 1, 6, 2, 1], soft),
            (b"P64DSG\x02", &[1, 1, 6, 2], strong),
            (b"P64DSG\x01", &[1, 1, 6], expected),
        ] {
            for (in_use, loaded) in [(1, Some(own(expected))), (0, None)] {
                let bytes = [header, &digest[..], &[in_use], choices].concat();
                fs::write(&path, &bytes).unwrap();
                assert_eq!(Settings::load_game(profile, digest).unwrap(), loaded);
            }
        }
        let next = own(expected.next_lines());
        Settings::save_game(next, profile, digest, None).unwrap();
        assert_eq!(Settings::load_game(profile, digest).unwrap(), Some(next));
    }

    #[test]
    fn a_game_keeps_its_own_settings_while_it_uses_the_shared_ones() {
        let TestProfile(profile) = &TestProfile::new();
        let (game, other) = ([0xaf; 32], [0x03; 32]);
        let path = profile.join(format!("display-{}.bin", "af".repeat(32)));
        assert_eq!(Settings::load_game(profile, game).unwrap(), None);
        assert!(!path.exists());
        let own = GameSettings {
            in_use: true,
            settings: Settings {
                size: Size::Stretch,
                sharp: true,
                crop: 6,
                lines: Lines::Strong,
                soften_flashing: true,
                double_resolution: true,
            },
        };
        let kept = GameSettings {
            in_use: false,
            ..own
        };
        Settings::save_game(own, profile, game, None).unwrap();
        let mut bytes = b"P64DSG\x05".to_vec();
        bytes.extend([0xaf; 32]);
        bytes.extend([1, 2, 1, 6, 2, 1, 1]);
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(Settings::load_game(profile, game).unwrap(), Some(own));
        assert_eq!(Settings::load_game(profile, other).unwrap(), None);
        assert_eq!(Settings::load(profile).unwrap(), Settings::default());
        // Another window changed it first.
        assert!(Settings::save_game(kept, profile, game, None).is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes);
        Settings::save_game(kept, profile, game, Some(own)).unwrap();
        assert_eq!(Settings::load_game(profile, game).unwrap(), Some(kept));
        // Even the defaults are a choice of the game's own.
        let defaults = GameSettings {
            settings: Settings::default(),
            ..kept
        };
        Settings::save_game(defaults, profile, game, Some(kept)).unwrap();
        assert_eq!(Settings::load_game(profile, game).unwrap(), Some(defaults));

        // Another game's file, unknown values and other lengths are kept.
        for (at, value) in [
            (6, 1),
            (6, 2),
            (6, 3),
            (6, 6),
            (7, 0),
            (39, 2),
            (40, 3),
            (41, 2),
            (42, 1),
            (43, 3),
            (44, 2),
            (45, 2),
        ] {
            let mut bad = bytes.clone();
            bad[at] = value;
            fs::write(&path, &bad).unwrap();
            assert!(Settings::load_game(profile, game).is_err(), "byte {at}");
            assert!(Settings::save_game(kept, profile, game, None).is_err());
            assert_eq!(fs::read(&path).unwrap(), bad);
        }
        for bad in [
            &bytes[..6],
            &bytes[..43],
            &bytes[..44],
            &bytes[..45],
            &[&bytes[..], &[0]].concat(),
        ] {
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
            b"P64DSP\x03\0\0\0\x03",
            b"P64DSP\x03\0\0\0\0\0",
            b"P64DSP\x04\0\0\0\0",
            b"P64DSP\x04\0\0\0\0\x02",
            b"P64DSP\x04\0\0\0\0\0\0",
            b"P64DSP\x05\0\0\0\0\0",
            b"P64DSP\x05\0\0\0\0\0\x02",
            b"P64DSP\x05\0\0\0\0\0\0\0",
            b"P64DSP\x06\0\0\0\0\0\0",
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
