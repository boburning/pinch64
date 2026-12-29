// SPDX-License-Identifier: GPL-3.0-or-later

//! Which save states of a game the player protected from replacement:
//! `states/<SHA-256 of the image as played>.protected`, one line of text for
//! each such slot after [`TITLE`], with the slot from 1 and the digest that
//! the state's file starts with. A line with another digest says nothing about
//! the state that is there now.

use std::{
    fs,
    io::{self, ErrorKind, Read},
    path::PathBuf,
};

use pinch64_host::{WriteStateError, edit_owned_state};

use crate::states::{DIGEST, STATE_SLOTS};

const TITLE: &str = "Pinch64 protected states 1";
/// More than five lines need.
const LIMIT: u64 = 4096;

pub(crate) type Digest = [u8; DIGEST];

/// Whether a save can replace a slot's state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Protection {
    #[default]
    Off,
    On,
    /// The player's choice can't be read, so the state stays as if protected.
    Unknown,
}

/// The protected state of each slot.
type Slots = [Option<Digest>; STATE_SLOTS];

#[derive(Clone)]
pub(crate) struct Protected(pub PathBuf);

impl Protected {
    /// For the slot's state with this digest, if it has one.
    pub(crate) fn of(&self, slot: usize, state: Option<&Digest>) -> Protection {
        let Some(state) = state else {
            return Protection::Off;
        };
        match self.read() {
            Ok(slots) if slots[slot].as_ref() == Some(state) => Protection::On,
            Ok(_) => Protection::Off,
            Err(error) => {
                report_error!("read which states are protected: {error}");
                Protection::Unknown
            }
        }
    }

    /// Protect this state in a slot, or none there, if `unchanged` still says
    /// so once no other window can change the slots. If the file can't be
    /// read, `states` are the ones that every other slot protects from now on.
    pub(crate) fn set(
        &self,
        slot: usize,
        state: Option<&Digest>,
        unchanged: impl FnOnce() -> io::Result<bool>,
        states: impl FnOnce() -> io::Result<Slots>,
    ) -> io::Result<bool> {
        let changed = edit_owned_state(&self.0, || {
            if !unchanged()? {
                return Ok(None);
            }
            let mut slots = self.read().or_else(|_| states())?;
            slots[slot] = state.copied();
            Ok(Some(encode(&slots).into_bytes()))
        });
        match changed {
            Ok(changed) => Ok(changed),
            Err(WriteStateError::DirectorySync(error)) => {
                // The new list is there.
                report_error!("write which states are protected: {error}");
                Ok(true)
            }
            Err(WriteStateError::BeforeReplacement(error)) => Err(error),
        }
    }

    fn read(&self) -> io::Result<Slots> {
        // Opening a pipe or a device could wait forever.
        match fs::metadata(&self.0) {
            Ok(found) if found.is_file() => {}
            Ok(_) => return Err(ErrorKind::InvalidInput.into()),
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Default::default()),
            Err(error) => return Err(error),
        }
        let mut text = String::new();
        fs::File::open(&self.0)?
            .take(LIMIT)
            .read_to_string(&mut text)?;
        decode(&text).ok_or_else(|| ErrorKind::InvalidData.into())
    }
}

fn encode(slots: &Slots) -> String {
    let mut text = format!("{TITLE}\n");
    for (slot, digest) in slots.iter().enumerate() {
        if let Some(digest) = digest {
            text += &format!("{} {}\n", slot + 1, String::from_utf8_lossy(digest));
        }
    }
    // Tells a whole file from the start of one.
    text + "end\n"
}

fn decode(text: &str) -> Option<Slots> {
    let mut slots = Slots::default();
    let lines = text.strip_prefix(TITLE)?.strip_prefix('\n')?;
    for line in lines.strip_suffix("end\n")?.lines() {
        let (slot, digest) = line.split_once(' ')?;
        let slot = slot.parse::<usize>().ok()?.checked_sub(1)?;
        let digest = digest.as_bytes().try_into().ok()?;
        if slots.get_mut(slot)?.replace(digest).is_some() {
            return None;
        }
    }
    Some(slots)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_whole_file_says_which_states_are_protected() {
        let mut slots = Slots::default();
        assert_eq!(decode(&encode(&slots)), Some(slots));
        slots[0] = Some([b'a'; DIGEST]);
        slots[4] = Some([b'7'; DIGEST]);
        let text = encode(&slots);
        assert_eq!(decode(&text), Some(slots));
        for end in 0..text.len() {
            assert_eq!(decode(&text[..end]), None, "{end} bytes");
        }
        for (from, to) in [
            ("states 1", "states 2"),
            ("5 7", "6 7"),
            ("5 7", "0 7"),
            ("5 7", "1 7"),
            ("5 7", "5 77"),
            ("\nend", "\nname 1 Castle\nend"),
        ] {
            let other = text.replacen(from, to, 1);
            assert_ne!(other, text);
            assert_eq!(decode(&other), None, "{to}");
        }
    }
}
