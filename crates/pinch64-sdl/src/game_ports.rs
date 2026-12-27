// SPDX-License-Identifier: GPL-3.0-or-later

use crate::bindings::{SettingsFile, Unusable, game_name};
use pinch64_host::{PortPresence, WriteStateError};
use std::io::{self, Read};
use std::path::Path;

const HEADER_V1: [u8; 7] = *b"P64PRT\x01";
const HEADER_V2: [u8; 7] = *b"P64PRT\x02";
// V3 keeps the V2 layout and adds an explicit Auto Pak code.
const HEADER_V3: [u8; 7] = *b"P64PRT\x03";
// V4 keeps the layout and adds codes for explicit profile Controller Pak cards.
const HEADER_V4: [u8; 7] = *b"P64PRT\x04";
const PAYLOAD_V1_LEN: usize = 36;
const PAYLOAD_WITH_PAKS_LEN: usize = 40;
const INHERIT: u8 = 3;
// Code 5 is reserved.
const CARD_CODES: [u8; 4] = [6, 7, 8, 9];

/// Per-port presence and Pak choices for the next launch of an exact cartridge SHA-256.
/// `None` inherits the profile choice in either array.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct GamePorts {
    pub presence: [Option<PortPresence>; 4],
    /// No Pak (0), Controller Pak (1), or Rumble Pak (2), including Empty ports.
    /// [`GamePorts::AUTO_PAK`] explicitly selects automatic Pak resolution.
    /// [`GamePorts::card_code`] selects a specific profile Controller Pak card.
    pub paks: [Option<u8>; 4],
}

impl GamePorts {
    /// Pak code for an explicit Auto choice in this title's settings.
    pub const AUTO_PAK: u8 = 4;

    /// Pak code for explicitly assigning the zero-based profile card index.
    pub fn card_code(index: usize) -> Option<u8> {
        CARD_CODES.get(index).copied()
    }

    /// Zero-based profile card index for an explicit card assignment.
    pub fn card_index(code: u8) -> Option<usize> {
        CARD_CODES.iter().position(|&card_code| card_code == code)
    }

    pub fn load(profile: &Path, digest: [u8; 32]) -> io::Result<Self> {
        let name = game_name("ports", digest);
        Self::read(&settings(&name, HEADER_V1), profile, digest)
    }

    /// Why [`Self::load`] failed.
    pub fn unusable(profile: &Path, digest: [u8; 32]) -> Unusable {
        settings(&game_name("ports", digest), HEADER_V4).unusable(profile)
    }

    /// Return a title to the profile's choices if its own can't be used, for
    /// this reason. Its file is kept under another name.
    pub fn set_aside(
        profile: &Path,
        digest: [u8; 32],
        reason: Unusable,
    ) -> Result<(), WriteStateError> {
        settings(&game_name("ports", digest), HEADER_V4)
            .set_aside(profile, reason, || Self::load(profile, digest).is_ok())
    }

    /// Replace this title's settings only if they still match the editor's prior
    /// choices. A directory-sync error reports that replacement already took place.
    pub fn save(
        self,
        profile: &Path,
        digest: [u8; 32],
        previous: Self,
    ) -> Result<(), WriteStateError> {
        let name = game_name("ports", digest);
        let (header, payload_len) = if self.paks == [None; 4] {
            (HEADER_V1, PAYLOAD_V1_LEN)
        } else if self
            .paks
            .iter()
            .flatten()
            .any(|code| CARD_CODES.contains(code))
        {
            (HEADER_V4, PAYLOAD_WITH_PAKS_LEN)
        } else if self.paks.contains(&Some(Self::AUTO_PAK)) {
            (HEADER_V3, PAYLOAD_WITH_PAKS_LEN)
        } else {
            (HEADER_V2, PAYLOAD_WITH_PAKS_LEN)
        };
        let settings = settings(&name, header);
        if self.paks.iter().flatten().any(|&code| {
            !matches!(code, 0..=2 | Self::AUTO_PAK) && Self::card_index(code).is_none()
        }) {
            return Err(settings.invalid().into());
        }
        let mut payload = [0; PAYLOAD_WITH_PAKS_LEN];
        payload[..32].copy_from_slice(&digest);
        payload[32..PAYLOAD_V1_LEN].copy_from_slice(&self.presence.map(|choice| match choice {
            Some(PortPresence::Auto) => 0,
            Some(PortPresence::Connected) => 1,
            Some(PortPresence::Empty) => 2,
            None => INHERIT,
        }));
        payload[PAYLOAD_V1_LEN..]
            .copy_from_slice(&self.paks.map(|choice| choice.unwrap_or(INHERIT)));
        settings.save(profile, &payload[..payload_len], || {
            Ok(Self::read(&settings, profile, digest)? == previous)
        })
    }

    fn read(settings: &SettingsFile<'_>, profile: &Path, digest: [u8; 32]) -> io::Result<Self> {
        let Some(mut file) = settings.open(profile)? else {
            return Ok(Self::default());
        };
        let mut header = [0; 7];
        file.read_exact(&mut header)?;
        let payload_len = match header {
            HEADER_V1 => PAYLOAD_V1_LEN,
            HEADER_V2 | HEADER_V3 | HEADER_V4 => PAYLOAD_WITH_PAKS_LEN,
            _ => return Err(settings.invalid()),
        };
        let mut payload = [INHERIT; PAYLOAD_WITH_PAKS_LEN];
        file.read_exact(&mut payload[..payload_len])?;
        if payload[..32] != digest || file.read(&mut [0])? != 0 {
            return Err(settings.invalid());
        }

        let mut choices = Self::default();
        for (choice, &code) in choices
            .presence
            .iter_mut()
            .zip(&payload[32..PAYLOAD_V1_LEN])
        {
            *choice = match code {
                0 => Some(PortPresence::Auto),
                1 => Some(PortPresence::Connected),
                2 => Some(PortPresence::Empty),
                INHERIT => None,
                _ => return Err(settings.invalid()),
            };
        }
        for (choice, &code) in choices.paks.iter_mut().zip(&payload[PAYLOAD_V1_LEN..]) {
            *choice = match code {
                0..=2 => Some(code),
                INHERIT => None,
                Self::AUTO_PAK if matches!(header, HEADER_V3 | HEADER_V4) => Some(code),
                _ if header == HEADER_V4 && Self::card_index(code).is_some() => Some(code),
                _ => return Err(settings.invalid()),
            };
        }
        Ok(choices)
    }
}

fn settings(name: &str, header: [u8; 7]) -> SettingsFile<'_> {
    SettingsFile {
        name,
        kind: "game port",
        header,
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
        let defaults = GamePorts::default();
        assert_eq!(GamePorts::load(profile, DIGEST).unwrap(), defaults);
        assert!(!path.exists());

        let choices = GamePorts {
            presence: [
                Some(PortPresence::Auto),
                Some(PortPresence::Connected),
                Some(PortPresence::Empty),
                None,
            ],
            paks: [None; 4],
        };
        choices.save(profile, DIGEST, defaults).unwrap();
        let mut expected = b"P64PRT\x01".to_vec();
        expected.extend([0xaf; 32]);
        expected.extend([0, 1, 2, 3]);
        assert_eq!(fs::read(&path).unwrap(), expected);
        assert_eq!(GamePorts::load(profile, DIGEST).unwrap(), choices);
        assert_eq!(GamePorts::load(profile, OTHER_DIGEST).unwrap(), defaults);

        let cleared = GamePorts {
            presence: [None, choices.presence[1], choices.presence[2], None],
            paks: [None; 4],
        };
        cleared.save(profile, DIGEST, choices).unwrap();
        assert_eq!(GamePorts::load(profile, DIGEST).unwrap(), cleared);
        assert_eq!(fs::read(&path).unwrap()[39..], [3, 1, 2, 3]);
    }

    #[test]
    fn upgrades_presence_only_records_and_returns_to_v1_when_paks_are_cleared() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join(FILE);
        let mut original = b"P64PRT\x01".to_vec();
        original.extend([0xaf; 32]);
        original.extend([0, 1, 2, 3]);
        fs::write(&path, &original).unwrap();

        let before = GamePorts::load(profile, DIGEST).unwrap();
        assert_eq!(
            before,
            GamePorts {
                presence: [
                    Some(PortPresence::Auto),
                    Some(PortPresence::Connected),
                    Some(PortPresence::Empty),
                    None,
                ],
                paks: [None; 4]
            }
        );
        let with_paks = GamePorts {
            presence: before.presence,
            paks: [None, Some(1), Some(2), Some(0)],
        };
        with_paks.save(profile, DIGEST, before).unwrap();
        let mut expected = b"P64PRT\x02".to_vec();
        expected.extend([0xaf; 32]);
        expected.extend([0, 1, 2, 3]);
        expected.extend([3, 1, 2, 0]);
        assert_eq!(fs::read(&path).unwrap(), expected);
        assert_eq!(GamePorts::load(profile, DIGEST).unwrap(), with_paks);
        assert_eq!(
            GamePorts::load(profile, OTHER_DIGEST).unwrap(),
            GamePorts::default()
        );

        before.save(profile, DIGEST, with_paks).unwrap();
        assert_eq!(fs::read(&path).unwrap(), original);
        assert_eq!(GamePorts::load(profile, DIGEST).unwrap(), before);
    }

    #[test]
    fn round_trips_auto_on_each_port_and_downgrades_when_cleared() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join(FILE);
        let mut before = GamePorts::default();
        let mut choices = GamePorts {
            presence: [
                Some(PortPresence::Auto),
                Some(PortPresence::Connected),
                Some(PortPresence::Empty),
                None,
            ],
            paks: [Some(GamePorts::AUTO_PAK), None, Some(1), Some(2)],
        };
        let mut expected = b"P64PRT\x03".to_vec();
        expected.extend([0xaf; 32]);
        expected.extend([0, 1, 2, 3, 4, 3, 1, 2]);

        for _ in 0..4 {
            choices.save(profile, DIGEST, before).unwrap();
            assert_eq!(fs::read(&path).unwrap(), expected);
            assert_eq!(GamePorts::load(profile, DIGEST).unwrap(), choices);
            before = choices;
            choices.paks.rotate_right(1);
            expected[43..].rotate_right(1);
        }

        let manual = GamePorts {
            paks: [Some(0), None, Some(1), Some(2)],
            ..choices
        };
        manual.save(profile, DIGEST, before).unwrap();
        expected[6] = 2;
        expected[43] = 0;
        assert_eq!(fs::read(&path).unwrap(), expected);
        assert_eq!(GamePorts::load(profile, DIGEST).unwrap(), manual);

        let inherited = GamePorts {
            paks: [None; 4],
            ..manual
        };
        choices.save(profile, DIGEST, manual).unwrap();
        inherited.save(profile, DIGEST, choices).unwrap();
        expected[6] = 1;
        expected.truncate(43);
        assert_eq!(fs::read(&path).unwrap(), expected);
        assert_eq!(GamePorts::load(profile, DIGEST).unwrap(), inherited);
    }

    #[test]
    fn round_trips_explicit_profile_cards_by_index() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join(FILE);
        let defaults = GamePorts::default();
        for (index, code) in [6, 7, 8, 9].into_iter().enumerate() {
            assert_eq!(GamePorts::card_code(index), Some(code));
            assert_eq!(GamePorts::card_index(code), Some(index));
        }
        assert_eq!(GamePorts::card_code(4), None);
        assert_eq!(GamePorts::card_code(usize::MAX), None);
        for code in [0, 1, 2, 3, 4, 5, 10, u8::MAX] {
            assert_eq!(GamePorts::card_index(code), None);
        }

        let choices = GamePorts {
            presence: [
                Some(PortPresence::Auto),
                Some(PortPresence::Connected),
                Some(PortPresence::Empty),
                None,
            ],
            paks: [Some(9), Some(6), Some(7), Some(8)],
        };
        choices.save(profile, DIGEST, defaults).unwrap();
        let mut expected = b"P64PRT\x04".to_vec();
        expected.extend([0xaf; 32]);
        expected.extend([0, 1, 2, 3, 9, 6, 7, 8]);
        assert_eq!(fs::read(&path).unwrap(), expected);
        assert_eq!(GamePorts::load(profile, DIGEST).unwrap(), choices);
        assert_eq!(GamePorts::load(profile, OTHER_DIGEST).unwrap(), defaults);

        let mixed = GamePorts {
            paks: [Some(9), None, Some(GamePorts::AUTO_PAK), Some(9)],
            ..choices
        };
        mixed.save(profile, DIGEST, choices).unwrap();
        expected[43..].copy_from_slice(&[9, 3, 4, 9]);
        assert_eq!(fs::read(&path).unwrap(), expected);
        assert_eq!(GamePorts::load(profile, DIGEST).unwrap(), mixed);
    }

    #[test]
    fn clearing_explicit_profile_cards_emits_the_appropriate_legacy_version() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join(FILE);
        let explicit = GamePorts {
            presence: [None, None, Some(PortPresence::Connected), None],
            paks: [Some(8), Some(GamePorts::AUTO_PAK), Some(1), Some(2)],
        };
        let mut before = GamePorts::default();
        let cases = [
            (3, [None, Some(GamePorts::AUTO_PAK), Some(1), Some(2)]),
            (2, [Some(0), None, Some(1), Some(2)]),
            (1, [None; 4]),
        ];
        for (version, paks) in cases {
            explicit.save(profile, DIGEST, before).unwrap();
            let legacy = GamePorts { paks, ..explicit };
            legacy.save(profile, DIGEST, explicit).unwrap();
            let mut expected = b"P64PRT".to_vec();
            expected.push(version);
            expected.extend([0xaf; 32]);
            expected.extend([3, 3, 1, 3]);
            if version != 1 {
                expected.extend(paks.map(|code| code.unwrap_or(3)));
            }
            assert_eq!(fs::read(&path).unwrap(), expected);
            assert_eq!(GamePorts::load(profile, DIGEST).unwrap(), legacy);
            before = legacy;
        }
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
        version[6] = 5;
        let mut identity = valid.clone();
        identity[7] = 0x03;
        let mut port = valid.clone();
        port[39] = 4;
        let mut trailing = valid.clone();
        trailing.extend([3, 3, 3, 4]);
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
    fn refuses_invalid_v2_through_v4_records() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join(FILE);
        let defaults = GamePorts::default();
        let cases: [(u8, u8, &[u8]); 3] = [
            (2, 3, &[4, 5, 6, 7, 8, 9]),
            (3, 4, &[5, 6, 7, 8, 9]),
            (4, 6, &[5, 10, u8::MAX]),
        ];
        for (version, valid_pak, invalid_paks) in cases {
            let mut valid = b"P64PRT".to_vec();
            valid.push(version);
            valid.extend([0xaf; 32]);
            valid.extend([3, 3, 3, 3, valid_pak, 2, 1, 0]);

            let invalid_pak_records = invalid_paks.iter().map(|&code| {
                let mut pak = valid.clone();
                pak[46] = code;
                pak
            });
            let mut presence = valid.clone();
            presence[42] = 4;
            let mut identity = valid.clone();
            identity[38] = 0x03;
            let mut trailing = valid.clone();
            trailing.push(0);
            let truncated = valid[..46].to_vec();
            for invalid in invalid_pak_records.chain([presence, identity, trailing, truncated]) {
                fs::write(&path, &invalid).unwrap();
                assert!(GamePorts::load(profile, DIGEST).is_err());
                assert!(matches!(
                    defaults.save(profile, DIGEST, defaults),
                    Err(WriteStateError::BeforeReplacement(_))
                ));
                assert_eq!(fs::read(&path).unwrap(), invalid);
            }
        }
    }

    #[test]
    fn refuses_invalid_in_memory_pak_codes() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join(FILE);
        let defaults = GamePorts::default();
        let before = GamePorts {
            paks: [Some(GamePorts::AUTO_PAK), None, None, None],
            ..defaults
        };
        before.save(profile, DIGEST, defaults).unwrap();
        let valid = fs::read(&path).unwrap();
        for code in [3, 5, 10, u8::MAX] {
            let invalid = GamePorts {
                paks: [Some(GamePorts::AUTO_PAK), Some(code), None, None],
                ..before
            };
            assert!(matches!(
                invalid.save(profile, DIGEST, before),
                Err(WriteStateError::BeforeReplacement(error))
                    if error.kind() == io::ErrorKind::InvalidData
            ));
            assert_eq!(fs::read(&path).unwrap(), valid);
        }
    }

    #[test]
    fn serializes_writes_per_title_and_refuses_stale_edits() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join(FILE);
        let defaults = GamePorts::default();
        let changed = GamePorts {
            presence: [None, Some(PortPresence::Empty), None, None],
            paks: [None; 4],
        };
        let stale = GamePorts {
            presence: [Some(PortPresence::Connected), None, None, None],
            paks: [None; 4],
        };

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

    #[test]
    fn presence_and_pak_edits_share_the_same_stale_write_check() {
        let TestProfile(profile) = &TestProfile::new();
        let defaults = GamePorts::default();
        let changed_pak = GamePorts {
            presence: defaults.presence,
            paks: [Some(GamePorts::AUTO_PAK), None, None, None],
        };
        let changed_presence = GamePorts {
            presence: [Some(PortPresence::Empty), None, None, None],
            paks: defaults.paks,
        };

        changed_pak.save(profile, DIGEST, defaults).unwrap();
        assert!(matches!(
            changed_presence.save(profile, DIGEST, defaults),
            Err(WriteStateError::BeforeReplacement(error))
                if error.kind() == io::ErrorKind::AlreadyExists
        ));

        let changed_both = GamePorts {
            presence: changed_presence.presence,
            paks: changed_pak.paks,
        };
        changed_both.save(profile, DIGEST, changed_pak).unwrap();
        assert!(matches!(
            defaults.save(profile, DIGEST, changed_pak),
            Err(WriteStateError::BeforeReplacement(error))
                if error.kind() == io::ErrorKind::AlreadyExists
        ));
        assert_eq!(GamePorts::load(profile, DIGEST).unwrap(), changed_both);
    }

    #[test]
    fn refuses_a_stale_edit_after_the_explicit_card_changes() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join(FILE);
        let defaults = GamePorts::default();
        let original = GamePorts {
            paks: [Some(6), None, None, None],
            ..defaults
        };
        original.save(profile, DIGEST, defaults).unwrap();
        let changed = GamePorts {
            paks: [Some(7), None, None, None],
            ..original
        };
        changed.save(profile, DIGEST, original).unwrap();
        let current = fs::read(&path).unwrap();

        assert!(matches!(
            defaults.save(profile, DIGEST, original),
            Err(WriteStateError::BeforeReplacement(error))
                if error.kind() == io::ErrorKind::AlreadyExists
        ));
        assert_eq!(fs::read(&path).unwrap(), current);
        assert_eq!(GamePorts::load(profile, DIGEST).unwrap(), changed);
    }
}
