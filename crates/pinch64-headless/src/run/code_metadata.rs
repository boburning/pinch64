// SPDX-License-Identifier: GPL-3.0-or-later

//! Code line versions that a clean code replay reproduced, written as a
//! file, and a check of a later run's fetched lines against such a file.
//!
//! The file lists each fetched 32-byte line version whose eight words the
//! replayed range wrote and the replay reproduced, by physical line, SHA-256
//! of the line and guest time of its first fetch, in order of that time. A
//! line that the range rewrites with other code is a separate version, so
//! one address can list several. The file holds digests, addresses and
//! times, not game bytes, but it fingerprints a private image.
//!
//! The check is diagnostic: it runs after the last request and never
//! changes execution. It rejects the whole file, with a reason, when the
//! file is absent, unreadable, too large or malformed, is not this format
//! and version, names another image, has an invalid range, or lists a
//! malformed, duplicate or out-of-order version. Otherwise it classifies
//! each distinct fetched line version (line and bytes) of the run as
//! verified (listed), changed (its line is listed, but not with these bytes,
//! such as contents before the range wrote it) or not covered. The listed
//! times are informational: the check does not verify when a version was
//! loaded or replaced, so it cannot detect a version used outside its
//! lifetime, and the record lists each version once, at its first fetch.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;

const FORMAT: &str = "pinch64-code-replay";
const VERSION: u32 = 1;
const LINE_BYTES: u32 = 32;
const WORDS: u8 = 8;
/// Larger than any file `export` writes for a record within its limit.
const READ_LIMIT: u64 = 256 << 20;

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
    let (mut full, partial): (Vec<&pinch64_core::ReplayedLine>, Vec<_>) = replay
        .lines
        .iter()
        .partition(|line| line.words_checked == WORDS && line.words_matched == WORDS);
    // The record keeps one entry per bytes and store attribution, so the
    // same version can appear twice; keep its earliest fetch.
    full.sort_by_key(|line| (line.at, line.physical.0));
    let mut listed = HashSet::new();
    full.retain(|line| listed.insert((line.physical.0, line.bytes)));
    let partial: HashSet<_> = partial
        .iter()
        .map(|line| (line.physical.0, line.bytes))
        .filter(|version| !listed.contains(version))
        .collect();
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
    // Two versions of one line first fetched at one time (possible only
    // across a restore) cannot be listed.
    validate(&text, image_sha256)?;
    Ok((text, full.len(), partial.len()))
}

fn lower_hex_digits(text: &str, digits: usize) -> bool {
    text.len() == digits && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// `0x` and eight lowercase hex digits, as `export` writes them.
fn parse_hex32(text: &str) -> Option<u32> {
    let digits = text.strip_prefix("0x").filter(|d| lower_hex_digits(d, 8))?;
    u32::from_str_radix(digits, 16).ok()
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
    // Parse the text itself, so a repeated key is malformed.
    let file: File = serde_json::from_str(text).map_err(|error| format!("malformed: {error}"))?;
    if file.image_sha256 != image_sha256 {
        return Err("written for another image".into());
    }
    match file.range.each_ref().map(|end| parse_hex32(end)) {
        [Some(start), Some(end)] if start < end && start % 4 == 0 && end % 4 == 0 => {}
        _ => return Err("malformed range".into()),
    }
    let mut versions: BTreeMap<u32, BTreeSet<String>> = BTreeMap::new();
    let mut previous = None;
    for line in &file.lines {
        let physical = parse_hex32(&line.physical)
            .filter(|physical| physical % LINE_BYTES == 0)
            .ok_or_else(|| format!("malformed line address {:?}", line.physical))?;
        if !lower_hex_digits(&line.sha256, 64) {
            return Err(format!("malformed digest for line {}", line.physical));
        }
        if !versions
            .entry(physical)
            .or_default()
            .insert(line.sha256.clone())
        {
            return Err(format!("duplicate version of line {}", line.physical));
        }
        // Export lists versions by first fetch, then line. One line holds
        // one version at a time, so equal keys conflict.
        let key = (line.first_fetch_ticks, physical);
        if previous.is_some_and(|previous| previous >= key) {
            return Err(format!("line {} is out of order", line.physical));
        }
        previous = Some(key);
    }
    Ok(versions)
}

/// Check the fetched lines of `record` against the file at `path`.
pub(super) fn verify(
    path: &Path,
    image_sha256: &str,
    record: &pinch64_core::CodeRecord,
) -> serde_json::Value {
    if !path.try_exists().unwrap_or(true) {
        return rejected("absent".into());
    }
    let text = match crate::case::read_bounded(path, READ_LIMIT, "--code-verify file") {
        Ok(bytes) => match String::from_utf8(bytes) {
            Ok(text) => text,
            Err(_) => return rejected("malformed: not UTF-8".into()),
        },
        Err(error) => return rejected(format!("unreadable: {error}")),
    };
    let versions = match validate(&text, image_sha256) {
        Ok(versions) => versions,
        Err(reason) => return rejected(reason),
    };
    // The record can list one version under several store attributions.
    let fetched: BTreeSet<(u32, String)> = record
        .lines
        .iter()
        .map(|line| (line.physical.0, line_sha256(&line.bytes)))
        .collect();
    let (mut verified, mut changed, mut uncovered) = (0_u64, 0_u64, 0_u64);
    let mut reused = BTreeMap::<u32, usize>::new();
    for (physical, digest) in &fetched {
        match versions.get(physical) {
            None => uncovered += 1,
            Some(listed) if listed.contains(digest) => {
                verified += 1;
                *reused.entry(*physical).or_default() += 1;
            }
            Some(_) => changed += 1,
        }
    }
    let listed: usize = versions.values().map(BTreeSet::len).sum();
    serde_json::json!({
        "status": "accepted",
        "listed_versions": listed,
        "listed_lines": versions.len(),
        "fetched_versions": fetched.len(),
        "record_dropped": record.dropped,
        "verified": verified,
        "changed": changed,
        "uncovered": uncovered,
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
    fn export_lists_a_version_once_under_any_store_attribution() {
        let line = |at, byte| pinch64_core::ReplayedLine {
            at: pinch64_core::GuestTime::from_ticks(at),
            physical: pinch64_core::PhysicalAddress(0x1000),
            bytes: [byte; 32],
            words_checked: 8,
            words_matched: 8,
        };
        let replay = pinch64_core::CodeReplay {
            lines: vec![line(5, 1), line(3, 2), line(7, 1)],
            ..Default::default()
        };
        let range = 0x8000_0000..0x8000_0100;
        let (text, listed, partial) = export(&replay, IMAGE, &range).unwrap();
        assert_eq!((listed, partial), (2, 0));
        let file: File = serde_json::from_str(&text).unwrap();
        let ticks: Vec<_> = file.lines.iter().map(|l| l.first_fetch_ticks).collect();
        assert_eq!(ticks, [3, 5]);
        assert_eq!(validate(&text, IMAGE).unwrap()[&0x1000].len(), 2);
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
                "line 0x00001000 is out of order",
            ),
            (
                file(&[entry("0x00001000", 'a', 5), entry("0x00002000", 'b', 1)].join(",")),
                "line 0x00002000 is out of order",
            ),
            (file(&entry("0x+0001000", 'a', 1)), "malformed line address"),
            (file(&entry("0x0000ABC0", 'a', 1)), "malformed line address"),
            (
                file("").replace("\"0x80000100\"", "\"zz\""),
                "malformed range",
            ),
            (
                file("").replace("\"0x80000100\"", "\"0x80000000\""),
                "malformed range",
            ),
            (
                file("").replacen('{', "{\"image_sha256\":\"cd\",", 1),
                "malformed",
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
