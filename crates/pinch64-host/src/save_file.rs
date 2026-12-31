// SPDX-License-Identifier: GPL-3.0-or-later

//! Portable cartridge media for recordings and headless runs. Keep raw Auto
//! bytes compatible. Manual boards of equal size need an explicit identity.

use pinch64_core::SaveChip;
use std::borrow::Cow;

const TAG: &[u8] = b"pinch64/save/v1\0";

pub fn overhead(chip: SaveChip) -> usize {
    if chip == SaveChip::Auto {
        0
    } else {
        TAG.len() + 1
    }
}

pub fn encode(chip: SaveChip, bytes: &[u8]) -> Cow<'_, [u8]> {
    match chip {
        SaveChip::Auto => Cow::Borrowed(bytes),
        _ => Cow::Owned([TAG, &[chip as u8], bytes].concat()),
    }
}

pub fn decode(chip: SaveChip, data: &[u8]) -> Option<&[u8]> {
    match chip {
        SaveChip::Auto => Some(data),
        _ => data.strip_prefix(TAG)?.strip_prefix(&[chip as u8]),
    }
}

/// Every raw board size is a multiple of 512. No tagged save has that size.
pub fn is_tagged(path: &std::path::Path) -> std::io::Result<bool> {
    use std::io::Read;
    let metadata = match path.metadata() {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    if !metadata.is_file() || metadata.len() % 512 != (TAG.len() + 1) as u64 {
        return Ok(false);
    }
    let mut prefix = [0; TAG.len()];
    std::fs::File::open(path)?.read_exact(&mut prefix)?;
    Ok(prefix == TAG)
}

/// The desktop keeps its raw per-game media and recovery copies under
/// normalized image names. Only the corresponding player owns these files.
pub fn check_external_path(path: &std::path::Path) -> Result<(), String> {
    if manual_profile_save(path) || path.canonicalize().is_ok_and(|p| manual_profile_save(&p)) {
        return Err("use the desktop player for manual profile saves".into());
    }
    Ok(())
}

fn manual_profile_save(path: &std::path::Path) -> bool {
    let name = path.file_name().and_then(|s| s.to_str());
    let previous = path
        .parent()
        .and_then(std::path::Path::file_name)
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase);
    let previous = previous
        .as_deref()
        .and_then(|s| s.strip_suffix(".previous"));
    [name, previous].into_iter().flatten().any(manual_name)
}

fn manual_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let Some((digest, suffix)) = name.strip_suffix(".sav").and_then(|s| s.split_once('-')) else {
        return false;
    };
    let chip = suffix.strip_prefix("cheats-").unwrap_or(suffix);
    digest.len() == 64
        && digest.bytes().all(|b| b.is_ascii_hexdigit())
        && chip.parse::<SaveChip>().is_ok_and(|c| c != SaveChip::Auto)
}
