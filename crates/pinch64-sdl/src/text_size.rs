// SPDX-License-Identifier: GPL-3.0-or-later

use crate::bindings::SettingsFile;
use pinch64_host::WriteStateError;
use std::{io, path::Path};

const FILE: SettingsFile = SettingsFile {
    name: "text.bin",
    kind: "text size",
    header: *b"P64TXT\x01",
};

const STEPS: [u8; 5] = [100, 125, 150, 175, 200];

/// How large the player's own text is, as a percentage of its normal size.
/// It never changes the game's picture.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TextSize(u8);

impl Default for TextSize {
    fn default() -> Self {
        Self(STEPS[0])
    }
}

impl TextSize {
    pub fn percent(self) -> u8 {
        self.0
    }

    /// The next larger size, and after the largest the normal one again.
    pub fn next(self) -> Self {
        let larger = STEPS.into_iter().find(|&step| step > self.0);
        larger.map_or_else(Self::default, Self)
    }

    /// Load the size, or the normal one without a file.
    pub fn load(profile: &Path) -> io::Result<Self> {
        let mut payload = [Self::default().0];
        FILE.load(profile, &mut payload)?;
        let [percent] = payload;
        if STEPS.contains(&percent) {
            Ok(Self(percent))
        } else {
            Err(FILE.invalid())
        }
    }

    /// Replace the size if it still matches the editor's prior one.
    /// A directory-sync error reports that replacement already took place.
    pub fn save(self, profile: &Path, previous: Self) -> Result<(), WriteStateError> {
        FILE.save(profile, &[self.0], || Ok(Self::load(profile)? == previous))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bindings::TestProfile;
    use std::fs;

    #[test]
    fn text_keeps_its_normal_size_until_the_player_chooses_another() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("text.bin");
        let normal = TextSize::load(profile).unwrap();
        assert_eq!((normal.percent(), path.exists()), (100, false));
        let mut size = normal;
        for percent in [125, 150, 175, 200, 100] {
            let next = size.next();
            assert_eq!(next.percent(), percent);
            next.save(profile, size).unwrap();
            assert_eq!(TextSize::load(profile).unwrap(), next);
            size = next;
        }
        size.next().save(profile, size).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"P64TXT\x01\x7d");
        // Another window changed it.
        assert!(size.next().save(profile, size).is_err());
        for invalid in [&b"P64TXT\x01\x00"[..], b"P64TXT\x02\x64", b"P64TXT\x01"] {
            fs::write(&path, invalid).unwrap();
            assert!(TextSize::load(profile).is_err());
            assert!(size.next().save(profile, size).is_err());
            assert_eq!(fs::read(&path).unwrap(), invalid);
        }
    }
}
