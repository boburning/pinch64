// SPDX-License-Identifier: GPL-3.0-or-later

//! The folder of a portable profile can move, and what is in it moves along.
//! Such a profile names a file in that folder by its path from there. All
//! other paths are absolute.

use pinch64_host::native_path::{decode, encode};
use std::{
    fs,
    path::{Component, Path, PathBuf},
};

/// A profile with this name moves together with the folder it is in.
pub const PORTABLE_PROFILE: &str = "Pinch64-profile";

fn portable_root(profile: &Path) -> Option<&Path> {
    profile
        .parent()
        .filter(|_| profile.file_name() == Some(PORTABLE_PROFILE.as_ref()))
}

/// The path from `root` to a file below it, or to `root` itself.
fn below<'a>(path: &'a Path, root: &Path) -> Option<&'a Path> {
    let rest = path.strip_prefix(root).ok()?;
    let inside = rest
        .components()
        .all(|part| matches!(part, Component::Normal(_)));
    inside.then_some(if rest.as_os_str().is_empty() {
        Path::new(".")
    } else {
        rest
    })
}

/// The path that a profile keeps a file under. A portable profile's folder
/// can have several names, such as one through a link. Under each of them the
/// file is below that folder. This asks the file system only about folders
/// with the same name, as another can be on a drive that does not answer.
pub fn settle(profile: &Path, path: &Path) -> PathBuf {
    let Some(root) = portable_root(profile) else {
        return path.to_owned();
    };
    if below(path, root).is_some() {
        return path.to_owned();
    }
    let name = |path: &Path| Some(path.file_name()?.to_string_lossy().to_lowercase());
    let root_name = name(root);
    path.ancestors()
        .filter(|folder| root_name.is_some() && name(folder) == root_name)
        .filter(|folder| {
            matches!((fs::canonicalize(folder), fs::canonicalize(root)), (Ok(a), Ok(b)) if a == b)
        })
        .find_map(|folder| below(path, folder))
        .map_or_else(|| path.to_owned(), |rest| join(root, rest))
}

fn join(root: &Path, rest: &Path) -> PathBuf {
    if rest == Path::new(".") {
        root.to_owned()
    } else {
        root.join(rest)
    }
}

/// Encode a path for this profile. None as for `encode`.
pub fn encode_in(profile: &Path, path: &Path) -> Option<Vec<u8>> {
    let inside = portable_root(profile).and_then(|root| below(path, root));
    encode(inside.unwrap_or(path))
}

/// The path that `encode_in` wrote, where the profile is now. A renamed
/// profile still finds the files beside it.
pub fn decode_in(profile: &Path, units: &[u8]) -> PathBuf {
    let path = decode(units);
    match profile.parent() {
        Some(root) if !path.has_root() => join(root, &path),
        _ => path,
    }
}

/// Get a portable profile ready to move. One that was copied from another
/// place still has the full paths of files that move with it now. What can't
/// be written stays as it is, and its files are found until the next move.
pub fn adopt(profile: &Path) {
    if portable_root(profile).is_some() {
        let _ = crate::recent::Recent::adopt(profile);
        let _ = crate::library::adopt(profile);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bindings::TestProfile;
    use pinch64_host::native_path::PLATFORM;

    fn units(profile: &Path, path: &Path) -> Vec<u8> {
        encode_in(profile, &settle(profile, path)).unwrap()[2..].to_vec()
    }

    #[test]
    fn a_portable_profile_finds_what_moved_with_its_folder() {
        let TestProfile(folder) = &TestProfile::new();
        let old = folder.join("My games \u{e9}");
        let new = folder.join("moved");
        let profile = old.join(PORTABLE_PROFILE);
        for (path, kept, moved) in [
            (
                old.join("roms/a b.z64"),
                "roms/a b.z64",
                new.join("roms/a b.z64"),
            ),
            (old.clone(), ".", new.clone()),
        ] {
            let units = units(&profile, &path);
            assert_eq!(decode(&units), Path::new(kept));
            // The second one has been renamed.
            for profile in [PORTABLE_PROFILE, "mine"] {
                let found = decode_in(&new.join(profile), &units);
                assert_eq!(found.as_os_str(), moved.as_os_str());
            }
        }
        // These stay where they are, also a neighbour that shares the start
        // of its name.
        for path in [
            folder.join("a.z64"),
            folder.join("My games \u{e9}2/a.z64"),
            old.join("../a.z64"),
        ] {
            assert_eq!(decode(&units(&profile, &path)), path);
        }
        // An ordinary profile keeps the whole path.
        let path = old.join("a.z64");
        assert_eq!(decode(&units(&old.join("Pinch64"), &path)), path);
    }

    #[test]
    fn an_adopted_profile_moves_with_its_new_folder() {
        use crate::{
            library::{load_folder, save_folder},
            recent::{Played, Recent},
        };
        let TestProfile(folder) = &TestProfile::new();
        let (app, moved) = (folder.join("app"), folder.join("moved"));
        let ordinary = folder.join("Pinch64");
        let game = |path: PathBuf| Played {
            member: None,
            transfers: Default::default(),
            path,
            digest: None,
            patched: None,
            add_on: None,
        };
        let outside = folder.join("b.z64");
        Recent::add(&ordinary, &game(app.join("a.z64"))).unwrap();
        Recent::add(&ordinary, &game(outside.clone())).unwrap();
        save_folder(&ordinary, &app.join("roms"), None).unwrap();
        let files = ["recent.bin", "library-folder.bin"];
        let read = |profile: &Path| files.map(|file| fs::read(profile.join(file)).unwrap());
        let before = read(&ordinary);
        adopt(&ordinary);
        assert_eq!(read(&ordinary), before);

        let profile = app.join(PORTABLE_PROFILE);
        fs::create_dir_all(&profile).unwrap();
        adopt(&profile);
        assert_eq!(fs::read_dir(&profile).unwrap().count(), 0);
        for file in files {
            fs::copy(ordinary.join(file), profile.join(file)).unwrap();
        }
        adopt(&profile);
        fs::rename(&app, &moved).unwrap();
        let profile = moved.join(PORTABLE_PROFILE);
        let recent = Recent::load(&profile).unwrap();
        assert_eq!(recent.games(), [game(outside), game(moved.join("a.z64"))]);
        let roms = load_folder(&profile).unwrap();
        assert_eq!(roms, Some(moved.join("roms")));

        // A list from another system waits for its return.
        let foreign = [&b"P64RCT\x06"[..], &[1 - PLATFORM, 0]].concat();
        fs::write(profile.join("recent.bin"), &foreign).unwrap();
        fs::write(profile.join("library-folder.bin"), "damaged").unwrap();
        adopt(&profile);
        assert_eq!(read(&profile), [foreign, b"damaged".to_vec()]);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_the_folder_is_the_folder() {
        let TestProfile(folder) = &TestProfile::new();
        let real = folder.join("disk/app");
        fs::create_dir_all(&real).unwrap();
        let link = folder.join("link");
        std::os::unix::fs::symlink(folder.join("disk"), &link).unwrap();
        let profile = real.join(PORTABLE_PROFILE);
        let game = link.join("app/roms/a.z64");
        assert_eq!(settle(&profile, &game), real.join("roms/a.z64"));
        assert_eq!(settle(&profile, &link.join("app")), real);
        // Another folder of that name is not it.
        let other = folder.join("other/app/a.z64");
        fs::create_dir_all(other.parent().unwrap()).unwrap();
        assert_eq!(settle(&profile, &other), other);
    }
}
