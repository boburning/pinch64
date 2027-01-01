// SPDX-License-Identifier: GPL-3.0-or-later

use crate::bindings::{SettingsFile, Unusable, game_name};
use pinch64_host::WriteStateError;
use std::{
    io::{self, Read},
    path::Path,
};

/// Whether one game shows more of its 3D scenes at both sides, as
/// [`pinch64_host::cartridge::CartridgeSession::set_wider_view`] does. It
/// changes what some games draw for the worse, so no choice covers every game.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct WiderView {
    /// Draw more of the scene at the sides.
    pub enabled: bool,
    /// Remember the preference even while the wider view is turned off.
    pub flat_shape: bool,
}

impl WiderView {
    #[must_use]
    pub fn toggle(self) -> Self {
        Self {
            enabled: !self.enabled,
            ..self
        }
    }

    /// The choice for the game with this SHA-256.
    pub fn load(profile: &Path, digest: [u8; 32]) -> io::Result<Self> {
        let name = game_name("wider-view", digest);
        let file = game_file(&name);
        let Some(input) = file.open(profile)? else {
            return Ok(Self::default());
        };
        // Bound the read and reject trailing data. Version 1 had only
        // the wider switch. A damaged v1 must never enable the new choice.
        let mut bytes = Vec::new();
        input.take(42).read_to_end(&mut bytes)?;
        let Some(payload) = bytes.get(7..).and_then(|p| p.strip_prefix(&digest)) else {
            return Err(file.invalid());
        };
        match (&bytes[..7], payload) {
            (b"P64WID\x01", [enabled @ 0..=1]) => Ok(Self {
                enabled: *enabled == 1,
                flat_shape: false,
            }),
            (b"P64WID\x02", [enabled @ 0..=1, flat @ 0..=1]) => Ok(Self {
                enabled: *enabled == 1,
                flat_shape: *flat == 1,
            }),
            _ => Err(file.invalid()),
        }
    }

    /// Replace the choice if it still matches the editor's prior one.
    pub fn save(
        self,
        profile: &Path,
        digest: [u8; 32],
        previous: Self,
    ) -> Result<(), WriteStateError> {
        let mut payload = digest.to_vec();
        payload.push(u8::from(self.enabled));
        let name = game_name("wider-view", digest);
        let mut file = game_file(&name);
        if self.flat_shape {
            payload.push(1);
        } else {
            // Keep writing the old record when the new option is off.
            file.header = *b"P64WID\x01";
        }
        file.save(profile, &payload, || {
            Ok(Self::load(profile, digest)? == previous)
        })
    }

    /// Why [`Self::load`] failed.
    pub fn unusable(profile: &Path, digest: [u8; 32]) -> Unusable {
        game_file(&game_name("wider-view", digest)).unusable(profile)
    }

    /// Turn it off for a game whose file can't be used, for this reason. The
    /// file is kept under another name.
    pub fn set_aside(
        profile: &Path,
        digest: [u8; 32],
        reason: Unusable,
    ) -> Result<(), WriteStateError> {
        game_file(&game_name("wider-view", digest))
            .set_aside(profile, reason, || Self::load(profile, digest).is_ok())
    }
}

fn game_file(name: &str) -> SettingsFile<'_> {
    SettingsFile {
        name,
        kind: "wider view",
        header: *b"P64WID\x02",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bindings::TestProfile;
    use std::fs;

    #[test]
    fn each_game_keeps_its_own_choice_and_starts_without_a_wider_view() {
        let TestProfile(profile) = &TestProfile::new();
        let (game, other) = ([0xaf; 32], [0x03; 32]);
        let path = profile.join(format!("wider-view-{}.bin", "af".repeat(32)));
        let off = WiderView::load(profile, game).unwrap();
        assert_eq!(off, WiderView::default());
        assert!(!path.exists());

        let on = off.toggle();
        on.save(profile, game, off).unwrap();
        let bytes = [&b"P64WID\x01"[..], &game, &[1]].concat();
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(WiderView::load(profile, game).unwrap(), on);
        assert_eq!(WiderView::load(profile, other).unwrap(), off);
        // Another window changed it.
        assert!(on.save(profile, game, off).is_err());

        let both = WiderView {
            enabled: true,
            flat_shape: true,
        };
        both.save(profile, game, on).unwrap();
        assert_eq!(
            fs::read(&path).unwrap(),
            [&b"P64WID\x02"[..], &game, &[1, 1]].concat()
        );
        assert_eq!(WiderView::load(profile, game).unwrap(), both);
        assert_eq!(WiderView::load(profile, other).unwrap(), off);
        assert!(off.save(profile, game, on).is_err());
        on.save(profile, game, both).unwrap();
        assert_eq!(fs::read(&path).unwrap(), bytes);
        on.toggle().save(profile, game, on).unwrap();
        assert_eq!(WiderView::load(profile, game).unwrap(), off);

        for (bytes, reason) in [
            (
                [&b"P64WID\x01"[..], &game, &[2]].concat(),
                Unusable::Damaged,
            ),
            (
                [&b"P64WID\x01"[..], &other, &[1]].concat(),
                Unusable::Damaged,
            ),
            (
                [&b"P64WID\x02"[..], &game, &[1]].concat(),
                Unusable::Damaged,
            ),
            (
                [&b"P64WID\x02"[..], &game, &[1, 2]].concat(),
                Unusable::Damaged,
            ),
            ([&b"P64WID\x03"[..], &game, &[1]].concat(), Unusable::Newer),
        ] {
            fs::write(&path, &bytes).unwrap();
            assert!(WiderView::load(profile, game).is_err());
            assert_eq!(WiderView::unusable(profile, game), reason);
            WiderView::set_aside(profile, game, reason).unwrap();
            assert_eq!(WiderView::load(profile, game).unwrap(), off);
            assert!(!path.exists());
        }
    }
}
