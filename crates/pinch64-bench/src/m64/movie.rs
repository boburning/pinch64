// SPDX-License-Identifier: GPL-3.0-or-later

//! The whole M64 is pinned, including padding after the declared samples.
//! Only a bounded prefix of complete port-one words is interpreted.

use super::{LIMIT, Word};
use anyhow::{Context, Result, ensure};
use pinch64_artifacts::{digest, hash_hex, read_input};
use serde_json::{Value, json};
use std::{io::Cursor, path::Path};

const MAX_SIZE: usize = 4 * 1024 * 1024;
const HEADER: usize = 1024;

pub(super) struct Movie {
    pub bytes: Vec<u8>,
    pub samples: Vec<Word>,
    pub information: Value,
}

fn short(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(bytes[offset..offset + 2].try_into().unwrap())
}
fn word(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

/// TAS submissions use a single flat member. Bound the central directory
/// before enumeration, then use zip's filename decoder and metadata. Check
/// both headers and the exact end of the deflate stream, since a ZIP reader
/// may return only the advertised bytes even when the stream encodes more.
fn unpack(data: Vec<u8>) -> Result<(Vec<u8>, Value)> {
    if data.starts_with(b"M64\x1a") {
        return Ok((data, json!({})));
    }
    ensure!(
        data.len() >= 98 && data.starts_with(b"PK\x03\x04"),
        "expected M64 or single-file ZIP"
    );
    let end = &data[data.len() - 22..];
    let central_size = word(end, 12) as usize;
    let offset = word(end, 16) as usize;
    ensure!(
        end[..12] == *b"PK\x05\x06\0\0\0\0\x01\0\x01\0"
            && short(end, 20) == 0
            && (46..=4096).contains(&central_size)
            && offset >= 30
            && offset.checked_add(central_size) == Some(data.len() - 22),
        "expected one ZIP member without comments"
    );
    let central = &data[offset..offset + central_size];
    let name_len = short(&data, 26) as usize;
    let start = 30 + name_len;
    let flags = short(&data, 6);
    let method = short(&data, 8);
    let compressed = word(&data, 18) as usize;
    let actual = word(&data, 22) as usize;
    let attributes = word(central, 38);
    ensure!(
        flags & !0x800 == 0
            && matches!(method, 0 | 8)
            && matches!(attributes >> 28, 0 | 8)
            && attributes & 16 == 0
            && (HEADER..=MAX_SIZE).contains(&actual),
        "unsupported ZIP member, flags, compression or size"
    );
    ensure!(
        short(&data, 28) == 0
            && central_size == 46 + name_len
            && start.checked_add(compressed) == Some(offset)
            && central.starts_with(b"PK\x01\x02")
            && central[8..12] == data[6..10]
            && central[16..30] == data[14..28]
            && central[30..36] == [0; 6]
            && word(central, 42) == 0
            && central[46..] == data[30..start],
        "inconsistent ZIP headers"
    );
    crate::archive::classic_directory(&data)?;
    let archive = zip::ZipArchive::new(Cursor::new(&data)).context("invalid ZIP directory")?;
    ensure!(archive.len() == 1, "expected one ZIP member");
    let entry = archive.by_index_data(0).context("invalid ZIP member")?;
    let name = entry.name().context("invalid ZIP member name")?;
    ensure!(
        entry.name_raw() == &data[30..start]
            && name.to_ascii_lowercase().ends_with(".m64")
            && !name.contains(['/', '\\', ':'])
            && crate::printable(&name),
        "unsupported ZIP member name"
    );
    let raw = crate::archive::decode(&data[start..offset], method == 8, actual, entry.crc32())?;
    Ok((raw, json!({"zip_sha256":digest(&data),"member":name})))
}

pub(super) fn text(data: &[u8]) -> &[u8] {
    data.split(|&b| b == 0).next().unwrap().trim_ascii()
}

pub(super) fn inspect(path: &Path, pin: Option<&str>) -> Result<Movie> {
    parse(read_input(path, MAX_SIZE)?, pin)
}

pub(super) fn parse(data: Vec<u8>, pin: Option<&str>) -> Result<Movie> {
    let (data, mut information) = unpack(data)?;
    let hash = digest(&data);
    ensure!(pin.is_none_or(|pin| pin == hash), "wrong whole M64 SHA-256");
    ensure!(
        data.len() >= HEADER && data.starts_with(b"M64\x1a\x03\0\0\0"),
        "expected M64 version 3"
    );
    let count = word(&data, 24) as usize;
    ensure!(
        data[20..24] == [60, 1, 0, 0]
            && word(&data, 28) == 2
            && word(&data, 32) == 1
            && data[36..196].iter().chain(&data[234..290]).all(|b| *b == 0),
        "need 60 Hz power-on, port one only, no Pak or extensions"
    );
    let plugin = text(&data[418..482]);
    ensure!(
        matches!(
            plugin,
            b"TAS Input Plugin 0.6" | b"N-Rage\x60s Direct-Input8 1.60"
        ),
        "unverified input plugin"
    );
    let (words, partial) = data[HEADER..].as_chunks::<4>();
    ensure!(
        count > 0 && count <= words.len() && partial.is_empty(),
        "invalid declared sample count or partial word"
    );
    let samples = words[..count.min(LIMIT)].to_vec();
    for (index, word) in samples.iter().enumerate() {
        ensure!(
            word[1] & 0xc0 == 0,
            "unsupported event or reserved button at sample {index}"
        );
    }
    let title: String = text(&data[196..228])
        .iter()
        .map(|&b| if b.is_ascii() { b as char } else { '�' })
        .collect();
    let details = json!({
        "movie_sha256":hash, "declared":count, "trailing_bytes":4*(words.len()-count),
        "samples":samples.len(), "prefix_sha256":digest(samples.as_flattened()),
        "vis":word(&data,12), "rate":60, "controllers":1, "start":2, "flags":1,
        "plugin":std::str::from_utf8(plugin).unwrap(),
        "author":String::from_utf8_lossy(text(&data[546..768])),
        "title":title,"crc":hash_hex(data[228..232].iter().copied()),"country":short(&data,232),
    });
    information
        .as_object_mut()
        .unwrap()
        .extend(details.as_object().unwrap().clone());
    Ok(Movie {
        bytes: data,
        samples,
        information,
    })
}
