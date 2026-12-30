// SPDX-License-Identifier: GPL-3.0-or-later

//! A standalone game's dedicated Controller Pak. The card can change
//! during play. Its assignment to this image and card ID stays fixed.

use crate::{
    AutoPak, CONTROLLER_PAK_BYTES, ControllerPak, WriteStateError, create_owned_state,
    new_controller_pak,
};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;

/// The immutable assignment in a standalone card's owner record.
#[derive(Debug, Eq, PartialEq)]
pub struct GameCardOwner {
    digest: [u8; 32],
    id: [u8; 32],
}

fn absent(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(e),
        Ok(_) => Ok(false),
    }
}

impl GameCardOwner {
    /// Derive the expected identity. This alone cannot prove ownership.
    pub fn for_card(digest: [u8; 32], card: &[u8; CONTROLLER_PAK_BYTES]) -> Self {
        Self {
            digest,
            id: card[0x20..0x40].try_into().unwrap(),
        }
    }

    /// The on-disk record, including the complete normalized image digest.
    pub fn record(&self) -> Vec<u8> {
        [b"Pinch64 game card 1\n".as_slice(), &self.digest, &self.id].concat()
    }

    /// Check the owner again before replacing or releasing the mounted card.
    pub fn check(&self, path: &Path) -> io::Result<()> {
        let owner = path.with_extension("owner");
        if !fs::symlink_metadata(&owner)?.is_file() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let expected = self.record();
        let mut actual = Vec::new();
        File::open(owner)?
            .take(expected.len() as u64 + 1)
            .read_to_end(&mut actual)?;
        if actual != expected {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(())
    }

    /// Open a dedicated card under the caller's lifetime lock. The caller
    /// chooses the private path, checks aliases and reads the existing card.
    /// The adapter decides how to handle a save note collision.
    /// A fresh launch can supply a serial generator. A reinsertion cannot
    /// create either file. On any failure, recheck both files on the next try.
    pub fn open(
        path: &Path,
        digest: [u8; 32],
        existing: Option<Box<[u8]>>,
        create: Option<impl FnOnce() -> io::Result<u64>>,
    ) -> Result<(ControllerPak, Self), WriteStateError> {
        let owner = path.with_extension("owner");
        let invalid = || io::Error::from(io::ErrorKind::InvalidData);
        let missing = absent(&owner)?;
        if missing && (create.is_none() || !absent(&path.with_added_extension("previous"))?) {
            return Err(invalid().into());
        }
        let card: ControllerPak = if let Some(bytes) = existing {
            let card: ControllerPak = bytes.try_into().map_err(|_| invalid())?;
            if missing {
                // A full drive can interrupt first creation between the
                // two files. Complete only that untouched card, never one
                // with a note, prior data, damage or recovery history.
                let serial = u64::from_be_bytes(card[0x28..0x30].try_into().unwrap());
                if card != new_controller_pak(serial) {
                    return Err(invalid().into());
                }
            } else if !AutoPak::can_mount_card(digest, &card) {
                return Err(invalid().into());
            }
            card
        } else {
            if !missing {
                return Err(invalid().into());
            }
            let generate_serial = create.ok_or_else(invalid)?;
            let card = new_controller_pak(generate_serial()?);
            create_owned_state(path, card.as_slice())?;
            card
        };
        let binding = Self::for_card(digest, &card);
        if missing {
            create_owned_state(&owner, &binding.record())?;
        } else {
            binding.check(path)?;
        }
        Ok((card, binding))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_racing_file_wins_at_either_step_of_first_creation() {
        for extension in ["mpk", "owner"] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("game.mpk");
            let other = path.with_extension(extension);
            let create = || {
                fs::write(&other, b"occupied")?;
                Ok(42)
            };
            assert!(GameCardOwner::open(&path, [1; 32], None, Some(create)).is_err());
            assert_eq!(fs::read(&other).unwrap(), b"occupied");
            if extension == "owner" {
                assert_eq!(fs::read(path).unwrap(), new_controller_pak(42).as_slice());
            } else {
                assert!(!path.with_extension("owner").exists());
            }
        }
    }
}
