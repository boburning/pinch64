// SPDX-License-Identifier: GPL-3.0-or-later

use crate::bindings::SettingsFile;
use pinch64_host::WriteStateError;
use std::{io, path::Path};

const FILE: SettingsFile = SettingsFile {
    name: "appearance.bin",
    kind: "window appearance",
    header: *b"P64THM\x01",
};

/// The preferred appearance of this profile's own windows. System contrast
/// overrides what is drawn without changing the saved choice.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Appearance {
    #[default]
    System,
    TrueBlack,
}

impl Appearance {
    pub fn next(self) -> Self {
        match self {
            Self::System => Self::TrueBlack,
            Self::TrueBlack => Self::System,
        }
    }

    pub fn load(profile: &Path) -> io::Result<Self> {
        let mut payload = [0];
        FILE.load(profile, &mut payload)?;
        match payload {
            [0] => Ok(Self::System),
            [1] => Ok(Self::TrueBlack),
            _ => Err(FILE.invalid()),
        }
    }

    /// Leave a newer or unreadable choice alone, including after another
    /// window changed the same profile.
    pub fn save(self, profile: &Path, previous: Self) -> Result<(), WriteStateError> {
        let byte = match self {
            Self::System => 0,
            Self::TrueBlack => 1,
        };
        FILE.save(profile, &[byte], || Ok(Self::load(profile)? == previous))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bindings::TestProfile;
    use std::fs;

    #[test]
    fn appearance_round_trips_without_overwriting_another_choice() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("appearance.bin");
        let system = Appearance::load(profile).unwrap();
        assert_eq!(system, Appearance::System);
        assert!(!path.exists());
        let black = system.next();
        assert_eq!(black, Appearance::TrueBlack);
        black.save(profile, system).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"P64THM\x01\x01");
        assert_eq!(Appearance::load(profile).unwrap(), black);
        assert!(system.save(profile, system).is_err());
        assert_eq!(Appearance::load(profile).unwrap(), black);
        black.next().save(profile, black).unwrap();
        assert_eq!(Appearance::load(profile).unwrap(), system);
        for bytes in [
            &b"P64THM\x02\x01"[..],
            b"P64THM\x01\x02",
            b"P64THM\x01",
            b"P64THM\x01\x00!",
        ] {
            fs::write(&path, bytes).unwrap();
            assert!(Appearance::load(profile).is_err());
            assert!(black.save(profile, system).is_err());
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
    }
}
