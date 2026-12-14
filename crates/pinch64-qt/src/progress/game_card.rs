// SPDX-License-Identifier: GPL-3.0-or-later

//! One title-owned Controller Pak on port 1. A numbered card has no
//! ownership relationship with this image, even when its contents look right.

use super::{Problem, SaveFile, SavePaths};
use pinch64_core::{CONTROLLER_PAK_BYTES, CartridgeImage};
use pinch64_host::{
    can_auto_mount_controller_pak, check_output_paths, create_owned_state, new_controller_pak,
};
use pinch64_sdl::gamepad::PORTS;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

impl SavePaths {
    pub(super) fn game_card(profile: &Path, image: &CartridgeImage) -> Self {
        let save = Self::cartridge(profile, image);
        Self::new(
            profile
                .join("paks")
                .join(save.data.file_name().unwrap())
                .with_extension("mpk"),
        )
    }
}

// Bind the complete normalized image identity and immutable card ID. Only
// the raw card changes during play. Never adopt a lone file or recreate
// either half of a damaged or interrupted publication.
fn binding(digest: [u8; 32], card: &[u8]) -> Vec<u8> {
    [
        b"Pinch64 game card 1\n".as_slice(),
        &digest,
        &card[0x20..0x40],
    ]
    .concat()
}

/// Keep the launch identity even while the card is out. Reinsertion
/// cannot create media or substitute a different matching pair.
pub(super) struct Binding {
    data: PathBuf,
    digest: [u8; 32],
    expected: Vec<u8>,
    pub(super) conflict: bool,
}

impl Binding {
    pub(super) fn check(&mut self) -> bool {
        let owner = self.data.with_extension("owner");
        self.conflict = !fs::symlink_metadata(&owner).is_ok_and(|meta| meta.is_file())
            || !super::read_file(&owner, self.expected.len())
                .is_ok_and(|bytes| bytes == self.expected);
        !self.conflict
    }

    pub(super) fn reopen(&self, profile: &Path, cartridge: &Path) -> Result<SaveFile, Problem> {
        let (file, binding) = open(
            SavePaths::new(self.data.clone()),
            profile,
            cartridge,
            self.digest,
            None,
        )?;
        if binding.expected != self.expected {
            return Err(Problem::GameCardUnavailable);
        }
        Ok(file)
    }
}

pub(super) fn open(
    paths: SavePaths,
    profile: &Path,
    cartridge: &Path,
    digest: [u8; 32],
    serial: Option<u64>,
) -> Result<(SaveFile, Binding), Problem> {
    let unavailable = Problem::GameCardUnavailable;
    let owner = paths.data.with_extension("owner");
    let numbered: [_; PORTS] = std::array::from_fn(|card| SavePaths::pak(profile, card));
    let mut inputs = vec![("cartridge", cartridge)];
    for card in &numbered {
        for path in [&card.data, &card.lock] {
            if path.try_exists().map_err(|_| unavailable)? {
                inputs.push(("numbered card or lock", path.as_path()));
            }
        }
    }
    check_output_paths(
        &inputs,
        &[
            ("game card", &paths.data),
            ("game card lock", &paths.lock),
            ("game card binding", &owner),
        ],
    )
    .map_err(|_| unavailable)?;
    let mut file = SaveFile::open_card(paths).map_err(|_| unavailable)?;
    let bound = match fs::symlink_metadata(&owner) {
        Ok(meta) if meta.is_file() => true,
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        _ => return Err(unavailable),
    };
    match (file.committed.as_deref(), bound) {
        (None, false) => {
            // A previous generation is evidence of an existing save even
            // when both live files are gone. A lock alone can be left by
            // a failed first open before anything was published.
            if !matches!(
                fs::symlink_metadata(file.path.with_added_extension("previous")),
                Err(e) if e.kind() == io::ErrorKind::NotFound
            ) {
                return Err(unavailable);
            }
            let bytes = new_controller_pak(serial.ok_or(unavailable)?);
            #[cfg(unix)]
            super::sync_media_directory_entry(&file.path).map_err(|_| unavailable)?;
            create_owned_state(&file.path, bytes.as_slice()).map_err(|_| unavailable)?;
            create_owned_state(&owner, &binding(digest, bytes.as_slice()))
                .map_err(|_| unavailable)?;
            file.history =
                pinch64_host::SaveHistory::for_mounted_media(&file.path, bytes.as_slice());
            file.committed = Some(bytes);
            file.published = true;
        }
        (Some(bytes), true) => {
            let card: &[u8; CONTROLLER_PAK_BYTES] = bytes.try_into().map_err(|_| unavailable)?;
            let expected = binding(digest, bytes);
            if super::read_file(&owner, expected.len()).map_err(|_| unavailable)? != expected
                || !can_auto_mount_controller_pak(card)
            {
                return Err(unavailable);
            }
        }
        _ => return Err(unavailable),
    }
    let identity = Binding {
        data: file.path.clone(),
        digest,
        expected: binding(digest, file.committed.as_deref().unwrap()),
        conflict: false,
    };
    Ok((file, identity))
}
