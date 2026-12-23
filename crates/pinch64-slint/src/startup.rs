// SPDX-License-Identifier: GPL-3.0-or-later

use std::io;
use std::path::{Path, PathBuf};

use clap::Parser;
use pinch64_player::AddOn;

/// Play a Nintendo 64 game from a local cartridge image, ZIP or 7z file.
#[derive(Parser)]
#[command(name = "pinch64")]
pub struct Options {
    /// Use an isolated data directory.
    #[arg(long, value_name = "DIRECTORY")]
    profile: Option<PathBuf>,

    /// Override bundled artwork with files from a v3.1 runtime directory.
    #[arg(long, value_name = "DIRECTORY")]
    brand_dir: Option<PathBuf>,

    /// Exit when GAME ends, for a launcher: status 0 when it ended cleanly,
    /// 3 when it did not.
    #[arg(long, requires = "game")]
    exit_after_game: bool,

    /// Play GAME in fullscreen. Leaving fullscreen or returning Home works
    /// as usual.
    #[arg(long, requires = "game")]
    fullscreen: bool,

    /// Apply this BPS patch to GAME before it starts. The files stay as
    /// they are, and the patched game has its own cartridge save.
    #[arg(long, value_name = "FILE", requires = "game")]
    patch: Option<PathBuf>,

    /// Play GAME with the GameShark codes in this text file. The game then
    /// keeps its progress apart, starting from a copy of the ordinary saves.
    /// With a patch, the codes are for the patched game.
    #[arg(long, value_name = "FILE", requires = "game")]
    cheats: Option<PathBuf>,

    /// Open a cartridge image, ZIP or 7z file.
    #[arg(value_name = "GAME")]
    game: Option<PathBuf>,
}

pub struct Startup {
    pub profile: PathBuf,
    pub brand: Option<PathBuf>,
    pub game: Option<PathBuf>,
    pub add_on: Option<AddOn>,
    pub exit_after_game: bool,
    pub fullscreen: bool,
}

fn absolute(path: &Path) -> io::Result<PathBuf> {
    if path.as_os_str().is_empty() {
        return Err(io::Error::other("Expected a non-empty path"));
    }
    // The game might be unavailable. Let the player explain that in the
    // window, and do not require the profile to exist before the first save.
    std::path::absolute(path)
}

impl Options {
    pub fn resolve(self) -> io::Result<Startup> {
        self.resolve_with(dirs::data_local_dir)
    }

    fn resolve_with(self, local: impl FnOnce() -> Option<PathBuf>) -> io::Result<Startup> {
        let profile = match self.profile {
            Some(path) => absolute(&path)?,
            None => local()
                .filter(|p| p.is_absolute())
                .ok_or_else(|| io::Error::other("Cannot locate local data. Specify --profile."))?
                .join("Pinch64"),
        };
        // A test player never opens the profile of the real one.
        #[cfg(all(feature = "measure", not(test)))]
        if dirs::data_local_dir().is_some_and(|real| {
            let same = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_owned());
            same(&profile).starts_with(same(&real.join("Pinch64")))
        }) {
            return Err(io::Error::other("This test player needs its own --profile"));
        }
        Ok(Startup {
            profile,
            brand: self.brand_dir.as_deref().map(absolute).transpose()?,
            game: self.game.as_deref().map(absolute).transpose()?,
            add_on: match (&self.patch, &self.cheats) {
                (Some(patch), None) => Some(AddOn::Patch(absolute(patch)?)),
                (patch, Some(cheats)) => Some(AddOn::Cheats {
                    file: absolute(cheats)?,
                    on: None,
                    patch: patch.as_deref().map(absolute).transpose()?,
                }),
                (None, None) => None,
            },
            exit_after_game: self.exit_after_game,
            fullscreen: self.fullscreen,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::error::ErrorKind;

    #[test]
    fn help_and_bad_arguments_do_not_require_a_display() {
        let help = Options::try_parse_from(["pinch64", "--help"])
            .err()
            .unwrap();
        assert_eq!(help.kind(), ErrorKind::DisplayHelp);
        for token in [
            "--profile",
            "--brand-dir",
            "--exit-after-game",
            "--fullscreen",
            "--patch",
            "--cheats",
            "[GAME]",
        ] {
            assert!(help.to_string().contains(token));
        }
        for args in [
            ["pinch64", "one", "two"],
            ["pinch64", "--profile", ""],
            ["pinch64", "--unknown", "option"],
            // A launcher names the game it waits for.
            ["pinch64", "--exit-after-game", "--brand-dir=b"],
            ["pinch64", "--fullscreen", "--profile=p"],
            ["pinch64", "--patch=x.bps", "--profile=p"],
            ["pinch64", "--cheats=x.txt", "--profile=p"],
        ] {
            assert!(Options::try_parse_from(args).is_err());
        }
    }

    #[test]
    fn explicit_profile_never_consults_the_default_or_requires_existing_files() {
        let paths = Options::try_parse_from([
            "pinch64",
            "--profile",
            "new player",
            "--brand-dir",
            "brand",
            "--patch",
            "new.bps",
            "game.zip",
        ])
        .unwrap()
        .resolve_with(|| panic!("consulted default location"))
        .unwrap();
        let here = std::env::current_dir().unwrap();
        assert_eq!(paths.profile, here.join("new player"));
        assert_eq!(paths.brand, Some(here.join("brand")));
        assert_eq!(paths.game, Some(here.join("game.zip")));
        assert_eq!(paths.add_on, Some(AddOn::Patch(here.join("new.bps"))));
        for (patch, args) in [
            (None, &["pinch64", "--cheats=c.txt", "game.zip"][..]),
            (
                Some("p.bps"),
                &["pinch64", "--cheats=c.txt", "--patch=p.bps", "game.zip"],
            ),
        ] {
            let paths = Options::try_parse_from(args)
                .unwrap()
                .resolve_with(|| Some(std::env::temp_dir()))
                .unwrap();
            assert_eq!(
                paths.add_on,
                Some(AddOn::Cheats {
                    file: here.join("c.txt"),
                    on: None,
                    patch: patch.map(|patch| here.join(patch)),
                })
            );
        }
    }

    #[test]
    fn profile_uses_the_existing_case_and_one_component() {
        let root = std::env::temp_dir();
        let args = || Options::try_parse_from(["pinch64"]).unwrap();
        let paths = args().resolve_with(|| Some(root.clone())).unwrap();
        assert_eq!(paths.profile, root.join("Pinch64"));
        assert!(args().resolve_with(|| None).is_err());
        assert!(args().resolve_with(|| Some("relative".into())).is_err());
    }
}
