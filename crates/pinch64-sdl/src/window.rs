// SPDX-License-Identifier: GPL-3.0-or-later

use crate::bindings::SettingsFile;
use pinch64_host::WriteStateError;
use std::{io, path::Path};

const SETTINGS: SettingsFile = SettingsFile {
    name: "window.bin",
    kind: "window",
    header: *b"P64WIN\x01",
};

/// Normal client size in logical pixels. The desktop chooses the bounds and
/// the initial size when the profile has no window preference.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Settings {
    pub width: u16,
    pub height: u16,
    pub maximized: bool,
}

impl Settings {
    pub fn load(profile: &Path) -> io::Result<Option<Self>> {
        let mut bytes = [0; 5];
        if !SETTINGS.load(profile, &mut bytes)? {
            return Ok(None);
        }
        let width = u16::from_le_bytes([bytes[0], bytes[1]]);
        let height = u16::from_le_bytes([bytes[2], bytes[3]]);
        if width == 0 || height == 0 || bytes[4] > 1 {
            return Err(SETTINGS.invalid());
        }
        Ok(Some(Self {
            width,
            height,
            maximized: bytes[4] != 0,
        }))
    }

    pub fn save(self, profile: &Path, previous: Option<Self>) -> Result<(), WriteStateError> {
        if self.width == 0 || self.height == 0 {
            return Err(SETTINGS.invalid().into());
        }
        let [a, b] = self.width.to_le_bytes();
        let [c, d] = self.height.to_le_bytes();
        SETTINGS.save(profile, &[a, b, c, d, u8::from(self.maximized)], || {
            let current = Self::load(profile)?;
            // Rename can replace a read-only file on Unix.
            if current.is_some()
                && profile
                    .join(SETTINGS.name)
                    .metadata()?
                    .permissions()
                    .readonly()
            {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            Ok(current == previous)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bindings::TestProfile;
    use std::fs;

    const NORMAL: Settings = Settings {
        width: 800,
        height: 600,
        maximized: false,
    };

    #[test]
    fn normal_size_and_maximization_are_profile_local_and_stale_writers_lose() {
        let TestProfile(profile) = &TestProfile::new();
        assert_eq!(Settings::load(profile).unwrap(), None);
        NORMAL.save(profile, None).unwrap();
        let max = Settings {
            maximized: true,
            ..NORMAL
        };
        max.save(profile, Some(NORMAL)).unwrap();
        assert!(NORMAL.save(profile, Some(NORMAL)).is_err());
        assert!(NORMAL.save(profile, None).is_err());
        assert_eq!(Settings::load(profile).unwrap(), Some(max));
        assert_eq!(Settings::load(&TestProfile::new().0).unwrap(), None);
        assert_eq!(
            fs::read(profile.join("window.bin")).unwrap(),
            b"P64WIN\x01\x20\x03\x58\x02\x01"
        );
    }

    #[test]
    fn retain_invalid_unknown_or_read_only_records() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("window.bin");
        for bytes in [
            &b"P64WIN\x02\x20\x03\x58\x02\x01"[..],
            b"P64WIN\x01\0\0\x58\x02\x01",
            b"P64WIN\x01\x20\x03\x58\x02\x02",
            b"P64WIN\x01\x20\x03\x58\x02",
            b"P64WIN\x01\x20\x03\x58\x02\x01\0",
        ] {
            fs::write(&path, bytes).unwrap();
            assert!(Settings::load(profile).is_err());
            assert!(NORMAL.save(profile, None).is_err());
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
        fs::write(&path, b"P64WIN\x01\x20\x03\x58\x02\0").unwrap();
        let permissions = path.metadata().unwrap().permissions();
        let mut protected = permissions.clone();
        protected.set_readonly(true);
        fs::set_permissions(&path, protected).unwrap();
        let result = Settings {
            maximized: true,
            ..NORMAL
        }
        .save(profile, Some(NORMAL));
        fs::set_permissions(&path, permissions).unwrap();
        assert!(result.is_err());
        assert_eq!(Settings::load(profile).unwrap(), Some(NORMAL));
    }
}
