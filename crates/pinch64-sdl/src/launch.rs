// SPDX-License-Identifier: GPL-3.0-or-later

use crate::bindings::{SettingsFile, Unusable, game_name};
use pinch64_host::WriteStateError;
use std::{io, path::Path};

const SETTINGS: SettingsFile = SettingsFile {
    name: "launch.bin",
    kind: "launch",
    header: *b"P64LCH\x01",
};

/// One game's own choice: its digest and the choice.
const GAME_HEADER: [u8; 7] = *b"P64LCG\x01";

fn game_file(name: &str) -> SettingsFile<'_> {
    SettingsFile {
        name,
        kind: "game launch",
        header: GAME_HEADER,
    }
}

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

/// Where one game starts when it opens.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum GameStart {
    /// As [`Settings::resume`] says for every game.
    #[default]
    LikeOthers,
    /// Where the game ended last.
    LeftOff,
    Beginning,
}

impl GameStart {
    /// Whether the game goes on from where it ended last.
    pub fn resumes(self, shared: Settings) -> bool {
        match self {
            Self::LikeOthers => shared.resume,
            Self::LeftOff => true,
            Self::Beginning => false,
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::LikeOthers => Self::LeftOff,
            Self::LeftOff => Self::Beginning,
            Self::Beginning => Self::LikeOthers,
        }
    }

    /// The choice for the game with this SHA-256.
    pub fn load(profile: &Path, digest: [u8; 32]) -> io::Result<Self> {
        let name = game_name("launch", digest);
        let file = game_file(&name);
        let mut payload = [0; 33];
        if !file.load(profile, &mut payload)? {
            return Ok(Self::default());
        }
        match payload.strip_prefix(&digest) {
            Some([0]) => Ok(Self::LikeOthers),
            Some([1]) => Ok(Self::LeftOff),
            Some([2]) => Ok(Self::Beginning),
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
        payload.push(match self {
            Self::LikeOthers => 0,
            Self::LeftOff => 1,
            Self::Beginning => 2,
        });
        game_file(&game_name("launch", digest)).save(profile, &payload, || {
            Ok(Self::load(profile, digest)? == previous)
        })
    }

    /// Why [`Self::load`] failed.
    pub fn unusable(profile: &Path, digest: [u8; 32]) -> Unusable {
        game_file(&game_name("launch", digest)).unusable(profile)
    }

    /// Return a game to the shared choice if its own can't be used, for this
    /// reason. Its file is kept under another name.
    pub fn set_aside(
        profile: &Path,
        digest: [u8; 32],
        reason: Unusable,
    ) -> Result<(), WriteStateError> {
        game_file(&game_name("launch", digest))
            .set_aside(profile, reason, || Self::load(profile, digest).is_ok())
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

    #[test]
    fn a_game_keeps_its_own_start_whatever_the_shared_choice_is() {
        let TestProfile(profile) = &TestProfile::new();
        let (game, other) = ([0xaf; 32], [1; 32]);
        let path = profile.join(format!("launch-{}.bin", "af".repeat(32)));
        let off = Settings::default();
        let on = off.toggle_resume();
        let like = GameStart::load(profile, game).unwrap();
        assert_eq!(like, GameStart::LikeOthers);
        assert!(!like.resumes(off) && like.resumes(on) && !path.exists());

        let left_off = like.next();
        left_off.save(profile, game, like).unwrap();
        let stored = [&b"P64LCG\x01"[..], &game, &[1]].concat();
        assert_eq!(fs::read(&path).unwrap(), stored);
        on.save(profile, off).unwrap();
        assert_eq!(GameStart::load(profile, game).unwrap(), left_off);
        assert!(left_off.resumes(off) && left_off.resumes(on));
        assert_eq!(GameStart::load(profile, other).unwrap(), like);

        let beginning = left_off.next();
        beginning.save(profile, game, left_off).unwrap();
        assert_eq!(GameStart::load(profile, game).unwrap(), beginning);
        assert!(!beginning.resumes(off) && !beginning.resumes(on));
        // Another window changed it.
        assert!(like.save(profile, game, left_off).is_err());
        assert_eq!(beginning.next(), like);
        like.save(profile, game, beginning).unwrap();
        assert_eq!(GameStart::load(profile, game).unwrap(), like);

        let newer = [&b"P64LCG\x02"[..], &game, &[1]].concat();
        let foreign = [&b"P64LCG\x01"[..], &other, &[1]].concat();
        let unknown = [&b"P64LCG\x01"[..], &game, &[3]].concat();
        for (bytes, reason) in [
            (&newer, Unusable::Newer),
            (&foreign, Unusable::Damaged),
            (&unknown, Unusable::Damaged),
        ] {
            fs::write(&path, bytes).unwrap();
            assert!(GameStart::load(profile, game).is_err());
            assert!(left_off.save(profile, game, like).is_err());
            assert_eq!(GameStart::unusable(profile, game), reason);
            assert_eq!(&fs::read(&path).unwrap(), bytes);
            GameStart::set_aside(profile, game, reason).unwrap();
            assert_eq!(GameStart::load(profile, game).unwrap(), like);
            // A usable one stays where it is.
            left_off.save(profile, game, like).unwrap();
            assert!(GameStart::set_aside(profile, game, reason).is_err());
            assert_eq!(GameStart::load(profile, game).unwrap(), left_off);
            like.save(profile, game, left_off).unwrap();
        }
        assert_eq!(fs::read(path.with_extension("unusable")).unwrap(), newer);
    }
}
