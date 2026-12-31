// SPDX-License-Identifier: GPL-3.0-or-later

//! Player Copy saves receipts. Verify only the selected medium so that a lost
//! sibling does not prevent recovery. Never use a receipt entry as a path.

use super::{ImportError, PORTS, read_file};
use pinch64_host::{previous_save_name, sha256_hex};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const NAME: &str = "complete.sha256";
const HEADER: &str = "Pinch64 copy 2\n";
const END: &str = "end\n";
// One digest-named cartridge and at most four cards.
const LIMIT: usize = 576;

pub(super) fn publish<'a>(
    folder: &Path,
    media: impl Iterator<Item = (&'a Path, &'a [u8])>,
) -> io::Result<()> {
    let mut text = String::from(HEADER);
    for (path, bytes) in media {
        let name = path
            .file_name()
            .unwrap()
            .to_str()
            .expect("ASCII profile name");
        text.push_str(&format!("{}  {name}\n", sha256_hex(bytes)));
    }
    text.push_str(END);
    let path = folder.join(NAME);
    let mut file = File::create_new(&path)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    drop(file);
    if !fs::symlink_metadata(&path)?.is_file() || read_file(&path, LIMIT)? != text.as_bytes() {
        return Err(io::Error::other("save receipt did not verify"));
    }
    Ok(())
}

pub(super) fn is_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
}

fn cartridge_stem(stem: &str) -> bool {
    match stem.split_once('-') {
        None => is_digest(stem),
        Some((digest, chip)) => {
            is_digest(digest)
                && chip
                    .parse::<crate::SaveChip>()
                    .is_ok_and(|save| save != crate::SaveChip::Auto)
        }
    }
}

fn card_name(name: &str) -> bool {
    name.strip_suffix(".mpk").is_some_and(is_digest)
        || matches!(
            name.as_bytes(),
            b"controller-1.mpk" | b"controller-2.mpk" | b"controller-3.mpk" | b"controller-4.mpk"
        )
}

fn matches_copy(text: &str, source: &Path, bytes: &[u8]) -> Option<()> {
    let entries = text
        .strip_prefix(HEADER)?
        .strip_suffix(END)?
        .strip_suffix('\n')?;
    let mut names = Vec::with_capacity(PORTS + 1);
    let mut selected = None;
    for entry in entries.split('\n') {
        let (digest, name) = entry.split_once("  ")?;
        let cartridge = names.is_empty() && name.strip_suffix(".sav").is_some_and(cartridge_stem);
        if !(cartridge || card_name(name)) || !is_digest(digest) || names.contains(&name) {
            return None;
        }
        names.push(name);
        if source.file_name()?.to_str()? == name {
            selected = Some(digest);
        }
    }
    (selected? == sha256_hex(bytes)).then_some(())
}

fn regular(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => Ok(true),
        Ok(_) => Err(io::ErrorKind::InvalidData.into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Verified {
    pub(super) path: PathBuf,
    content: Vec<u8>,
}

impl Verified {
    pub(super) fn binds_content(&self) -> bool {
        !self.content.is_empty()
    }
}

pub(super) fn verify(source: &Path, bytes: &[u8]) -> Option<Verified> {
    let receipt = source.with_file_name(NAME);
    let legacy = source.with_file_name("complete");
    match (regular(&receipt).ok()?, regular(&legacy).ok()?) {
        (true, false) => {
            let content = read_file(&receipt, LIMIT).ok()?;
            matches_copy(std::str::from_utf8(&content).ok()?, source, bytes)?;
            Some(Verified {
                path: receipt,
                content,
            })
        }
        (false, true) if read_file(&legacy, 0).is_ok() => Some(Verified {
            path: legacy,
            content: Vec::new(),
        }),
        _ => None,
    }
}

/// The legacy empty marker does not bind a card name to its bytes. Only a
/// digest receipt can identify an exported replacement for an occupied card.
pub(super) fn verify_replacement(source: &Path, bytes: &[u8]) -> Option<Verified> {
    verify(source, bytes).filter(Verified::binds_content)
}

pub(super) fn check_card(source: &Path, bytes: &[u8]) -> Result<(), ImportError> {
    // The picker can reach an incomplete copy or retained generation
    // through a directory shortcut. Check both names before taking a slot.
    check_card_path(source, bytes)?;
    let resolved = fs::canonicalize(source).map_err(|_| ImportError::Invalid)?;
    if resolved != source {
        check_card_path(&resolved, bytes)?;
    }
    Ok(())
}

fn check_card_path(source: &Path, bytes: &[u8]) -> Result<(), ImportError> {
    let directory = source.parent().ok_or(ImportError::Invalid)?;
    let folder = directory
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let name = source
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    // 32 KiB SRAM has the same length as a card. Only reserve the
    // player's digest-based names, never infer a type from raw bytes.
    if pinch64_host::save_file::check_external_path(source).is_err()
        || folder
            .strip_suffix(".sav.previous")
            .is_some_and(cartridge_stem)
        || name
            .to_ascii_lowercase()
            .strip_suffix(".sav")
            .is_some_and(cartridge_stem)
    {
        return Err(ImportError::Cartridge);
    }
    if folder.ends_with(".mpk.previous") {
        if !fs::symlink_metadata(directory).is_ok_and(|m| m.is_dir())
            || source != source.with_file_name(previous_save_name(bytes))
        {
            return Err(ImportError::Invalid);
        }
    } else if folder.starts_with("pinch64-copy-")
        || folder.starts_with("pinch64-together-")
        || regular(&directory.join(NAME)).map_err(|_| ImportError::Invalid)?
    {
        if !card_name(name) {
            return Err(ImportError::Invalid);
        }
        verify(source, bytes).ok_or(ImportError::Invalid)?;
    }
    Ok(())
}
