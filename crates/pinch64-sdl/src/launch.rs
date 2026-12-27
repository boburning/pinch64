// SPDX-License-Identifier: GPL-3.0-or-later

use crate::bindings::SettingsFile;
use pinch64_host::WriteStateError;
use std::{io, path::Path};

const SETTINGS: SettingsFile = SettingsFile {
    name: "launch.bin",
    kind: "launch",
    header: *b"P64LCH\x01",
};

/// What happens when a game opens, and when the player starts.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Settings {
    /// Go on from where the game ended last, instead of from its beginning.
    pub resume: bool,
    /// Go on in the last game when the player starts, instead of showing Home.
    pub reopen: bool,
}

impl Settings {
    /// Load the settings, or the defaults without a file.
    pub fn load(profile: &Path) -> io::Result<Self> {
        let mut flags = [0];
        SETTINGS.load(profile, &mut flags)?;
        match flags {
            [flags @ 0..=3] => Ok(Self {
                resume: flags & 1 != 0,
                reopen: flags & 2 != 0,
            }),
            _ => Err(SETTINGS.invalid()),
        }
    }

    /// Replace the settings if they still match the editor's prior settings.
    /// A directory-sync error reports that replacement already took place.
    pub fn save(self, profile: &Path, previous: Self) -> Result<(), WriteStateError> {
        let flags = u8::from(self.resume) | u8::from(self.reopen) << 1;
        SETTINGS.save(profile, &[flags], || Ok(Self::load(profile)? == previous))
    }

    pub fn toggle_resume(self) -> Self {
        Self {
            resume: !self.resume,
            ..self
        }
    }

    pub fn toggle_reopen(self) -> Self {
        Self {
            reopen: !self.reopen,
            ..self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bindings::TestProfile;
    use std::fs;

    #[test]
    fn games_start_from_their_beginning_until_the_player_says_otherwise() {
        let TestProfile(profile) = &TestProfile::new();
        let off = Settings::load(profile).unwrap();
        let path = profile.join("launch.bin");
        assert_eq!(off, Settings::default());
        assert!(!off.resume && !off.reopen && !path.exists());
        let on = off.toggle_resume();
        on.save(profile, off).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"P64LCH\x01\x01");
        assert_eq!(Settings::load(profile).unwrap(), on);
        let both = on.toggle_reopen();
        assert!(both.resume && both.reopen);
        both.save(profile, on).unwrap();
        assert_eq!(Settings::load(profile).unwrap(), both);
        let last = both.toggle_resume();
        assert!(!last.resume && last.reopen);
        last.save(profile, both).unwrap();
        assert_eq!(Settings::load(profile).unwrap(), last);
        on.save(profile, last).unwrap();
        // Another window changed it.
        assert!(on.save(profile, off).is_err());
        for invalid in [&b"P64LCH\x01\x04"[..], b"P64LCH\x02\x01", b"P64LCH\x01"] {
            fs::write(&path, invalid).unwrap();
            assert!(Settings::load(profile).is_err());
            assert!(off.save(profile, on).is_err());
            assert_eq!(fs::read(&path).unwrap(), invalid);
        }
    }
}
