// SPDX-License-Identifier: GPL-3.0-or-later

//! The folder that the player lists games from. The index of its games is a
//! separate file that can be built again.

use crate::{bindings::SettingsFile, portable};
use pinch64_host::{
    WriteStateError,
    native_path::{self, LONGEST, PLATFORM},
};
use std::{
    io::{self, Read},
    path::{Path, PathBuf},
};

const SETTINGS: SettingsFile = SettingsFile {
    name: "library-folder.bin",
    kind: "games folder",
    header: *b"P64LFD\x01",
};

/// None when no folder was chosen, or it was chosen on another system.
pub fn load_folder(profile: &Path) -> io::Result<Option<PathBuf>> {
    let Some(mut file) = SETTINGS.open(profile)? else {
        return Ok(None);
    };
    let mut bytes = Vec::new();
    // Never trust the length of a damaged file.
    let limit = (SETTINGS.header.len() + 3 + 2 * LONGEST + 1) as u64;
    file.by_ref().take(limit).read_to_end(&mut bytes)?;
    let (&platform, path) = bytes
        .strip_prefix(&SETTINGS.header[..])
        .and_then(<[u8]>::split_first)
        .ok_or_else(|| SETTINGS.invalid())?;
    match native_path::split(path, platform) {
        Some((_, [])) if platform != PLATFORM => Ok(None),
        Some((folder, [])) => Ok(Some(portable::decode_in(profile, folder))),
        _ => Err(SETTINGS.invalid()),
    }
}

/// Replace the choice, unless it changed since `previous` was loaded.
pub fn save_folder(
    profile: &Path,
    folder: &Path,
    previous: Option<&Path>,
) -> Result<(), WriteStateError> {
    SETTINGS.save(profile, &payload(profile, folder)?, || {
        Ok(load_folder(profile)?.as_deref() == previous)
    })
}

fn payload(profile: &Path, folder: &Path) -> io::Result<Vec<u8>> {
    let mut payload = vec![PLATFORM];
    payload.extend(portable::encode_in(profile, folder).ok_or_else(|| SETTINGS.invalid())?);
    Ok(payload)
}

/// Write a choice that moves with this profile, but does not say so yet.
pub(crate) fn adopt(profile: &Path) -> Result<(), WriteStateError> {
    let Some(folder) = load_folder(profile)? else {
        return Ok(());
    };
    SETTINGS.replace(profile, &payload(profile, &folder)?, || {
        Ok(load_folder(profile)?.as_ref() == Some(&folder))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bindings::TestProfile;
    use std::fs;

    #[test]
    fn a_choice_is_kept_and_a_stale_writer_loses() {
        let TestProfile(profile) = &TestProfile::new();
        assert_eq!(load_folder(profile).unwrap(), None);
        let (one, two) = (Path::new("/games/é"), Path::new("/other"));
        save_folder(profile, one, None).unwrap();
        assert_eq!(load_folder(profile).unwrap().as_deref(), Some(one));
        assert!(save_folder(profile, two, None).is_err());
        save_folder(profile, two, Some(one)).unwrap();
        assert_eq!(load_folder(profile).unwrap().as_deref(), Some(two));
        assert!(save_folder(profile, Path::new(""), Some(two)).is_err());
    }

    #[test]
    fn a_portable_choice_moves_with_its_folder() {
        let TestProfile(folder) = &TestProfile::new();
        let (old, new) = (folder.join("old"), folder.join("new"));
        let profile = |root: &Path| root.join(portable::PORTABLE_PROFILE);
        save_folder(&profile(&old), &old.join("roms"), None).unwrap();
        fs::rename(&old, &new).unwrap();
        let moved = new.join("roms");
        assert_eq!(load_folder(&profile(&new)).unwrap(), Some(moved.clone()));
        let outside = folder.join("elsewhere");
        save_folder(&profile(&new), &outside, Some(&moved)).unwrap();
        fs::rename(&new, &old).unwrap();
        assert_eq!(load_folder(&profile(&old)).unwrap(), Some(outside));
    }

    #[test]
    fn damaged_choices_are_kept_and_foreign_ones_are_replaced() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("library-folder.bin");
        for bytes in [
            &b"P64LFD\x02\x00\x02\x00/a"[..],
            b"P64LFD\x01",
            b"P64LFD\x01\x07\x02\x00/a",
            b"P64LFD\x01\x00\x03\x00/a",
            b"P64LFD\x01\x00\x02\x00/ab",
        ] {
            fs::write(&path, bytes).unwrap();
            assert!(load_folder(profile).is_err(), "{bytes:?}");
            assert!(save_folder(profile, Path::new("/b"), None).is_err());
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
        let foreign = if PLATFORM == 0 {
            &b"P64LFD\x01\x01\x02\x00C\0:\0"[..]
        } else {
            b"P64LFD\x01\x00\x02\x00/a"
        };
        fs::write(&path, foreign).unwrap();
        assert_eq!(load_folder(profile).unwrap(), None);
        save_folder(profile, Path::new("/b"), None).unwrap();
        assert_eq!(load_folder(profile).unwrap(), Some("/b".into()));
    }
}
