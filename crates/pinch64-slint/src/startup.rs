// SPDX-License-Identifier: GPL-3.0-or-later

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::{fs, io};

use clap::Parser;
use pinch64_player::{AddOn, PORTABLE_PROFILE};

/// Play a Nintendo 64 game from a local cartridge image, ZIP or 7z file.
#[derive(Parser)]
#[command(name = "pinch64")]
pub struct Options {
    /// Use an isolated data directory.
    #[arg(long, value_name = "DIRECTORY")]
    profile: Option<PathBuf>,

    /// Use the folder Pinch64-profile beside the application, wherever it
    /// is. A file named pinch64-portable.txt there does the same for every
    /// start. An explicit --profile comes first.
    #[arg(long)]
    portable: bool,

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

/// This file beside the application selects the profile beside it.
const PORTABLE: &str = "pinch64-portable.txt";

pub struct Startup {
    pub profile: PathBuf,
    /// The profile is the one beside the application.
    pub portable: bool,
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

/// The AppImage that this program is in.
fn image(program: &Path, var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let var = |name| var(name).map(PathBuf::from).filter(|p| p.is_absolute());
    let (image, mount) = (var("APPIMAGE")?, var("APPDIR")?);
    // Another AppImage that started this program leaves its own variables.
    // Only those of the image that has the program in it count.
    program
        .starts_with(fs::canonicalize(&mount).unwrap_or(mount))
        .then_some(image)
}

/// The file that starts this application again.
#[cfg(target_os = "linux")]
pub fn application() -> Option<PathBuf> {
    let program = std::env::current_exe().ok()?;
    let file = image(&program, |name| std::env::var_os(name)).unwrap_or(program);
    // A program replaced while it runs has another name here.
    file.is_file().then_some(file)
}

/// The file that starts this application again.
#[cfg(windows)]
pub fn application() -> Option<PathBuf> {
    std::env::current_exe().ok()
}

/// The folder that the player keeps the application in: where the AppImage
/// is, the top of an extracted Linux archive, or else the program's folder.
fn package(program: &Path, var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    if let Some(image) = image(program, var) {
        return image.parent().map(Path::to_owned);
    }
    let folder = program.parent()?;
    let top = folder
        .parent()
        .filter(|top| folder.ends_with("bin") && top.join("MANIFEST.json").is_file());
    Some(top.unwrap_or(folder).to_owned())
}

/// Whether files can be made in this profile, which need not exist yet.
pub fn writable(profile: &Path) -> bool {
    for folder in profile.ancestors() {
        match fs::metadata(folder) {
            Ok(it) if !it.is_dir() => return false,
            Ok(_) if folder == profile => return tempfile::tempfile_in(folder).is_ok(),
            Ok(_) => return tempfile::tempdir_in(folder).is_ok(),
            // A link to a place that is not there now.
            Err(_) if fs::symlink_metadata(folder).is_ok() => return false,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return false,
        }
    }
    false
}

impl Options {
    pub fn resolve(self) -> io::Result<Startup> {
        let package = || {
            package(&std::env::current_exe().ok()?, |name| {
                std::env::var_os(name)
            })
        };
        self.resolve_with(dirs::data_local_dir, package)
    }

    fn resolve_with(
        self,
        local: impl FnOnce() -> Option<PathBuf>,
        package: impl FnOnce() -> Option<PathBuf>,
    ) -> io::Result<Startup> {
        let beside = if self.profile.is_some() {
            None
        } else {
            let folder = package();
            if self.portable && folder.is_none() {
                let error = "Cannot locate the application's folder. Specify --profile.";
                return Err(io::Error::other(error));
            }
            // If this can't be told, using another profile would be a guess.
            let marked = |folder: &PathBuf| {
                let marker = folder.join(PORTABLE);
                let error = |error| {
                    let marker = marker.display();
                    io::Error::other(format!(
                        "Cannot check {marker}: {error}. Remove it or specify --profile."
                    ))
                };
                marker.try_exists().map_err(error)
            };
            let chosen = self.portable || folder.as_ref().map_or(Ok(false), marked)?;
            folder.filter(|_| chosen)
        };
        let portable = beside.is_some();
        let profile = match (self.profile, beside) {
            (Some(path), _) => absolute(&path)?,
            (None, Some(folder)) => folder.join(PORTABLE_PROFILE),
            (None, None) => local()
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
            portable,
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
            "--portable",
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
            "--portable",
            "--brand-dir",
            "brand",
            "--patch",
            "new.bps",
            "game.zip",
        ])
        .unwrap()
        .resolve_with(
            || panic!("consulted default location"),
            || panic!("consulted the application's folder"),
        )
        .unwrap();
        let here = std::env::current_dir().unwrap();
        assert_eq!(paths.profile, here.join("new player"));
        assert!(!paths.portable);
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
                .resolve_with(|| Some(std::env::temp_dir()), || None)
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

    // On Windows dirs 7 sends preferences to Roaming. Saves and settings
    // share the existing Local profile. Resolve the path without opening it.
    #[cfg(windows)]
    #[test]
    fn the_default_profile_stays_in_local_app_data() {
        let local = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap());
        let start = Options::try_parse_from(["pinch64"])
            .unwrap()
            .resolve()
            .unwrap();
        assert!(!start.portable);
        assert_eq!(start.profile, local.join("Pinch64"));
    }

    #[test]
    fn profile_uses_the_existing_case_and_one_component() {
        let root = std::env::temp_dir();
        let args = || Options::try_parse_from(["pinch64"]).unwrap();
        let paths = args().resolve_with(|| Some(root.clone()), || None).unwrap();
        assert_eq!(paths.profile, root.join("Pinch64"));
        assert!(!paths.portable);
        assert!(args().resolve_with(|| None, || None).is_err());
        let relative = || Some("relative".into());
        assert!(args().resolve_with(relative, || None).is_err());
    }

    #[test]
    fn a_file_beside_the_application_or_an_option_selects_the_profile_there() {
        let folder = tempfile::tempdir().unwrap();
        let app = folder.path().join("My games \u{e9}");
        fs::create_dir(&app).unwrap();
        let resolve = |args: &[&str], app: Option<PathBuf>| {
            let args = ["pinch64"].iter().chain(args);
            let options = Options::try_parse_from(args).unwrap();
            options.resolve_with(|| Some(folder.path().join("data")), || app)
        };
        let beside = app.join("Pinch64-profile");
        let start = resolve(&[], Some(app.clone())).unwrap();
        assert_eq!(start.profile, folder.path().join("data/Pinch64"));
        assert!(!start.portable);
        let start = resolve(&["--portable"], Some(app.clone())).unwrap();
        assert_eq!(start.profile, beside);
        assert!(start.portable);
        // It holds for one start and writes nothing.
        assert_eq!(fs::read_dir(&app).unwrap().count(), 0);
        assert!(resolve(&["--portable"], None).is_err());

        fs::write(app.join("pinch64-portable.txt"), "").unwrap();
        let start = resolve(&[], Some(app.clone())).unwrap();
        assert!(start.profile == beside && start.portable);
        let start = resolve(&["--profile", "/own"], Some(app.clone())).unwrap();
        assert_eq!(start.profile, std::path::absolute("/own").unwrap());
        assert!(!start.portable);
        #[cfg(unix)]
        {
            let odd = folder.path().join("odd");
            fs::create_dir(&odd).unwrap();
            let marker = odd.join("pinch64-portable.txt");
            std::os::unix::fs::symlink(&marker, &marker).unwrap();
            let error = resolve(&[], Some(odd)).err().unwrap().to_string();
            assert!(error.contains("pinch64-portable.txt"));
        }
        // A second copy of the application is on its own.
        let other = resolve(&[], Some(folder.path().join("other"))).unwrap();
        assert!(!other.portable);
    }

    #[test]
    fn the_applications_folder_is_the_one_the_player_sees() {
        let folder = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(folder.path()).unwrap();
        let bin = root.join("bin");
        fs::create_dir(&bin).unwrap();
        let program = bin.join("pinch64");
        assert_eq!(package(&program, |_| None), Some(bin.clone()));
        fs::write(root.join("MANIFEST.json"), "{}").unwrap();
        assert_eq!(package(&program, |_| None), Some(root.clone()));

        let image = root.join("elsewhere/Pinch64.AppImage");
        let set = |mount: PathBuf| {
            let image = image.clone();
            move |name: &str| match name {
                "APPIMAGE" => Some(image.clone().into_os_string()),
                "APPDIR" => Some(mount.clone().into_os_string()),
                _ => None,
            }
        };
        assert_eq!(
            package(&program, set(root.clone())),
            Some(root.join("elsewhere"))
        );
        // A launcher that is an AppImage itself.
        let launcher = root.join("launcher");
        assert_eq!(package(&program, set(launcher)), Some(root));
    }

    #[test]
    fn a_profile_that_cannot_be_written_is_noticed_before_it_is_made() {
        let folder = tempfile::tempdir().unwrap();
        let profile = folder.path().join("new/Pinch64-profile");
        assert!(writable(&profile));
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 0);
        fs::write(folder.path().join("new"), "a file").unwrap();
        assert!(!writable(&profile));
        assert!(!writable(&folder.path().join("new")));
        let made = folder.path().join("made");
        fs::create_dir(&made).unwrap();
        assert!(writable(&made));
        assert_eq!(fs::read_dir(&made).unwrap().count(), 0);
        #[cfg(unix)]
        {
            let link = folder.path().join("link");
            std::os::unix::fs::symlink(folder.path().join("unplugged"), &link).unwrap();
            assert!(!writable(&link));
        }
        // Folders in which nobody can make anything, not even root.
        #[cfg(target_os = "linux")]
        for folder in ["/proc", "/proc/Pinch64-profile"] {
            assert!(!writable(Path::new(folder)));
        }
    }
}
