// SPDX-License-Identifier: GPL-3.0-or-later

use crate::bindings::{SettingsFile, Unusable, game_name};
use pinch64_host::WriteStateError;
use std::{io, path::Path};

/// Whether one game shows more of its 3D scenes at both sides, as
/// [`pinch64_host::cartridge::CartridgeSession::set_wider_view`] does. It
/// changes what some games draw for the worse, so no choice covers every game.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct WiderView(pub bool);

impl WiderView {
    #[must_use]
    pub fn toggle(self) -> Self {
        Self(!self.0)
    }

    /// The choice for the game with this SHA-256.
    pub fn load(profile: &Path, digest: [u8; 32]) -> io::Result<Self> {
        let name = game_name("wider-view", digest);
        let file = game_file(&name);
        let mut payload = [0; 33];
        if !file.load(profile, &mut payload)? {
            return Ok(Self::default());
        }
        match payload.strip_prefix(&digest) {
            Some([0]) => Ok(Self(false)),
            Some([1]) => Ok(Self(true)),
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
        payload.push(u8::from(self.0));
        game_file(&game_name("wider-view", digest)).save(profile, &payload, || {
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
        header: *b"P64WID\x01",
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
        assert_eq!(off, WiderView(false));
        assert!(!path.exists());

        let on = off.toggle();
        on.save(profile, game, off).unwrap();
        let bytes = [&b"P64WID\x01"[..], &game, &[1]].concat();
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(WiderView::load(profile, game).unwrap(), WiderView(true));
        assert_eq!(WiderView::load(profile, other).unwrap(), off);
        // Another window changed it.
        assert!(on.save(profile, game, off).is_err());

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
            ([&b"P64WID\x02"[..], &game, &[1]].concat(), Unusable::Newer),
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
