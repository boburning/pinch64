// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use std::os::unix::fs::PermissionsExt;

struct RestorePermissions<'a>(&'a Path, fs::Permissions);

impl Drop for RestorePermissions<'_> {
    fn drop(&mut self) {
        let _ = fs::set_permissions(self.0, self.1.clone());
    }
}

#[test]
fn first_profile_writes_wait_for_the_profile_directory() {
    let scratch = scratch("profile-directory-sync");
    let game = scratch.0.join("game.z64");
    let profile = scratch.0.join("profile");
    fs::write(&game, cartridge_bytes(0x30)).unwrap();
    let (mut session, mut progress) =
        boot(&game, &profile, LaunchHardware::default(), FIRST_PAK).unwrap();
    let save_path = progress.cartridge.as_ref().unwrap().path.clone();
    let pak_path = profile.join("paks/controller-1.mpk");
    let new_card_path = profile.join("paks/controller-2.mpk");
    let save = vec![0x31; 32 * 1024];
    let pak = [0x42; CONTROLLER_PAK_BYTES];
    session
        .reset_with_media(
            Some(save.clone().into_boxed_slice()),
            Some(Accessory::ControllerPak(Box::new(pak))),
        )
        .unwrap();

    let restore = RestorePermissions(&profile, fs::metadata(&profile).unwrap().permissions());
    fs::set_permissions(&profile, fs::Permissions::from_mode(0o300)).unwrap();
    match File::open(&profile) {
        Ok(_) => return, // Privileged runners can bypass the read restriction.
        Err(error) => assert_eq!(error.kind(), io::ErrorKind::PermissionDenied),
    }
    File::open(profile.join("saves")).unwrap();
    File::open(profile.join("paks")).unwrap();

    let failure = progress.sync(&session).unwrap_err();
    assert!(failure.blocks());
    assert_eq!(failure.conflicts, 0);
    assert_eq!(
        failure.status,
        WriteStatus {
            other: 0b11,
            ..WriteStatus::default()
        }
    );
    assert!(matches!(
        &failure.write,
        Some(WriteStateError::BeforeReplacement(error))
            if error.kind() == io::ErrorKind::PermissionDenied
    ));
    assert_eq!(create_card(&profile, 42), Err(ImportError::Storage));
    for path in [&save_path, &pak_path, &new_card_path] {
        assert_eq!(
            fs::symlink_metadata(path).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }

    drop(restore);
    progress.sync(&session).unwrap();
    assert_eq!(create_card(&profile, 42), Ok(2));
    assert_eq!(fs::read(save_path).unwrap(), save);
    assert_eq!(fs::read(pak_path).unwrap(), pak);
    assert_eq!(
        fs::read(new_card_path).unwrap(),
        pinch64_host::new_controller_pak(42).as_slice()
    );
}
