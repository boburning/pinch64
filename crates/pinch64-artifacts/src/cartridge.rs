// SPDX-License-Identifier: GPL-3.0-or-later

//! An independent observer of cartridge dumps for catalogs and measurements.
//! The shared layout vectors check this reader against the emulator. A raw
//! identity binds a checkpoint to the file the child actually opened. A
//! canonical identity binds observations to the same image across dumpers.

use crate::hash_hex;
use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::{fs::File, io::Read, path::Path};

pub const MIN_BYTES: usize = 0x1000;
pub const MAX_BYTES: usize = 252 * 1024 * 1024;
const SIGNATURE: [u8; 4] = 0x8037_1240u32.to_be_bytes();

pub struct Cartridge {
    /// Complete image in z64 (big-endian) order.
    pub bytes: Vec<u8>,
    /// SHA-256 of the unmodified file.
    pub raw: String,
    /// SHA-256 of the normalized image.
    pub digest: String,
}

/// Read only once, keeping both identities and the normalized bytes.
pub fn read(path: &Path) -> Result<Cartridge> {
    let mut bytes = Vec::new();
    let (raw, digest) = observe(path, Some(&mut bytes))?;
    Ok(Cartridge { bytes, raw, digest })
}

/// Stream SHA-256 in (raw, canonical) order with bounded working memory.
pub fn identity(path: &Path) -> Result<(String, String)> {
    observe(path, None)
}

/// Scan a directory entry for a catalog. Skip only files with an unrelated
/// layout. A failed read or concurrent modification must still be reported.
pub fn identify(path: &Path) -> Result<Option<(String, String)>> {
    match identity(path) {
        Ok(found) => Ok(Some(found)),
        Err(error) if error.is::<InvalidLayout>() => Ok(None),
        Err(error) => Err(error),
    }
}

#[derive(Debug)]
struct InvalidLayout(&'static str);

impl std::fmt::Display for InvalidLayout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for InvalidLayout {}

/// Convert a complete dump in place after validating signature, length
/// and alignment. On failure leave the input unchanged.
pub fn normalize(bytes: &mut [u8]) -> Result<()> {
    let size = length(bytes.len() as u64)?;
    let unit = width(bytes[..4].try_into().unwrap(), size)?;
    swap(bytes, unit);
    Ok(())
}

fn length(size: u64) -> Result<usize> {
    ensure!(
        (MIN_BYTES as u64..=MAX_BYTES as u64).contains(&size),
        InvalidLayout("invalid cartridge length")
    );
    Ok(size as usize)
}

fn width(header: [u8; 4], size: usize) -> Result<usize> {
    match header {
        SIGNATURE => Ok(1),
        [0x37, 0x80, 0x40, 0x12] if size.is_multiple_of(2) => Ok(2),
        [0x40, 0x12, 0x37, 0x80] if size.is_multiple_of(4) => Ok(4),
        _ => bail!(InvalidLayout("invalid cartridge byte order or length")),
    }
}

fn swap(bytes: &mut [u8], width: usize) {
    if width > 1 {
        bytes
            .chunks_exact_mut(width)
            .for_each(|part| part.reverse());
    }
}

fn observe(path: &Path, output: Option<&mut Vec<u8>>) -> Result<(String, String)> {
    ensure!(path.is_file(), "expected a regular input file");
    let file = File::open(path).context("could not open the cartridge")?;
    let before = file.metadata()?;
    ensure!(before.is_file(), "expected a regular input file");
    let identities = stream(&file, before.len(), output);
    let after = file.metadata()?;
    ensure!(
        before.len() == after.len() && before.modified()? == after.modified()?,
        "cartridge changed during read"
    );
    identities
}

fn stream(
    mut source: impl Read,
    size: u64,
    mut output: Option<&mut Vec<u8>>,
) -> Result<(String, String)> {
    let size = length(size)?;
    let mut header = [0u8; 4];
    source.read_exact(&mut header)?;
    let unit = width(header, size)?;
    if let Some(bytes) = &mut output {
        bytes.reserve_exact(size);
        bytes.extend(SIGNATURE);
    }
    let mut raw = Sha256::new_with_prefix(header);
    let mut canonical = (unit != 1).then(|| Sha256::new_with_prefix(SIGNATURE));
    // Each block, including the final one, ends on a complete swap unit.
    let mut buffer = [0u8; 64 * 1024];
    let mut remaining = size - header.len();
    while remaining != 0 {
        let count = remaining.min(buffer.len());
        let block = &mut buffer[..count];
        source
            .read_exact(block)
            .context("incomplete cartridge read")?;
        raw.update(&*block);
        if let Some(sum) = &mut canonical {
            swap(block, unit);
            sum.update(&*block);
        }
        if let Some(bytes) = &mut output {
            bytes.extend_from_slice(block);
        }
        remaining -= count;
    }
    ensure!(source.read(&mut [0])? == 0, "cartridge changed during read");
    let raw = hash_hex(raw.finalize());
    let digest = canonical.map_or_else(|| raw.clone(), |sum| hash_hex(sum.finalize()));
    Ok((raw, digest))
}

#[cfg(test)]
mod tests;
