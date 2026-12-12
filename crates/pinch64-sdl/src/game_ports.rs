// SPDX-License-Identifier: GPL-3.0-or-later

use crate::bindings::SettingsFile;
use pinch64_host::{PortPresence, WriteStateError};
use std::io;
use std::path::Path;

const INHERIT: u8 = 3;

/// Per-port presence choices for an exact cartridge SHA-256. `None` inherits
/// the profile choice, while `Some(PortPresence::Auto)` selects automatic presence.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct GamePorts(pub [Option<PortPresence>; 4]);

impl GamePorts {
    pub fn load(profile: &Path, digest: [u8; 32]) -> io::Result<Self> {
        let name = name(digest);
        Self::read(&settings(&name), profile, digest)
    }

    /// Replace this title's settings only if they still match the editor's prior
    /// choices. A directory-sync error reports that replacement already took place.
    pub fn save(
        self,
        profile: &Path,
        digest: [u8; 32],
        previous: Self,
    ) -> Result<(), WriteStateError> {
        let name = name(digest);
        let settings = settings(&name);
        let mut payload = [0; 36];
        payload[..32].copy_from_slice(&digest);
        payload[32..].copy_from_slice(&self.0.map(|choice| match choice {
            Some(PortPresence::Auto) => 0,
            Some(PortPresence::Connected) => 1,
            Some(PortPresence::Empty) => 2,
            None => INHERIT,
        }));
        settings.save(profile, &payload, || {
            Ok(Self::read(&settings, profile, digest)? == previous)
        })
    }

    fn read(settings: &SettingsFile<'_>, profile: &Path, digest: [u8; 32]) -> io::Result<Self> {
        let mut payload = [INHERIT; 36];
        payload[..32].copy_from_slice(&digest);
        settings.load(profile, &mut payload)?;
        let (stored_digest, ports) = payload.split_at(32);
        if stored_digest != digest.as_slice() {
            return Err(settings.invalid());
        }

        let mut choices = Self::default();
        for (choice, &code) in choices.0.iter_mut().zip(ports) {
            *choice = match code {
                0 => Some(PortPresence::Auto),
                1 => Some(PortPresence::Connected),
                2 => Some(PortPresence::Empty),
                INHERIT => None,
                _ => return Err(settings.invalid()),
            };
        }
        Ok(choices)
    }
}

fn name(digest: [u8; 32]) -> String {
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("ports-{hex}.bin")
}

fn settings(name: &str) -> SettingsFile<'_> {
    SettingsFile {
        name,
        kind: "game port",
        header: *b"P64PRT\x01",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bindings::TestProfile;
    use std::fs::{self, File};

    const DIGEST: [u8; 32] = [0xaf; 32];
    const OTHER_DIGEST: [u8; 32] = [0x03; 32];
    const FILE: &str = "ports-afafafafafafafafafafafafafafafafafafafafafafafafafafafafafafafaf.bin";

    #[test]
    fn stores_exact_title_choices_and_distinguishes_auto_from_inherit() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join(FILE);
        let defaults = GamePorts([None; 4]);
        assert_eq!(GamePorts::load(profile, DIGEST).unwrap(), defaults);
        assert!(!path.exists());

        let choices = GamePorts([
            Some(PortPresence::Auto),
            Some(PortPresence::Connected),
            Some(PortPresence::Empty),
            None,
        ]);
        choices.save(profile, DIGEST, defaults).unwrap();
        let mut expected = b"P64PRT\x01".to_vec();
        expected.extend([0xaf; 32]);
        expected.extend([0, 1, 2, 3]);
        assert_eq!(fs::read(&path).unwrap(), expected);
        assert_eq!(GamePorts::load(profile, DIGEST).unwrap(), choices);
        assert_eq!(GamePorts::load(profile, OTHER_DIGEST).unwrap(), defaults);

        let cleared = GamePorts([None, choices.0[1], choices.0[2], None]);
        cleared.save(profile, DIGEST, choices).unwrap();
        assert_eq!(GamePorts::load(profile, DIGEST).unwrap(), cleared);
        assert_eq!(fs::read(&path).unwrap()[39..], [3, 1, 2, 3]);
    }

    #[test]
    fn refuses_unknown_versions_mismatched_identity_and_damaged_records() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join(FILE);
        let defaults = GamePorts::default();
        let mut valid = b"P64PRT\x01".to_vec();
        valid.extend([0xaf; 32]);
        valid.extend([3; 4]);
        let mut magic = valid.clone();
        magic[0] = b'X';
        let mut version = valid.clone();
        version[6] = 2;
        let mut identity = valid.clone();
        identity[7] = 0x03;
        let mut port = valid.clone();
        port[39] = 4;
        let mut trailing = valid.clone();
        trailing.push(0);
        let truncated = valid[..42].to_vec();

        for invalid in [magic, version, identity, port, trailing, truncated] {
            fs::write(&path, &invalid).unwrap();
            assert!(GamePorts::load(profile, DIGEST).is_err());
            assert!(matches!(
                defaults.save(profile, DIGEST, defaults),
                Err(WriteStateError::BeforeReplacement(_))
            ));
            assert_eq!(fs::read(&path).unwrap(), invalid);
        }
    }

    #[test]
    fn serializes_writes_per_title_and_refuses_stale_edits() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join(FILE);
        let defaults = GamePorts::default();
        let changed = GamePorts([None, Some(PortPresence::Empty), None, None]);
        let stale = GamePorts([Some(PortPresence::Connected), None, None, None]);

        let lock = File::create(path.with_extension("lock")).unwrap();
        lock.try_lock().unwrap();
        assert!(matches!(
            changed.save(profile, DIGEST, defaults),
            Err(WriteStateError::BeforeReplacement(error))
                if error.kind() == io::ErrorKind::WouldBlock
        ));
        assert!(!path.exists());
        stale.save(profile, OTHER_DIGEST, defaults).unwrap();
        drop(lock);

        changed.save(profile, DIGEST, defaults).unwrap();
        assert!(matches!(
            stale.save(profile, DIGEST, defaults),
            Err(WriteStateError::BeforeReplacement(error))
                if error.kind() == io::ErrorKind::AlreadyExists
        ));
        assert_eq!(GamePorts::load(profile, DIGEST).unwrap(), changed);
        assert_eq!(GamePorts::load(profile, OTHER_DIGEST).unwrap(), stale);
    }
}
