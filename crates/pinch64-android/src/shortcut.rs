// SPDX-License-Identifier: GPL-3.0-or-later

//! App-private `game.shortcut`. Only the small record crosses JNI. The
//! Android owner validates provider URIs, checks the original bytes and
//! serializes writes with permission changes across activity replacement.
//! This record neither identifies a normalized game nor selects a save.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, OpenOptions},
    io::{self, Read},
    path::Path,
};

mod bridge;

const LIMIT: usize = 64 * 1024;
const EMPTY: &[u8] = b"No shortcut\n";
const HEADER: usize = 44; // padded Base64 SHA-256

#[cfg_attr(test, derive(Clone, Debug, PartialEq))]
struct Record {
    uri: String,
    source: String,
}

fn checksum(data: &[u8]) -> String {
    STANDARD.encode(Sha256::digest(data))
}

fn encode(record: &Record) -> io::Result<Vec<u8>> {
    if record.source.contains('\n') || record.source.encode_utf16().count() != HEADER {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let data = format!("1\n{}\n{}", record.source, record.uri);
    if data.len() > LIMIT - HEADER {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    Ok([checksum(data.as_bytes()).as_bytes(), data.as_bytes()].concat())
}

fn decode(bytes: &[u8]) -> Option<Record> {
    let (header, data) = bytes.split_at_checked(HEADER)?;
    if header != checksum(data).as_bytes() {
        return None;
    }
    // Strict UTF-8, literal separators and unchanged fields give the same
    // canonical round trip as the original Kotlin encoder. The v1 reader
    // counted UTF-16 units and allowed old nonmatching source strings.
    let body = std::str::from_utf8(data).ok()?.strip_prefix("1\n")?;
    let (source, uri) = body.split_once('\n')?;
    (source.encode_utf16().count() == HEADER).then(|| Record {
        uri: uri.to_owned(),
        source: source.to_owned(),
    })
}

/// Only a missing entry or the exact clear marker means no shortcut.
/// A damaged or inaccessible entry must still prevent a new grant.
fn read(path: &Path) -> io::Result<Option<Record>> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
        Ok(meta) if !meta.is_file() => return Err(io::ErrorKind::InvalidInput.into()),
        Ok(_) => {}
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use rustix::fs::OFlags;
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32);
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    if metadata.len() > LIMIT as u64 {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    let mut bytes = Vec::new();
    file.take(LIMIT as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > LIMIT {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    if bytes == EMPTY {
        return Ok(None);
    }
    decode(&bytes)
        .map(Some)
        .ok_or(io::ErrorKind::InvalidData.into())
}

#[cfg(test)]
mod tests;
