// SPDX-License-Identifier: GPL-3.0-or-later

//! One title-owned Controller Pak on port 1. A numbered card has no
//! ownership relationship with this image, even when its contents look right.

use super::{
    Problem, SaveFile, SavePaths,
    cheats::{self, SaveHome, Unfit},
};
use pinch64_core::{CONTROLLER_PAK_BYTES, CartridgeImage};
use pinch64_host::{
    AutoPak, PakActivity, WriteStateError, check_output_paths, create_owned_state,
    new_controller_pak,
};
use pinch64_sdl::gamepad::PORTS;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

impl SavePaths {
    pub(super) fn game_card(profile: &Path, image: &CartridgeImage) -> Self {
        Self::card_for_save(profile, Self::cartridge(profile, image))
    }

    pub(super) fn card_for_save(profile: &Path, save: Self) -> Self {
        Self::new(
            profile
                .join("paks")
                .join(save.data.file_name().unwrap())
                .with_extension("mpk"),
        )
    }
}

/// Derive only a candidate. The caller must verify the history directory
/// belongs to this profile and check the surviving owner under the card lock.
pub(super) fn retained(profile: &Path, source: &Path) -> Option<(SavePaths, [u8; 32])> {
    let stem = source
        .parent()?
        .file_name()?
        .to_str()?
        .strip_suffix(".mpk.previous")?;
    named(profile, stem)
}

fn parse_digest(stem: &str) -> Option<[u8; 32]> {
    if !super::receipt::is_digest(stem) {
        return None;
    }
    Some(std::array::from_fn(|i| {
        u8::from_str_radix(&stem[i * 2..i * 2 + 2], 16).expect("validated hex")
    }))
}

pub fn game_card_title(name: &Path) -> Option<&'static str> {
    let digest = parse_digest(name.to_str()?.strip_suffix(".mpk")?)?;
    AutoPak::game_card_title(digest)
}

pub(super) fn named(profile: &Path, stem: &str) -> Option<(SavePaths, [u8; 32])> {
    let digest = parse_digest(stem)?;
    let paths = SavePaths::new(profile.join("paks").join(format!("{stem}.mpk")));
    Some((paths, digest))
}

fn bound_card<'a>(
    paths: &SavePaths,
    digest: [u8; 32],
    bytes: &'a [u8],
) -> Option<&'a [u8; CONTROLLER_PAK_BYTES]> {
    let card = bytes.try_into().ok()?;
    let owner = paths.data.with_extension("owner");
    let expected = binding(digest, bytes);
    (fs::symlink_metadata(&owner).is_ok_and(|m| m.is_file())
        && super::read_file(&owner, expected.len()).is_ok_and(|b| b == expected)
        && !AutoPak::has_save_note_collision(digest, card))
    .then_some(card)
}

pub(super) fn can_recover(paths: &SavePaths, digest: [u8; 32], bytes: &[u8]) -> bool {
    bound_card(paths, digest, bytes).is_some_and(|card| AutoPak::can_mount_card(digest, card))
}

/// The caller also checks the selected card with [`can_recover`], which proves
/// that the owner record names this game. Displaced bytes stay in history, so
/// for a game that isn't listed, anything it left can make way. The SDK can
/// leave neither allocation table valid for a moment, and a game can format
/// its card with a new ID. Restore must be able to answer both.
pub(super) fn can_displace(paths: &SavePaths, digest: [u8; 32], bytes: &[u8]) -> bool {
    if AutoPak::for_cartridge(digest)[0] != AutoPak::ControllerSave {
        return true;
    }
    bound_card(paths, digest, bytes).is_some_and(|card| AutoPak::can_displace_card(digest, card))
}

/// Copy the profile's card and its binding for a game with cheats. An
/// interrupted copy leaves the card alone; the next start adds the binding.
pub(super) fn seed(home: &SaveHome, paths: &SavePaths, digest: [u8; 32]) -> Result<(), Problem> {
    let Some(origin) = home.origin else {
        return Ok(());
    };
    let _lock = cheats::lock(paths, Problem::ControllerPakInUse)?;
    let owner = paths.data.with_extension("owner");
    let found = |path: &Path| cheats::exists(path).map_err(|_| Problem::CheatCopy);
    let own = found(&paths.data)?;
    if !own && !found(&home.source(origin, &paths.data))? && found(&home.source(origin, &owner))? {
        // Ordinary play refuses a binding whose card is gone.
        report_error!("copy a game card for play with cheats: its file is missing");
        return Err(Problem::CheatCopy);
    }
    home.seed_locked(
        origin,
        &paths.data,
        CONTROLLER_PAK_BYTES,
        Unfit::Refuse,
        |source, bytes| can_recover(&SavePaths::new(source.to_owned()), digest, bytes),
    )?;
    let Ok(card) = super::read_file(&paths.data, CONTROLLER_PAK_BYTES) else {
        // Opening the card reports one that is there and unreadable.
        return Ok(());
    };
    if card.len() != CONTROLLER_PAK_BYTES {
        return Ok(());
    }
    let expected = binding(digest, &card);
    home.seed_locked(origin, &owner, expected.len(), Unfit::Refuse, |_, bytes| {
        bytes == expected
    })
    // The ordinary pair is another card by now, so the fault is in this one.
    .map_err(|problem| {
        if own {
            Problem::GameCardUnavailable
        } else {
            problem
        }
    })
}

/// Whether this is the untouched card that [`open`] was about to bind when it
/// stopped, for example on a full disk.
fn unbound_new_card(paths: &SavePaths, card: &[u8]) -> bool {
    let serial = card
        .get(0x28..0x30)
        .map(|bytes| u64::from_be_bytes(bytes.try_into().expect("eight bytes")));
    serial.is_some_and(|serial| *card == new_controller_pak(serial)[..])
        && super::has_history(&paths.data).is_ok_and(|found| !found)
}

// Bind the complete normalized image identity and immutable card ID. Only
// the raw card changes during play. Never adopt a lone file that holds
// anything or recreate either half of a damaged publication.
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
    activity: Option<PakActivity>,
    // Only while a tracked card is out. Compare before counting any more
    // requests, since a different writer can use it in the meantime.
    removed: Option<pinch64_host::ControllerPak>,
    pub(super) conflict: bool,
}

impl Binding {
    pub(super) fn follow(&mut self, bytes: &[u8; CONTROLLER_PAK_BYTES]) {
        if let Some(activity) = &mut self.activity {
            activity.follow(bytes);
        }
    }

    pub(super) fn awaiting_note(&self) -> bool {
        self.activity
            .as_ref()
            .is_some_and(PakActivity::awaiting_note)
    }

    pub(super) fn remove(&mut self, bytes: Option<pinch64_host::ControllerPak>) {
        if self.activity.is_some() {
            self.removed = bytes;
        }
    }

    pub(super) fn reinsert(&mut self, bytes: &[u8; CONTROLLER_PAK_BYTES]) {
        // Observe a change immediately, but never count an unchanged
        // reinsertion as time spent playing with this card.
        if let Some(previous) = self.removed.take()
            && *previous != *bytes
        {
            self.follow(bytes);
        }
    }

    pub(super) fn check(&mut self) -> bool {
        let owner = self.data.with_extension("owner");
        self.conflict = !fs::symlink_metadata(&owner).is_ok_and(|meta| meta.is_file())
            || !super::read_file(&owner, self.expected.len())
                .is_ok_and(|bytes| bytes == self.expected);
        !self.conflict
    }

    pub(super) fn reopen(
        &self,
        profile: &Path,
        cartridge: &Path,
        game_boys: &[&Path],
    ) -> Result<SaveFile, Problem> {
        let (file, binding) = open(
            SavePaths::new(self.data.clone()),
            profile,
            cartridge,
            game_boys,
            self.digest,
            None,
        )?;
        if binding.expected != self.expected {
            return Err(Problem::GameCardUnavailable);
        }
        Ok(file)
    }
}

fn storage_problem(error: io::Error) -> Problem {
    if error.kind() == io::ErrorKind::StorageFull {
        return Problem::GameCardDriveFull;
    }
    let unavailable = Problem::GameCardUnavailable;
    super::open_problem(error, unavailable, unavailable)
}

fn creation_problem(error: WriteStateError) -> Problem {
    // A full drive can leave a complete card waiting for its owner record.
    // Refuse this launch either way. The next open checks both files again.
    match error {
        WriteStateError::BeforeReplacement(e) | WriteStateError::DirectorySync(e) => {
            storage_problem(e)
        }
    }
}

pub(super) fn open(
    paths: SavePaths,
    profile: &Path,
    cartridge: &Path,
    // The ROMs in this session's Transfer Paks, which the card must not alias.
    game_boys: &[&Path],
    digest: [u8; 32],
    serial: Option<u64>,
) -> Result<(SaveFile, Binding), Problem> {
    let unavailable = Problem::GameCardUnavailable;
    let owner = paths.data.with_extension("owner");
    let numbered: [_; PORTS] = std::array::from_fn(|card| SavePaths::pak(profile, card));
    let mut inputs = vec![("cartridge", cartridge)];
    inputs.extend(game_boys.iter().map(|rom| ("Game Boy cartridge", *rom)));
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
    let unbound = SavePaths::new(paths.data.clone());
    let mut file = SaveFile::open_media(paths, CONTROLLER_PAK_BYTES, unavailable, storage_problem)?;
    let bound = match fs::symlink_metadata(&owner) {
        Ok(meta) if meta.is_file() => true,
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        _ => return Err(unavailable),
    };
    match (file.committed.as_deref(), bound) {
        (None, false) => {
            let bytes = new_controller_pak(serial.ok_or(unavailable)?);
            #[cfg(unix)]
            super::sync_media_directory_entry(&file.path).map_err(storage_problem)?;
            create_owned_state(&file.path, bytes.as_slice()).map_err(creation_problem)?;
            create_owned_state(&owner, &binding(digest, bytes.as_slice()))
                .map_err(creation_problem)?;
            file.history =
                pinch64_host::SaveHistory::for_mounted_media(&file.path, bytes.as_slice());
            file.committed = Some(bytes);
            file.published = true;
        }
        (Some(bytes), true) => {
            let card: &[u8; CONTROLLER_PAK_BYTES] = bytes.try_into().map_err(|_| unavailable)?;
            let expected = binding(digest, bytes);
            if super::read_file(&owner, expected.len()).map_err(|_| unavailable)? != expected
                || !AutoPak::can_mount_card(digest, card)
            {
                return Err(unavailable);
            }
        }
        (Some(bytes), false) if serial.is_some() && unbound_new_card(&unbound, bytes) => {
            create_owned_state(&owner, &binding(digest, bytes)).map_err(creation_problem)?;
        }
        _ => return Err(unavailable),
    }
    let card = file.committed.as_deref().unwrap();
    let identity = Binding {
        data: file.path.clone(),
        digest,
        expected: binding(digest, card),
        activity: PakActivity::start(digest, card.try_into().map_err(|_| unavailable)?),
        removed: None,
        conflict: false,
    };
    Ok((file, identity))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_known_full_drive_suggests_freeing_space_for_the_game_card() {
        use io::ErrorKind::{AlreadyExists, PermissionDenied, StorageFull, WouldBlock};

        for (kind, expected) in [
            (StorageFull, Problem::GameCardDriveFull),
            (WouldBlock, Problem::GameCardUnavailable),
            (AlreadyExists, Problem::GameCardUnavailable),
            (PermissionDenied, Problem::GameCardUnavailable),
        ] {
            assert_eq!(storage_problem(kind.into()), expected);
            for failure in [
                WriteStateError::BeforeReplacement,
                WriteStateError::DirectorySync,
            ] {
                assert_eq!(creation_problem(failure(kind.into())), expected);
            }
        }
    }
}
