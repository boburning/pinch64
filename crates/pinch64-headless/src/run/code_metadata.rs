// SPDX-License-Identifier: GPL-3.0-or-later

//! Code line versions verified by a clean code replay or against the
//! cartridge image, written as a file, and a check of a later run's fetched
//! lines against such a file.
//!
//! The file lists each fetched 32-byte line version whose eight words are
//! verified, by physical line and SHA-256 of the line. A version is
//! verified by the replay when the replayed range wrote all eight words and
//! the replay reproduced them, or by the image when each word still held
//! the bytes a cartridge ROM copy put there and the image holds them (the
//! record's `rom`). A version that is both is marked as verified by the
//! replay. A line that is rewritten with other code is a separate version,
//! so one address can list several. Each version also lists its lifetimes
//! and the versions it replaced. A lifetime runs from a fill that changed
//! the line to this version until the next fill that changed it again, or
//! has no end when the run ended first or a restore intervened. A line that
//! returns to an earlier version starts another lifetime of that version.
//! The replaced versions are the digests of the line's previous fill, for
//! each such change in the run, listed or not. The file holds digests,
//! addresses and guest times, not game bytes, but it fingerprints a private
//! image.
//!
//! The check is diagnostic: it runs after the last request and never
//! changes execution. It rejects the whole file, with a reason, when the
//! file is absent, unreadable, too large or malformed, is not this format
//! and version, names another image, has an invalid range, or lists a
//! malformed, duplicate or out-of-order version, or lifetimes of one line
//! that overlap. Otherwise it classifies each distinct fetched line version
//! (line and bytes) of the run as:
//!
//! - verified: listed, and each judged change of the line to it replaced
//!   a version the file lists it as replacing;
//! - outside lifetime: listed, but the run changed the line to it from a
//!   version the file never saw it replace;
//! - changed: its line is listed, but not with these bytes, such as
//!   contents before the range wrote it;
//! - not covered.
//!
//! A change with no earlier fill of the line since recording began or the
//! last restore cannot be judged and is counted apart. A verified version
//! with no judged change is verified by its bytes alone, and is also
//! counted as such. Each change is judged by the version it replaced:
//! neither guest times, which other input can shift, nor the sequence or
//! number of changes are compared, so lifetime times are informational.
//! A lifetime is the span in which a version was the physical line's last
//! fill. It does not show that the version stayed in the cache or ran: a
//! line cached under another virtual alias, or made valid without a fill
//! (a restore or `CACHE Index Store Tag`), is not seen.

use pinch64_core::{CodeRecord, LineChange};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

const FORMAT: &str = "pinch64-code-replay";
const VERSION: u32 = 3;
const LINE_BYTES: u32 = 32;
const WORDS: u8 = 8;
/// A successful export must fit the verifier's input budget.
const READ_LIMIT: u64 = 256 << 20;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct File {
    format: String,
    version: u32,
    image_sha256: String,
    /// The replayed PC range, START and exclusive END, if a replay ran.
    range: Option<[String; 2]>,
    lines: Vec<LineVersion>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct LineVersion {
    physical: String,
    sha256: String,
    /// `replay` or `image`.
    verified_by: String,
    /// Guest ticks from each change to this version to the next change of
    /// the line, if known, in order.
    lifetimes: Vec<(u64, Option<u64>)>,
    /// Digests of the versions this one replaced, in ascending order.
    replaced: Vec<String>,
}

/// A listed version as `verify` uses it.
#[derive(Debug)]
struct Listed {
    replaced: BTreeSet<String>,
}

fn hex32(value: u32) -> String {
    format!("0x{value:08x}")
}

fn line_sha256(bytes: &[u8]) -> String {
    pinch64_host::sha256_hex(bytes)
}

/// What `export` listed.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct Counts {
    /// Versions verified by the replay.
    pub replay: usize,
    /// Versions verified by the image only.
    pub image: usize,
    /// Versions the replay reproduced only in part and the image did not
    /// verify, which are left out.
    pub partial: usize,
    /// Versions the replay reproduced only in part, whatever the image.
    pub replay_partial: usize,
}

impl Counts {
    /// The replay's own counts, as `code_replay.out` has reported them
    /// since format 1.
    pub(super) fn replay_json(self) -> serde_json::Value {
        serde_json::json!({
            "listed_versions": self.replay,
            "partial_versions": self.replay_partial,
        })
    }

    pub(super) fn to_json(self) -> serde_json::Value {
        serde_json::json!({
            "listed_versions": self.replay + self.image,
            "replay_versions": self.replay,
            "image_versions": self.image,
            "partial_versions": self.partial,
        })
    }
}

/// The file for the image with `image_sha256`, listing what the replay of a
/// range verified, if one ran, and what the record verified against the
/// image. Refused unless the replay and the record are clean: nothing
/// dropped, no mismatch and every captured step replayed.
pub(super) fn export(
    replay: Option<(&pinch64_core::CodeReplay, &std::ops::Range<u32>)>,
    record: &CodeRecord,
    image_sha256: &str,
) -> Result<(String, Counts), String> {
    if record.dropped != 0 {
        return Err("the record dropped entries".into());
    }
    let mut by_replay = HashSet::new();
    let mut partial = HashSet::new();
    if let Some((replay, _)) = replay {
        if replay.dropped != 0
            || replay.exit_mismatches != 0
            || replay.register_mismatches != 0
            || replay.captured_steps != replay.replayed_steps
        {
            return Err(
                "the replay is not clean (dropped entries, mismatches or missing steps)".into(),
            );
        }
        // The record keeps one entry per bytes and store attribution, so
        // the same version can appear twice.
        for line in &replay.lines {
            let version = (line.physical.0, line.bytes);
            if line.words_checked == WORDS && line.words_matched == WORDS {
                by_replay.insert(version);
            } else {
                partial.insert(version);
            }
        }
    }
    let by_image: HashSet<_> = (record.lines.iter())
        .filter(|line| line.rom.iter().all(Option::is_some))
        .map(|line| (line.physical.0, line.bytes))
        .filter(|version| !by_replay.contains(version))
        .collect();
    partial.retain(|version| !by_replay.contains(version));
    let replay_partial = partial.len();
    partial.retain(|version| !by_image.contains(version));
    let mut versions = HashMap::<_, LineVersion>::new();
    let mut by_line = HashMap::<u32, Vec<&LineChange>>::new();
    for change in &record.changes {
        by_line.entry(change.physical.0).or_default().push(change);
    }
    for changes in by_line.values() {
        for (index, change) in changes.iter().enumerate() {
            let key = (change.physical.0, change.bytes);
            let verified_by = if by_replay.contains(&key) {
                "replay"
            } else if by_image.contains(&key) {
                "image"
            } else {
                continue;
            };
            // The next change ends this lifetime only if it replaced it.
            let end = changes
                .get(index + 1)
                .filter(|next| next.replaced == Some(change.bytes))
                .map(|next| next.at.ticks());
            let version = versions.entry(key).or_insert_with(|| LineVersion {
                physical: hex32(change.physical.0),
                sha256: line_sha256(&change.bytes),
                verified_by: verified_by.into(),
                lifetimes: Vec::new(),
                replaced: Vec::new(),
            });
            version.lifetimes.push((change.at.ticks(), end));
            if let Some(replaced) = change.replaced {
                version.replaced.push(line_sha256(&replaced));
            }
        }
    }
    if versions.len() != by_replay.len() + by_image.len() {
        return Err("a verified version has no recorded change".into());
    }
    let mut lines: Vec<LineVersion> = versions.into_values().collect();
    for version in &mut lines {
        version.lifetimes.sort_unstable();
        version.replaced.sort_unstable();
        version.replaced.dedup();
    }
    lines.sort_by_key(|version| (version.lifetimes[0].0, parse_hex32(&version.physical)));
    let file = File {
        format: FORMAT.into(),
        version: VERSION,
        image_sha256: image_sha256.into(),
        range: replay.map(|(_, range)| [hex32(range.start), hex32(range.end)]),
        lines,
    };
    let text = encode(&file, READ_LIMIT)?;
    drop(file);
    // A restore that steps back across a change can make lifetimes of one
    // line overlap; such a run cannot be listed.
    validate(&text, image_sha256)?;
    let counts = Counts {
        replay: by_replay.len(),
        image: by_image.len(),
        partial: partial.len(),
        replay_partial,
    };
    Ok((text, counts))
}

// Keep ordinary reports easy to inspect. A record can fit both entry
// limits yet exceed the reader's byte budget once it lists predecessors.
fn encode(file: &File, limit: u64) -> Result<String, String> {
    let pretty = serde_json::to_string_pretty(file).expect("serializable");
    if pretty.len() as u64 <= limit {
        return Ok(pretty);
    }
    drop(pretty);
    let compact = serde_json::to_string(file).expect("serializable");
    if compact.len() as u64 > limit {
        return Err(format!(
            "metadata exceeds the {limit}-byte --code-verify read limit"
        ));
    }
    Ok(compact)
}

fn lower_hex_digits(text: &str, digits: usize) -> bool {
    text.len() == digits && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// `0x` and eight lowercase hex digits, as `export` writes them.
fn parse_hex32(text: &str) -> Option<u32> {
    let digits = text.strip_prefix("0x").filter(|d| lower_hex_digits(d, 8))?;
    u32::from_str_radix(digits, 16).ok()
}

/// The listed versions by physical line and digest, or why the file is
/// rejected.
fn validate(
    text: &str,
    image_sha256: &str,
) -> Result<BTreeMap<u32, BTreeMap<String, Listed>>, String> {
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|error| format!("malformed: {error}"))?;
    if value.get("format").and_then(|v| v.as_str()) != Some(FORMAT) {
        return Err("not a code replay file".into());
    }
    if value.get("version").and_then(|v| v.as_u64()) != Some(VERSION.into()) {
        return Err("unsupported version".into());
    }
    // Keep only one parsed copy of a potentially large document at a time.
    drop(value);
    // Parse the text itself, so a repeated key is malformed.
    let file: File = serde_json::from_str(text).map_err(|error| format!("malformed: {error}"))?;
    if file.image_sha256 != image_sha256 {
        return Err("written for another image".into());
    }
    if let Some(range) = &file.range {
        match range.each_ref().map(|end| parse_hex32(end)) {
            [Some(start), Some(end)] if start < end && start % 4 == 0 && end % 4 == 0 => {}
            _ => return Err("malformed range".into()),
        }
    }
    let mut versions: BTreeMap<u32, BTreeMap<String, Listed>> = BTreeMap::new();
    let mut lifetimes: BTreeMap<u32, Vec<(u64, Option<u64>)>> = BTreeMap::new();
    let mut previous = None;
    for line in &file.lines {
        let physical = parse_hex32(&line.physical)
            .filter(|physical| physical % LINE_BYTES == 0)
            .ok_or_else(|| format!("malformed line address {:?}", line.physical))?;
        let name = &line.physical;
        if !lower_hex_digits(&line.sha256, 64) {
            return Err(format!("malformed digest for line {name}"));
        }
        match line.verified_by.as_str() {
            "image" => {}
            "replay" if file.range.is_some() => {}
            _ => return Err(format!("malformed verification for line {name}")),
        }
        let Some(&(first, _)) = line.lifetimes.first() else {
            return Err(format!("line {name} lists a version without a lifetime"));
        };
        if line
            .lifetimes
            .iter()
            .any(|&(start, end)| end.is_some_and(|end| end <= start))
            || !line.lifetimes.is_sorted_by(|a, b| a.0 < b.0)
        {
            return Err(format!("malformed lifetime for line {name}"));
        }
        if line
            .replaced
            .iter()
            .any(|digest| !lower_hex_digits(digest, 64))
            || !line.replaced.is_sorted_by(|a, b| a < b)
            || line.replaced.contains(&line.sha256)
        {
            return Err(format!("malformed replaced versions for line {name}"));
        }
        let listed = Listed {
            replaced: line.replaced.iter().cloned().collect(),
        };
        if versions
            .entry(physical)
            .or_default()
            .insert(line.sha256.clone(), listed)
            .is_some()
        {
            return Err(format!("duplicate version of line {name}"));
        }
        // Export lists versions by first lifetime, then line.
        let key = (first, physical);
        if previous.is_some_and(|previous| previous >= key) {
            return Err(format!("line {name} is out of order"));
        }
        previous = Some(key);
        lifetimes
            .entry(physical)
            .or_default()
            .extend(&line.lifetimes);
    }
    // One line holds one version at a time.
    for (physical, mut spans) in lifetimes {
        spans.sort_unstable();
        for pair in spans.windows(2) {
            let (start, end) = pair[0];
            if start == pair[1].0 || end.is_some_and(|end| end > pair[1].0) {
                return Err(format!("lifetimes of line {} overlap", hex32(physical)));
            }
        }
    }
    Ok(versions)
}

/// Check the fetched lines of `record` against the file at `path`.
pub(super) fn verify(path: &Path, image_sha256: &str, record: &CodeRecord) -> serde_json::Value {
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
    // Changes of the run to a listed version, judged by what they replaced.
    let mut outside = BTreeSet::<(u32, String)>::new();
    let mut judged_versions = BTreeSet::<(u32, String)>::new();
    let (mut judged, mut unjudged) = (0_u64, 0_u64);
    for change in &record.changes {
        let digest = line_sha256(&change.bytes);
        let Some(listed) = versions
            .get(&change.physical.0)
            .and_then(|line| line.get(&digest))
        else {
            continue;
        };
        let Some(replaced) = change.replaced else {
            unjudged += 1;
            continue;
        };
        judged += 1;
        let version = (change.physical.0, digest);
        if !listed.replaced.contains(&line_sha256(&replaced)) {
            outside.insert(version.clone());
        }
        judged_versions.insert(version);
    }
    // The record can list one version under several store attributions.
    let fetched: BTreeSet<(u32, String)> = record
        .lines
        .iter()
        .map(|line| (line.physical.0, line_sha256(&line.bytes)))
        .collect();
    let (mut verified, mut by_bytes, mut out, mut changed, mut uncovered) = (0_u64, 0, 0, 0, 0);
    let mut reused = BTreeMap::<u32, usize>::new();
    for version @ (physical, digest) in &fetched {
        match versions.get(physical) {
            None => uncovered += 1,
            Some(listed) if listed.contains_key(digest) => {
                if outside.contains(version) {
                    out += 1;
                } else {
                    verified += 1;
                    by_bytes += u64::from(!judged_versions.contains(version));
                }
                *reused.entry(*physical).or_default() += 1;
            }
            Some(_) => changed += 1,
        }
    }
    let listed: usize = versions.values().map(BTreeMap::len).sum();
    serde_json::json!({
        "status": "accepted",
        "listed_versions": listed,
        "listed_lines": versions.len(),
        "fetched_versions": fetched.len(),
        "record_dropped": record.dropped,
        "verified": verified,
        "verified_by_bytes": by_bytes,
        "outside_lifetime": out,
        "changed": changed,
        "uncovered": uncovered,
        "changes_judged": judged,
        "changes_unjudged": unjudged,
        "reused_lines": reused.values().filter(|&&count| count > 1).count(),
    })
}

fn rejected(reason: String) -> serde_json::Value {
    serde_json::json!({ "status": "rejected", "reason": reason })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pinch64_core::{GuestTime, PhysicalAddress};

    const IMAGE: &str = "ab";

    fn file(lines: &str) -> String {
        format!(
            r#"{{"format":"{FORMAT}","version":3,"image_sha256":"{IMAGE}","range":["0x80000000","0x80000100"],"lines":[{lines}]}}"#
        )
    }

    fn digest(of: char) -> String {
        std::iter::repeat_n(of, 64).collect()
    }

    /// A version with the given lifetimes (JSON) and replaced digests.
    fn entry(physical: &str, of: char, lifetimes: &str, replaced: &[char]) -> String {
        let replaced: Vec<_> = replaced
            .iter()
            .map(|&c| format!("\"{}\"", digest(c)))
            .collect();
        format!(
            r#"{{"physical":"{physical}","sha256":"{}","verified_by":"replay","lifetimes":{lifetimes},"replaced":[{}]}}"#,
            digest(of),
            replaced.join(",")
        )
    }

    fn change(ticks: u64, bytes: u8, replaced: Option<u8>) -> LineChange {
        LineChange {
            at: GuestTime::from_ticks(ticks),
            physical: PhysicalAddress(0x1000),
            bytes: [bytes; 32],
            replaced: replaced.map(|byte| [byte; 32]),
        }
    }

    fn replayed(at: u64, byte: u8, matched: u8) -> pinch64_core::ReplayedLine {
        pinch64_core::ReplayedLine {
            at: GuestTime::from_ticks(at),
            physical: PhysicalAddress(0x1000),
            bytes: [byte; 32],
            words_checked: 8,
            words_matched: matched,
        }
    }

    /// A record of A (1) → B (2) → A → C (3, partial) → A on one line.
    fn a_b_a() -> (pinch64_core::CodeReplay, CodeRecord) {
        let replay = pinch64_core::CodeReplay {
            lines: vec![replayed(5, 1, 8), replayed(3, 2, 8), replayed(7, 1, 8)]
                .into_iter()
                .chain([replayed(9, 3, 7)])
                .collect(),
            ..Default::default()
        };
        let record = CodeRecord {
            lines: Vec::new(),
            changes: vec![
                change(3, 1, None),
                change(5, 2, Some(1)),
                change(7, 1, Some(2)),
                change(9, 3, Some(1)),
                change(11, 1, Some(3)),
            ],
            ..Default::default()
        };
        (replay, record)
    }

    fn sha(byte: u8) -> String {
        line_sha256(&[byte; 32])
    }

    #[test]
    fn export_lists_each_lifetime_and_replaced_version() {
        let (replay, record) = a_b_a();
        let range = 0x8000_0000..0x8000_0100;
        let (text, counts) = export(Some((&replay, &range)), &record, IMAGE).unwrap();
        let expected = Counts {
            replay: 2,
            image: 0,
            partial: 1,
            replay_partial: 1,
        };
        assert_eq!(counts, expected);
        let file: File = serde_json::from_str(&text).unwrap();
        let lines: Vec<_> = (file.lines.iter())
            .map(|l| (l.sha256.clone(), l.lifetimes.clone(), l.replaced.clone()))
            .collect();
        let mut a_replaced = vec![sha(2), sha(3)];
        a_replaced.sort();
        assert_eq!(
            lines,
            [
                (
                    sha(1),
                    vec![(3, Some(5)), (7, Some(9)), (11, None)],
                    a_replaced
                ),
                (sha(2), vec![(5, Some(7))], vec![sha(1)]),
            ]
        );
    }

    #[test]
    fn export_lists_versions_the_image_verified_with_or_without_a_replay() {
        let (replay, mut record) = a_b_a();
        // A (1) came whole from the image; B (2) has one patched word.
        let from_image = |byte: u8, patched: bool| pinch64_core::CodeLine {
            at: GuestTime::from_ticks(1),
            physical: PhysicalAddress(0x1000),
            bytes: [byte; 32],
            stores: [None; 8],
            rom: std::array::from_fn(|word| (!patched || word != 3).then_some(0x1000_1000)),
        };
        record.lines = vec![
            from_image(1, false),
            from_image(2, true),
            from_image(3, false),
        ];
        let (text, counts) = export(None, &record, IMAGE).unwrap();
        let expected = Counts {
            replay: 0,
            image: 2,
            partial: 0,
            replay_partial: 0,
        };
        assert_eq!(counts, expected);
        let file: File = serde_json::from_str(&text).unwrap();
        assert!(file.range.is_none());
        let listed: Vec<_> = (file.lines.iter())
            .map(|l| (l.sha256.clone(), l.verified_by.as_str()))
            .collect();
        assert_eq!(listed, [(sha(1), "image"), (sha(3), "image")]);
        // With the replay, A and B are the replay's; C, partly replayed,
        // is still whole from the image.
        let range = 0x8000_0000..0x8000_0100;
        let (text, counts) = export(Some((&replay, &range)), &record, IMAGE).unwrap();
        let expected = Counts {
            replay: 2,
            image: 1,
            partial: 0,
            replay_partial: 1,
        };
        assert_eq!(counts, expected);
        let file: File = serde_json::from_str(&text).unwrap();
        let by: Vec<_> = file.lines.iter().map(|l| l.verified_by.as_str()).collect();
        assert_eq!(by, ["replay", "replay", "image"]);
    }

    #[test]
    fn exported_metadata_fits_the_verification_limit() {
        let compact = file(&entry("0x00001000", 'b', "[[3,5],[7,null]]", &['a']));
        let parsed: File = serde_json::from_str(&compact).unwrap();
        let pretty = serde_json::to_string_pretty(&parsed).unwrap();
        let ordinary = pretty.len() as u64;
        let minimum = compact.len() as u64;

        assert_eq!(encode(&parsed, ordinary).unwrap(), pretty);
        assert_eq!(encode(&parsed, ordinary - 1).unwrap(), compact);
        assert_eq!(encode(&parsed, minimum).unwrap(), compact);
        assert!(validate(&compact, IMAGE).is_ok());
        let error = encode(&parsed, minimum - 1).unwrap_err();
        assert!(error.contains("--code-verify"), "{error}");
    }

    #[test]
    fn export_refuses_a_dropped_record_or_overlapping_lifetimes() {
        let (replay, mut record) = a_b_a();
        let range = 0x8000_0000..0x8000_0100;
        record.dropped = 1;
        assert!(export(Some((&replay, &range)), &record, IMAGE).is_err());
        // A restore steps back before B's change and fills A again.
        let (replay, mut record) = a_b_a();
        record.changes.insert(2, change(4, 1, None));
        let error = export(Some((&replay, &range)), &record, IMAGE).unwrap_err();
        assert!(error.contains("overlap"), "{error}");
    }

    #[test]
    fn verify_judges_each_change_by_the_version_it_replaced() {
        let (replay, record) = a_b_a();
        let range = 0x8000_0000..0x8000_0100;
        let (text, ..) = export(Some((&replay, &range)), &record, IMAGE).unwrap();
        let path = std::env::temp_dir().join(format!(
            "pinch64-code-lifetimes-{}.json",
            std::process::id()
        ));
        std::fs::write(&path, text).unwrap();
        let line = |byte: u8| pinch64_core::CodeLine {
            at: GuestTime::from_ticks(1),
            physical: PhysicalAddress(0x1000),
            bytes: [byte; 32],
            stores: [None; 8],
            rom: [None; 8],
        };
        let run = |changes: Vec<LineChange>| {
            let mut lines: Vec<_> = changes.iter().map(|c| line(c.bytes[0])).collect();
            lines.dedup();
            let record = CodeRecord {
                lines,
                changes,
                ..Default::default()
            };
            let report = verify(&path, IMAGE, &record);
            [
                "verified",
                "verified_by_bytes",
                "outside_lifetime",
                "changed",
                "uncovered",
                "changes_judged",
                "changes_unjudged",
            ]
            .map(|key| report[key].as_u64().unwrap())
        };
        // The same order, with other times, is verified.
        let same = vec![
            change(30, 1, None),
            change(50, 2, Some(1)),
            change(60, 1, Some(2)),
        ];
        assert_eq!(run(same), [2, 0, 0, 0, 0, 2, 1]);
        // A version fetched only once, with nothing before it, is checked by its bytes.
        assert_eq!(run(vec![change(1, 1, None)]), [1, 1, 0, 0, 0, 0, 1]);
        // B never replaced C, and C is not listed.
        let reordered = vec![change(1, 3, None), change(2, 2, Some(3))];
        assert_eq!(run(reordered), [0, 0, 1, 1, 0, 1, 0]);
        // A change from an unlisted D to A is outside A's lifetimes.
        let from_d = vec![change(1, 4, None), change(2, 1, Some(4))];
        assert_eq!(run(from_d), [0, 0, 1, 1, 0, 1, 0]);
        // A change to a version the record did not keep as fetched (dropped)
        // is judged but not counted as a fetched version.
        let mut record = CodeRecord {
            lines: vec![line(4)],
            changes: vec![change(1, 4, None), change(2, 1, Some(4))],
            ..Default::default()
        };
        record.dropped = 1;
        let report = verify(&path, IMAGE, &record);
        assert_eq!(report["outside_lifetime"], 0, "{report}");
        assert_eq!(report["changes_judged"], 1, "{report}");
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_valid_file_lists_each_version_of_a_reused_line() {
        let text = file(
            &[
                entry("0x00001000", 'a', "[[1,9],[12,null]]", &['b']),
                entry("0x00001000", 'b', "[[9,12]]", &['a']),
            ]
            .join(","),
        );
        let versions = validate(&text, IMAGE).unwrap();
        assert_eq!(versions[&0x1000].len(), 2);
    }

    #[test]
    fn invalid_files_are_rejected_with_a_reason() {
        let one = |physical, of, lifetimes: &str, replaced: &[char]| {
            file(&entry(physical, of, lifetimes, replaced))
        };
        let two = |a: String, b: String| file(&[a, b].join(","));
        let cases = [
            ("{".to_string(), "malformed"),
            (file("").replace(FORMAT, "other"), "not a code replay file"),
            (
                file("").replace("\"version\":3", "\"version\":2"),
                "unsupported version",
            ),
            (file("").replace(IMAGE, "cd"), "written for another image"),
            (
                one("0x00001004", 'a', "[[1,null]]", &[]),
                "malformed line address",
            ),
            (
                one("0x1000", 'a', "[[1,null]]", &[]),
                "malformed line address",
            ),
            (
                one("0x+0001000", 'a', "[[1,null]]", &[]),
                "malformed line address",
            ),
            (
                one("0x0000ABC0", 'a', "[[1,null]]", &[]),
                "malformed line address",
            ),
            (
                one("0x00001000", 'A', "[[1,null]]", &[]),
                "malformed digest",
            ),
            (
                one("0x00001000", 'a', "[]", &[]),
                "line 0x00001000 lists a version without",
            ),
            (one("0x00001000", 'a', "[[5,5]]", &[]), "malformed lifetime"),
            (
                one("0x00001000", 'a', "[[5,null],[3,4]]", &[]),
                "malformed lifetime",
            ),
            (
                one("0x00001000", 'a', "[[5,null],[5,null]]", &[]),
                "malformed lifetime",
            ),
            (
                one("0x00001000", 'a', "[[1,null]]", &['c', 'b']),
                "malformed replaced",
            ),
            (
                one("0x00001000", 'a', "[[1,null]]", &['b', 'b']),
                "malformed replaced",
            ),
            (
                one("0x00001000", 'a', "[[1,null]]", &['a']),
                "malformed replaced",
            ),
            (
                one("0x00001000", 'a', "[[1,null]]", &['G']),
                "malformed replaced",
            ),
            (
                two(
                    entry("0x00001000", 'a', "[[1,null]]", &[]),
                    entry("0x00001000", 'a', "[[5,null]]", &[]),
                ),
                "duplicate version",
            ),
            (
                two(
                    entry("0x00001000", 'a', "[[1,null]]", &[]),
                    entry("0x00001000", 'b', "[[1,null]]", &[]),
                ),
                "line 0x00001000 is out of order",
            ),
            (
                two(
                    entry("0x00001000", 'a', "[[5,null]]", &[]),
                    entry("0x00002000", 'b', "[[1,null]]", &[]),
                ),
                "line 0x00002000 is out of order",
            ),
            (
                two(
                    entry("0x00001000", 'a', "[[1,9]]", &[]),
                    entry("0x00001000", 'b', "[[5,null]]", &[]),
                ),
                "lifetimes of line 0x00001000 overlap",
            ),
            (
                two(
                    entry("0x00001000", 'a', "[[1,null],[8,null]]", &[]),
                    entry("0x00001000", 'b', "[[2,null]]", &[]),
                ),
                "",
            ),
            (
                file("").replace("\"0x80000100\"", "\"zz\""),
                "malformed range",
            ),
            (
                file(&entry("0x00001000", 'a', "[[1,null]]", &[]))
                    .replace("\"replay\"", "\"other\""),
                "malformed verification",
            ),
            (
                file(&entry("0x00001000", 'a', "[[1,null]]", &[]))
                    .replace("[\"0x80000000\",\"0x80000100\"]", "null"),
                "malformed verification",
            ),
            (
                file(&entry("0x00001000", 'a', "[[1,null]]", &[]))
                    .replace("[\"0x80000000\",\"0x80000100\"]", "null")
                    .replace("\"replay\"", "\"image\""),
                "",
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
            if reason.is_empty() {
                // Valid: open lifetimes do not overlap, and an image-only file
                // needs no range.
                assert!(validate(&text, IMAGE).is_ok(), "{text}");
                continue;
            }
            let error = validate(&text, IMAGE).unwrap_err();
            assert!(error.starts_with(reason), "{error} for {text}");
        }
    }
}
