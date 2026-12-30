// SPDX-License-Identifier: GPL-3.0-or-later

//! The same DAT identities drive private cartridge surveys and the public
//! compatibility catalog. Publication-only associations never alter these
//! rows or imply verification of private inputs.

#![forbid(unsafe_code)]

pub mod publication;

use anyhow::{Context, Result, ensure};
use pinch64_artifacts::{digest, lower_hex, parse_json};
use roxmltree::{Document, Node};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

pub const SYSTEM: &str = "Nintendo - Nintendo 64 (BigEndian)";
const FILE: &str = "n64-big-endian.dat";

/// Identity subset. The checked-in manifest also retains the original export
/// settings and source terms for review.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Manifest {
    pub system_id: String,
    pub name: String,
    pub version: String,
    pub file: String,
    pub sha256: String,
}

/// Preserve archive and parent IDs as text, including leading zeroes.
/// Empty fields represent absent attributes, including a missing SHA-256.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Row {
    pub id: String,
    pub name: String,
    pub parent: String,
    pub filename: String,
    pub size: String,
    pub serial: String,
    pub status: String,
    pub categories: String,
    pub crc: String,
    pub md5: String,
    pub sha1: String,
    pub sha256: String,
}

fn digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

fn parse_row(game: Node<'_, '_>) -> Result<Row> {
    let id = game.attribute("id").unwrap_or_default();
    let parent = game.attribute("cloneofid").unwrap_or_default();
    ensure!(
        digits(id) && (parent.is_empty() || digits(parent)),
        "Invalid archive or parent ID"
    );
    let mut files = game.children().filter(|n| n.has_tag_name("rom"));
    let rom = files
        .next()
        .with_context(|| format!("Missing file for archive {id}"))?;
    ensure!(files.next().is_none(), "Expected one file in archive {id}");
    let name = game.attribute("name").unwrap_or_default();
    let filename = rom.attribute("name").unwrap_or_default();
    let size = rom.attribute("size").unwrap_or_default();
    ensure!(
        !name.trim().is_empty()
            && !filename.trim().is_empty()
            && digits(size)
            && !size.starts_with('0'),
        "Missing name, filename or invalid size in archive {id}"
    );
    let status = rom.attribute("status").unwrap_or_default();
    ensure!(
        matches!(status, "" | "verified" | "baddump"),
        "Review unknown dump status in archive {id}"
    );
    let checksum = |field: &str, len: usize| -> Result<String> {
        let value = rom
            .attribute(field)
            .unwrap_or_default()
            .to_ascii_lowercase();
        ensure!(
            value.len() == len && lower_hex(&value),
            "Invalid {field} in archive {id}"
        );
        Ok(value)
    };
    Ok(Row {
        id: id.into(),
        name: name.into(),
        parent: parent.into(),
        filename: filename.into(),
        size: size.into(),
        serial: rom.attribute("serial").unwrap_or_default().into(),
        status: status.into(),
        categories: game
            .children()
            .filter(|n| n.has_tag_name("category"))
            .map(|n| n.text().unwrap_or_default())
            .collect::<Vec<_>>()
            .join("; "),
        crc: checksum("crc", 8)?,
        md5: checksum("md5", 32)?,
        sha1: checksum("sha1", 40)?,
        sha256: if rom.has_attribute("sha256") {
            checksum("sha256", 64)?
        } else {
            String::new()
        },
    })
}

/// Validate one unpacked No-Intro BigEndian export without consulting any
/// other export, the compatibility inventory, the network or local images.
pub fn parse_dat(data: &[u8]) -> Result<(String, Vec<Row>)> {
    let document = Document::parse(std::str::from_utf8(data).context("DAT must be UTF-8")?)
        .context("Invalid DAT XML")?;
    let root = document.root_element();
    let mut headers = root.children().filter(|n| n.has_tag_name("header"));
    let header = headers.next().context("Missing DAT header")?;
    ensure!(
        root.has_tag_name("datafile") && headers.next().is_none(),
        "Expected one DAT header"
    );
    let value = |key: &str| -> Result<&str> {
        let mut values = header.children().filter(|n| n.has_tag_name(key));
        let value = values
            .next()
            .and_then(|n| n.text())
            .with_context(|| format!("Missing DAT {key}"))?;
        ensure!(values.next().is_none(), "Duplicate DAT {key}");
        Ok(value)
    };
    let version = value("version")?;
    ensure!(
        value("id")? == "24"
            && value("name")? == SYSTEM
            && version
                .split_once('-')
                .is_some_and(|(day, clock)| day.len() == 8
                    && clock.len() == 6
                    && digits(day)
                    && digits(clock)),
        "Expected a versioned No-Intro Nintendo 64 BigEndian DAT (system 24)"
    );
    let mut rows = Vec::new();
    for game in root.children().filter(Node::is_element) {
        if game == header {
            continue;
        }
        ensure!(game.has_tag_name("game"), "Unsupported DAT structure");
        rows.push(parse_row(game)?);
    }
    ensure!(!rows.is_empty(), "Empty DAT");
    {
        let mut ids = HashSet::new();
        let mut known_bad = HashMap::new();
        let mut content = HashMap::new();
        for row in &rows {
            ensure!(ids.insert(&row.id), "Duplicate archive ID {}", row.id);
            // The survey rejects bad bytes by SHA-1 even if an alias lacks SHA-256.
            let bad = row.status == "baddump";
            ensure!(
                *known_bad.entry(&row.sha1).or_insert(bad) == bad,
                "Conflicting bad dump status for the same SHA-1 in archive {}",
                row.id
            );
            if !row.sha256.is_empty() {
                let signature = (&row.size, &row.crc, &row.md5, &row.sha1);
                ensure!(
                    *content.entry(&row.sha256).or_insert(signature) == signature,
                    "Conflicting checksums for the same SHA-256 in archive {}",
                    row.id
                );
            }
        }
    }
    rows.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
    Ok((version.to_owned(), rows))
}

/// Check the exact bytes before trusting the pinned export. The manifest
/// cannot point this reader at another path.
pub fn load_catalog(root: &Path) -> Result<(Manifest, Vec<Row>)> {
    let folder = root.join("site/catalog");
    let manifest: Manifest =
        serde_json::from_value(parse_json(&fs::read(folder.join("manifest.json"))?)?)
            .context("Invalid site/catalog/manifest.json")?;
    let data = fs::read(folder.join(FILE))?;
    ensure!(
        digest(&data) == manifest.sha256,
        "DAT checksum disagrees with site/catalog/manifest.json"
    );
    let (version, rows) = parse_dat(&data)?;
    ensure!(
        version == manifest.version
            && manifest.system_id == "24"
            && manifest.name == SYSTEM
            && manifest.file == FILE,
        "DAT identity disagrees with site/catalog/manifest.json"
    );
    Ok((manifest, rows))
}

#[cfg(test)]
mod tests;
