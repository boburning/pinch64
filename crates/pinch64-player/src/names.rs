// SPDX-License-Identifier: GPL-3.0-or-later

//! The names that the player gave to save states of a game:
//! `states/<SHA-256 of the image as played>.names`, one line of text for each
//! after [`TITLE`], with the slot from 1, the digest that the state's file
//! starts with and the name. A line with another digest says nothing about
//! the state that is there now. If the file can't be read, the states only
//! lose their names.

use std::{
    fs,
    io::{self, ErrorKind, Read},
    path::PathBuf,
};

use pinch64_host::{WriteStateError, edit_owned_state};

use crate::states::{Digest, STATE_SLOTS};

const TITLE: &str = "Pinch64 state names 1";
/// How the title of every version starts.
const ANY: &str = "Pinch64 state names ";
/// In Unicode scalar values.
const LONGEST: usize = 40;
/// More than two of the longest names for each slot need.
const LIMIT: u64 = 8192;

/// The names in each slot: of its state, and of the one that this replaced,
/// which undoing the save brings back.
type Slots = [Vec<(Digest, String)>; STATE_SLOTS];

#[derive(Clone)]
pub(crate) struct Names(pub PathBuf);

/// The text as one line.
fn line(text: &str) -> String {
    let line = text.replace(
        |it: char| it.is_control() || matches!(it, '\u{2028}' | '\u{2029}'),
        " ",
    );
    line.trim().to_owned()
}

/// Whether a save state can have the whole text as its name.
pub fn state_name_fits(text: &str) -> bool {
    line(text).chars().count() <= LONGEST
}

/// What is kept of a text as a name. None if nothing is left.
fn clean(text: &str) -> Option<String> {
    let name: String = line(text).chars().take(LONGEST).collect();
    let name = name.trim_end();
    (!name.is_empty()).then(|| name.to_owned())
}

impl Names {
    /// Of the slot's state with this digest.
    pub(crate) fn of(&self, slot: usize, state: Option<&Digest>) -> Option<String> {
        let state = state?;
        let slots = self
            .read()
            .inspect_err(|error| report_error!("read the names of save states: {error}"))
            .ok()?;
        let named = slots[slot].iter().find(|(digest, _)| digest == state)?;
        Some(named.1.clone())
    }

    /// Name the slot's state, or take its name away if the text has none.
    /// Once no other window can change the slots, `states` says which one that
    /// is and which one it replaced, or nothing to leave all as it is.
    pub(crate) fn set(
        &self,
        slot: usize,
        text: &str,
        states: impl FnOnce() -> io::Result<Option<(Digest, Option<Digest>)>>,
    ) -> io::Result<bool> {
        let changed = edit_owned_state(&self.0, || {
            let Some((state, replaced)) = states()? else {
                return Ok(None);
            };
            let mut slots = match self.read() {
                // It is damaged, so nobody can see the names in there.
                Err(error) if error.kind() == ErrorKind::InvalidData => Slots::default(),
                read => read?,
            };
            slots[slot].retain(|(digest, _)| *digest != state && Some(*digest) == replaced);
            slots[slot].extend(clean(text).map(|name| (state, name)));
            Ok(Some(encode(&slots).into_bytes()))
        });
        match changed {
            Ok(changed) => Ok(changed),
            Err(WriteStateError::DirectorySync(error)) => {
                // The new list is there.
                report_error!("write the names of save states: {error}");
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
        let mut bytes = Vec::new();
        fs::File::open(&self.0)?
            .take(LIMIT)
            .read_to_end(&mut bytes)?;
        let text = std::str::from_utf8(&bytes).ok();
        text.and_then(decode).ok_or_else(|| {
            let title = bytes.split(|&byte| byte == b'\n').next();
            let newer = bytes.starts_with(ANY.as_bytes()) && title != Some(TITLE.as_bytes());
            match newer {
                true => ErrorKind::Unsupported.into(),
                false => ErrorKind::InvalidData.into(),
            }
        })
    }
}

fn encode(slots: &Slots) -> String {
    let mut text = format!("{TITLE}\n");
    for (slot, names) in slots.iter().enumerate() {
        for (digest, name) in names {
            let digest = String::from_utf8_lossy(digest);
            text += &format!("{} {digest} {name}\n", slot + 1);
        }
    }
    // Tells a whole file from the start of one.
    text + "end\n"
}

fn decode(text: &str) -> Option<Slots> {
    let mut slots = Slots::default();
    let lines = text.strip_prefix(TITLE)?.strip_prefix('\n')?;
    for line in lines.strip_suffix("end\n")?.lines() {
        let mut parts = line.splitn(3, ' ');
        let slot = parts.next()?.parse::<usize>().ok()?.checked_sub(1)?;
        let digest = parts.next()?.as_bytes().try_into().ok()?;
        let name = parts.next()?;
        let names = slots.get_mut(slot)?;
        if clean(name).as_deref() != Some(name) || names.len() == 2 {
            return None;
        }
        names.push((digest, name.to_owned()));
    }
    Some(slots)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::states::DIGEST;

    #[test]
    fn a_name_is_one_line_of_some_length() {
        assert_eq!(clean("  Castle\ttop\n").as_deref(), Some("Castle top"));
        assert_eq!(clean(" \r\n\t"), None);
        assert_eq!(clean(&"é".repeat(99)), Some("é".repeat(LONGEST)));
        let spaced = format!("{} b", "a".repeat(LONGEST - 1));
        assert_eq!(clean(&spaced), Some("a".repeat(LONGEST - 1)));
        assert_eq!(clean("a\u{2028}b\u{85}c").as_deref(), Some("a b c"));
        for (text, fits) in [
            (format!("  {} ", "é".repeat(LONGEST)), true),
            // An accent of its own counts, so that nothing is cut unnoticed.
            (format!("{}e\u{301}", "a".repeat(LONGEST - 1)), false),
        ] {
            assert_eq!(state_name_fits(&text), fits);
            assert_eq!(clean(&text).as_deref() == Some(text.trim()), fits);
        }
    }

    #[test]
    fn only_a_whole_file_has_names() {
        let mut slots = Slots::default();
        assert_eq!(decode(&encode(&slots)), Some(slots.clone()));
        slots[0] = vec![
            ([b'a'; DIGEST], "Schloß  im Wald 城".into()),
            ([b'b'; DIGEST], "end".into()),
        ];
        slots[4] = vec![([b'7'; DIGEST], "5 7".into())];
        let text = encode(&slots);
        assert_eq!(decode(&text), Some(slots.clone()));
        for end in (0..text.len()).filter(|&end| text.is_char_boundary(end)) {
            assert_eq!(decode(&text[..end]), None, "{end} bytes");
        }
        for (from, to) in [
            ("names 1", "names 2"),
            ("5 777", "6 777"),
            ("5 777", "0 777"),
            ("5 777", "1 777"),
            ("5 777", "5 7777"),
            (" 5 7\n", "\n"),
            (" 5 7\n", "  5 7\n"),
        ] {
            let other = text.replacen(from, to, 1);
            assert_ne!(other, text);
            assert_eq!(decode(&other), None, "{to}");
        }
        // The longest names fit.
        let long = "\u{10ffff}".repeat(LONGEST);
        slots.fill(vec![([b'a'; DIGEST], long.clone()), ([b'b'; DIGEST], long)]);
        assert!((encode(&slots).len() as u64) < LIMIT);
    }
}
