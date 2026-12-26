// SPDX-License-Identifier: GPL-3.0-or-later

use crate::bindings::SettingsFile;
use pinch64_host::WriteStateError;
use std::{io, path::Path};

const SETTINGS: SettingsFile = SettingsFile {
    name: "launch.bin",
    kind: "launch",
    header: *b"P64LCH\x01",
};

/// What happens when a game opens, for every game in a profile.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Settings {
    /// Go on from where the game ended last, instead of from its beginning.
    pub resume: bool,
}

impl Settings {
    /// Load the settings, or the defaults without a file.
    pub fn load(profile: &Path) -> io::Result<Self> {
        let mut resume = [0];
        SETTINGS.load(profile, &mut resume)?;
        match resume {
            [resume @ 0..=1] => Ok(Self {
                resume: resume == 1,
            }),
            _ => Err(SETTINGS.invalid()),
        }
    }

    /// Replace the settings if they still match the editor's prior settings.
    /// A directory-sync error reports that replacement already took place.
    pub fn save(self, profile: &Path, previous: Self) -> Result<(), WriteStateError> {
        SETTINGS.save(profile, &[u8::from(self.resume)], || {
            Ok(Self::load(profile)? == previous)
        })
    }

    pub fn toggle_resume(self) -> Self {
        Self {
            resume: !self.resume,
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
        assert!(!off.resume && !path.exists());
        let on = off.toggle_resume();
        on.save(profile, off).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"P64LCH\x01\x01");
        assert_eq!(Settings::load(profile).unwrap(), on);
        // Another window changed it.
        assert!(on.save(profile, off).is_err());
        for invalid in [&b"P64LCH\x01\x02"[..], b"P64LCH\x02\x01", b"P64LCH\x01"] {
            fs::write(&path, invalid).unwrap();
            assert!(Settings::load(profile).is_err());
            assert!(off.save(profile, on).is_err());
            assert_eq!(fs::read(&path).unwrap(), invalid);
        }
    }
}
