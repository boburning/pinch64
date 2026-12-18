// SPDX-License-Identifier: GPL-3.0-or-later

//! Code line versions that a clean code replay reproduced, written as a
//! file, and a check of a later run's fetched lines against such a file.
//!
//! The file lists each fetched 32-byte line version whose eight words the
//! replayed range wrote and the replay reproduced, by physical line, SHA-256
//! of the line and guest time of its first fetch. A line that the range
//! rewrites with other code is a separate version, so one address can list
//! several. The file holds digests, addresses and times, not game bytes.
//!
//! The check is diagnostic: it runs after the last request and never
//! changes execution. It rejects the whole file, with a reason, when the
//! file is absent or unreadable, is not this format and version, names
//! another image, or lists a malformed, duplicate or conflicting version.
//! Otherwise it classifies each fetched line version of the run as verified
//! (listed), changed (its line is listed with other bytes only) or not
//! covered.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;

const FORMAT: &str = "pinch64-code-replay";
const VERSION: u32 = 1;
const LINE_BYTES: u32 = 32;
const WORDS: u8 = 8;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct File {
    format: String,
    version: u32,
    image_sha256: String,
    /// The replayed PC range, START and exclusive END.
    range: [String; 2],
    lines: Vec<LineVersion>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct LineVersion {
    physical: String,
    sha256: String,
    first_fetch_ticks: u64,
}

fn hex32(value: u32) -> String {
    format!("0x{value:08x}")
}

fn line_sha256(bytes: &[u8]) -> String {
    pinch64_host::sha256_hex(bytes)
}

/// The file for a replay of `range` on the image with `image_sha256`, and
/// how many lines it lists and leaves out because the replay reproduced only
/// some of their words. Refused unless the replay is clean: nothing dropped,
/// no mismatch and every captured step replayed.
pub(super) fn export(
    replay: &pinch64_core::CodeReplay,
    image_sha256: &str,
    range: &std::ops::Range<u32>,
) -> Result<(String, usize, usize), String> {
    if replay.dropped != 0
        || replay.exit_mismatches != 0
        || replay.register_mismatches != 0
        || replay.captured_steps != replay.replayed_steps
    {
        return Err(
            "the replay is not clean (dropped entries, mismatches or missing steps)".into(),
        );
    }
    let (full, partial): (Vec<&pinch64_core::ReplayedLine>, Vec<_>) = replay
        .lines
        .iter()
        .partition(|line| line.words_checked == WORDS && line.words_matched == WORDS);
    let file = File {
        format: FORMAT.into(),
        version: VERSION,
        image_sha256: image_sha256.into(),
        range: [hex32(range.start), hex32(range.end)],
        lines: full
            .iter()
            .map(|line| LineVersion {
                physical: hex32(line.physical.0),
                sha256: line_sha256(&line.bytes),
                first_fetch_ticks: line.at.ticks(),
            })
            .collect(),
    };
    let text = serde_json::to_string_pretty(&file).expect("serializable");
    Ok((text, full.len(), partial.len()))
}

/// The listed versions by physical line, or why the file is rejected.
fn validate(text: &str, image_sha256: &str) -> Result<BTreeMap<u32, BTreeSet<String>>, String> {
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|error| format!("malformed: {error}"))?;
    if value.get("format").and_then(|v| v.as_str()) != Some(FORMAT) {
        return Err("not a code replay file".into());
    }
    if value.get("version").and_then(|v| v.as_u64()) != Some(VERSION.into()) {
        return Err("unsupported version".into());
    }
    let file: File =
        serde_json::from_value(value).map_err(|error| format!("malformed: {error}"))?;
    if file.image_sha256 != image_sha256 {
        return Err("written for another image".into());
    }
    let mut versions: BTreeMap<u32, BTreeSet<String>> = BTreeMap::new();
    let mut fetches = HashSet::new();
    for line in &file.lines {
        let physical = line
            .physical
            .strip_prefix("0x")
            .filter(|digits| digits.len() == 8)
            .and_then(|digits| u32::from_str_radix(digits, 16).ok())
            .filter(|physical| physical % LINE_BYTES == 0)
            .ok_or_else(|| format!("malformed line address {:?}", line.physical))?;
        let digest = &line.sha256;
        if digest.len() != 64
            || !digest
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err(format!("malformed digest for line {}", line.physical));
        }
        if !versions.entry(physical).or_default().insert(digest.clone()) {
            return Err(format!("duplicate version of line {}", line.physical));
        }
        // One line holds one version at a time.
        if !fetches.insert((physical, line.first_fetch_ticks)) {
            return Err(format!(
                "conflicting versions of line {} at one time",
                line.physical
            ));
        }
    }
    Ok(versions)
}

/// Check the fetched lines of `record` against the file at `path`.
pub(super) fn verify(
    path: &Path,
    image_sha256: &str,
    record: &pinch64_core::CodeRecord,
) -> serde_json::Value {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return rejected("absent".into());
        }
        Err(error) => return rejected(format!("unreadable: {error}")),
    };
    let versions = match validate(&text, image_sha256) {
        Ok(versions) => versions,
        Err(reason) => return rejected(reason),
    };
    let (mut verified, mut changed, mut uncovered) = (0_u64, 0_u64, 0_u64);
    let mut seen = HashSet::new();
    for line in &record.lines {
        let physical = line.physical.0;
        match versions.get(&physical) {
            None => uncovered += 1,
            Some(listed) => {
                let digest = line_sha256(&line.bytes);
                if listed.contains(&digest) {
                    verified += 1;
                    seen.insert((physical, digest));
                } else {
                    changed += 1;
                }
            }
        }
    }
    let listed: usize = versions.values().map(BTreeSet::len).sum();
    let mut reused = BTreeMap::<u32, usize>::new();
    for &(physical, _) in &seen {
        *reused.entry(physical).or_default() += 1;
    }
    serde_json::json!({
        "status": "accepted",
        "listed_versions": listed,
        "listed_lines": versions.len(),
        "fetched_versions": record.lines.len(),
        "verified": verified,
        "changed": changed,
        "uncovered": uncovered,
        "listed_seen": seen.len(),
        "reused_lines": reused.values().filter(|&&count| count > 1).count(),
    })
}

fn rejected(reason: String) -> serde_json::Value {
    serde_json::json!({ "status": "rejected", "reason": reason })
}

#[cfg(test)]
mod tests {
    use super::*;

    const IMAGE: &str = "ab";

    fn file(lines: &str) -> String {
        format!(
            r#"{{"format":"{FORMAT}","version":1,"image_sha256":"{IMAGE}","range":["0x80000000","0x80000100"],"lines":[{lines}]}}"#
        )
    }

    fn entry(physical: &str, digest: char, ticks: u64) -> String {
        let digest: String = std::iter::repeat_n(digest, 64).collect();
        format!(r#"{{"physical":"{physical}","sha256":"{digest}","first_fetch_ticks":{ticks}}}"#)
    }

    #[test]
    fn a_valid_file_lists_each_version_of_a_reused_line() {
        let text = file(&[entry("0x00001000", 'a', 1), entry("0x00001000", 'b', 9)].join(","));
        let versions = validate(&text, IMAGE).unwrap();
        assert_eq!(versions[&0x1000].len(), 2);
    }

    #[test]
    fn invalid_files_are_rejected_with_a_reason() {
        let cases = [
            ("{".to_string(), "malformed"),
            (file("").replace(FORMAT, "other"), "not a code replay file"),
            (
                file("").replace("\"version\":1", "\"version\":2"),
                "unsupported version",
            ),
            (file("").replace(IMAGE, "cd"), "written for another image"),
            (file(&entry("0x00001004", 'a', 1)), "malformed line address"),
            (file(&entry("0x1000", 'a', 1)), "malformed line address"),
            (file(&entry("0x00001000", 'A', 1)), "malformed digest"),
            (
                file(&[entry("0x00001000", 'a', 1), entry("0x00001000", 'a', 5)].join(",")),
                "duplicate version",
            ),
            (
                file(&[entry("0x00001000", 'a', 1), entry("0x00001000", 'b', 1)].join(",")),
                "conflicting versions",
            ),
            (
                file("").replace("\"lines\"", "\"extra\":0,\"lines\""),
                "malformed",
            ),
        ];
        for (text, reason) in cases {
            let error = validate(&text, IMAGE).unwrap_err();
            assert!(error.starts_with(reason), "{error} for {text}");
        }
    }
}
