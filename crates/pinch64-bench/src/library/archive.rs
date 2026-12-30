// SPDX-License-Identifier: GPL-3.0-or-later

use super::{LIMIT, extension};
use crate::{archive, process};
use anyhow::{Context, Result, ensure};
use std::{io::Cursor, path::Path, process::Command, time::Duration};
use zip::{CompressionMethod, HasZipMetadata, unstable::read::ZipIterable};

pub(super) fn zip(source: &Path, bytes: &[u8]) -> Result<(String, Vec<u8>)> {
    archive::classic_directory(bytes)?;
    // Enumerate entries instead of indexing by name. Two equal names
    // still constitute two payloads. Never extract to the filesystem.
    let mut directory = ZipIterable::try_new(Cursor::new(bytes), Default::default())?
        .enforce_header_consistency(true);
    let mut payload = None;
    for entry in directory.files()? {
        let entry = entry?;
        if entry.is_dir() {
            continue;
        }
        ensure!(
            entry.is_file()
                && !entry.encrypted()
                && payload.is_none()
                && (1..=LIMIT as u64).contains(&entry.size()),
            "expected one bounded ZIP file"
        );
        payload = Some(entry);
    }
    let entry = payload.context("empty ZIP")?;
    let suffix = extension(&entry.name()?)?;
    let offset = entry.get_metadata().data_start(&mut Cursor::new(bytes))?;
    let end = offset
        .checked_add(entry.compressed_size())
        .filter(|&end| end <= bytes.len() as u64)
        .context("invalid ZIP range")?;
    let encoded = &bytes[offset as usize..end as usize];
    let size = entry.size() as usize;
    let output = match entry.compression() {
        method @ (CompressionMethod::Stored | CompressionMethod::Deflated) => archive::decode(
            encoded,
            method == CompressionMethod::Deflated,
            size,
            entry.crc32(),
        )?,
        // Preserve support for less common ZIP codecs without enabling
        // extra dependencies in the emulator's shared ZIP crate.
        CompressionMethod::BZIP2 | CompressionMethod::LZMA => {
            let data = run_7z(source, &["x", "-tzip", "-so", "-p-"], size)?;
            ensure!(
                data.len() == size && crc32fast::hash(&data) == entry.crc32(),
                "invalid ZIP payload"
            );
            data
        }
        _ => anyhow::bail!("unsupported ZIP compression"),
    };
    Ok((suffix, output))
}

fn run_7z(source: &Path, args: &[&str], limit: usize) -> Result<Vec<u8>> {
    let exe = which::which("7zz")
        .or_else(|_| which::which("7z"))
        .context("install 7-Zip for this input")?;
    let mut cmd = Command::new(exe);
    cmd.args(args)
        .arg(source)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("LANG", "C.UTF-8");
    let bytes = process::pipe(&mut cmd, None, limit, Duration::from_secs(60))
        .context("7-Zip command failed")?;
    ensure!(!bytes.is_empty(), "empty 7-Zip response");
    Ok(bytes)
}

pub(super) fn seven(source: &Path) -> Result<(String, Vec<u8>)> {
    let bytes = run_7z(source, &["l", "-t7z", "-slt", "-ba", "-p-"], 65536)?;
    let listing = std::str::from_utf8(&bytes)
        .context("invalid 7-Zip listing")?
        .replace("\r\n", "\n");
    let mut files = listing.split("\n\n").filter(|entry| {
        !entry.trim().is_empty() && !entry.lines().any(|line| line.starts_with("Attributes = D"))
    });
    let entry = files.next().context("expected one 7z file")?;
    ensure!(files.next().is_none(), "expected one 7z file");
    let name = entry
        .lines()
        .next()
        .and_then(|line| line.strip_prefix("Path = "))
        .context("invalid 7-Zip entry")?;
    let size = entry
        .lines()
        .find_map(|line| line.strip_prefix("Size = "))
        .and_then(|size| size.parse::<usize>().ok())
        .filter(|n| (1..=LIMIT).contains(n))
        .context("expected one bounded 7z file")?;
    let data = run_7z(source, &["x", "-t7z", "-so", "-p-"], size)?;
    ensure!(data.len() == size, "7-Zip member size mismatch");
    Ok((extension(name)?, data))
}
