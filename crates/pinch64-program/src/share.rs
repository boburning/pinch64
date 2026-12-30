// SPDX-License-Identifier: GPL-3.0-or-later

//! Credit instructions by content, including overlays. First identify every
//! reached function with an interior call. Then exclude its *whole* range.
//! A second sweep avoids allocating a cross-product of rows and overlays.

use crate::{
    CodeMap, Relocation, RetireRecord, big_endian, digest,
    map::{Coverage, Match, agreement},
    record::{Pair, Row},
};
use anyhow::{Result, anyhow, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Pass,
    Fail,
    Unscored,
}

impl Verdict {
    pub(crate) fn new(pass: bool, scorable: bool) -> Self {
        match (scorable, pass) {
            (false, _) => Self::Unscored,
            (true, true) => Self::Pass,
            (true, false) => Self::Fail,
        }
    }

    pub fn status(self) -> u8 {
        match self {
            Self::Pass => 0,
            Self::Fail => 1,
            Self::Unscored => 3,
        }
    }
}

/// Integer millionths of a percent. Never compare rounded display values.
pub(crate) struct Percent(pub u128);

impl Percent {
    pub fn parse(text: &str) -> Result<Self> {
        let bad = || anyhow!("the threshold is not a percentage");
        let (whole, places) = match text.split_once('.') {
            Some((whole, places)) if (1..=6).contains(&places.len()) => (whole, places),
            Some(_) => return Err(bad()),
            None => (text, ""),
        };
        ensure!(
            (1..=3).contains(&whole.len())
                && (whole == "0" || !whole.starts_with('0'))
                && whole
                    .bytes()
                    .chain(places.bytes())
                    .all(|c| c.is_ascii_digit()),
            bad()
        );
        let value = format!("{whole}{places:0<6}")
            .parse::<u128>()
            .map_err(|_| bad())?;
        ensure!(value <= 100_000_000, "the threshold is above 100");
        Ok(Self(value))
    }

    pub fn reached(&self, inside: u128, total: u128) -> bool {
        inside * 100_000_000 >= self.0 * total
    }
}

pub(crate) fn fraction(result: &mut Value, name: &str, inside: u128, total: u128) {
    let percent = format!("{name}_percent");
    if total == 0 {
        result[name] = Value::Null;
        result[percent] = Value::Null;
        return;
    }
    let (mut gcd, mut other) = (inside, total);
    while other != 0 {
        (gcd, other) = (other, gcd % other);
    }
    result[name] = format!("{}/{}", inside / gcd, total / gcd).into();
    let scaled = inside * 1_000_000 / total;
    result[percent] = format!("{}.{:04}", scaled / 10000, scaled % 10000).into();
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Credit {
    Exact,
    Masked,
    Uncovered,
    OtherBytes,
    RelocationUnverified,
    Excluded,
}

impl Credit {
    pub fn inside(self) -> bool {
        matches!(self, Self::Exact | Self::Masked)
    }
}

#[derive(Default, Serialize)]
pub(crate) struct Outside {
    uncovered: u64,
    other_bytes: u64,
    relocation_unverified: u64,
    excluded: u64,
}

pub(crate) struct Score {
    pub inside: u64,
    pub masked: u64,
    pub outside: Outside,
    pub functions: Value,
    pub reasons: Vec<Credit>,
}

pub(crate) fn score(rows: &[Row], targets: &[Pair], map: &CodeMap, image: &[u8]) -> Score {
    let mut coverage = Coverage::new(map);
    let mut reached = HashSet::new();
    let mut interior = HashSet::new();
    for &(pc, word, _) in rows {
        let target = targets.binary_search(&(pc, word)).is_ok();
        for &span in coverage.at(pc) {
            let section = &map.sections()[span.section];
            let how = section.holds(pc, word, image);
            if matches!(how, Some(Match::Exact | Match::Masked)) {
                reached.insert(span);
            }
            // A relocation stated here admits variation. Omitting one must
            // not hide a call into an otherwise matching function either.
            if target
                && span.start != pc
                && let Some(stored) = section.stored(pc, image)
                && (how.is_some()
                    || Relocation::FIELDS
                        .iter()
                        .any(|&kind| agreement(stored, word, Some(kind)) == Some(Match::Masked)))
            {
                interior.insert(span);
            }
        }
    }
    interior.retain(|span| reached.contains(span));
    let mut sizes: Vec<_> = map
        .sections()
        .iter()
        .flat_map(|s| s.functions.iter().map(|f| f.size))
        .collect();
    sizes.sort_unstable();
    let mut result = Score {
        inside: 0,
        masked: 0,
        outside: Outside::default(),
        functions: json!({
            "mapped":sizes.len(),"reached":reached.len(),"excluded":interior.len(),
            "smallest_bytes":sizes.first(),"median_bytes":sizes.get(sizes.len().saturating_sub(1) / 2)
        }),
        reasons: Vec::with_capacity(rows.len()),
    };
    let mut coverage = Coverage::new(map);
    for &(pc, word, count) in rows {
        let active = coverage.at(pc);
        let mut reason = if active.is_empty() {
            Credit::Uncovered
        } else {
            Credit::OtherBytes
        };
        for span in active {
            match map.sections()[span.section].holds(pc, word, image) {
                Some(Match::Unverified) if reason == Credit::OtherBytes => {
                    reason = Credit::RelocationUnverified
                }
                Some(Match::Exact | Match::Masked) if interior.contains(span) => {
                    if !reason.inside() {
                        reason = Credit::Excluded;
                    }
                }
                Some(Match::Exact) => {
                    reason = Credit::Exact;
                    break;
                }
                Some(Match::Masked) => reason = Credit::Masked,
                _ => {}
            }
        }
        result.reasons.push(reason);
        match reason {
            Credit::Exact => result.inside += count,
            Credit::Masked => {
                result.inside += count;
                result.masked += count;
            }
            Credit::Excluded => result.outside.excluded += count,
            Credit::Uncovered => result.outside.uncovered += count,
            Credit::OtherBytes => result.outside.other_bytes += count,
            Credit::RelocationUnverified => result.outside.relocation_unverified += count,
        }
    }
    result
}

fn ranges(rows: &[Row], reasons: &[Credit], listed: usize) -> Vec<Value> {
    let mut ranges: Vec<(u32, u32, u64, Credit)> = Vec::new();
    let mut adjacent = false;
    for (&(pc, _, count), &reason) in rows.iter().zip(reasons) {
        if reason.inside() {
            adjacent = false;
            continue;
        }
        if adjacent
            && let Some((_, last, n, why)) = ranges.last_mut()
            && reason == *why
            && matches!(pc - *last, 0 | 4)
        {
            *last = pc;
            *n += count;
        } else {
            ranges.push((pc, pc, count, reason));
        }
        adjacent = true;
    }
    ranges.sort_by_key(|&(start, _, n, _)| (std::cmp::Reverse(n), start));
    ranges
        .into_iter()
        .take(listed)
        .map(|(start, last, count, reason)| {
            json!({
                "start":format!("0x{start:08x}"), "end":format!("0x{:08x}", u64::from(last) + 4),
                "retired":count,"reason":reason
            })
        })
        .collect()
}

/// Measure coverage under the accepted retire-record rules. Optional ranges
/// include guest addresses. A different image needs explicit derived status.
pub fn measure(
    record: &RetireRecord,
    map: &CodeMap,
    image: &[u8],
    threshold: &str,
    listed: usize,
    derived: bool,
) -> Result<(Verdict, Value)> {
    let limit = Percent::parse(threshold)?;
    big_endian(image)?;
    record.require_retirements()?;
    let score = score(&record.instructions, &record.targets, map, image);
    let inside = u128::from(score.inside);
    let exact = inside - u128::from(score.masked);
    let retired = u128::from(record.retired);
    // Idle laps can be assigned to a place in v2 only, and only if every
    // stepped word at that PC matched. Neither estimate changes the verdict.
    let mut idle_inside = 0u64;
    let mut index = 0;
    for &(pc, count) in record.idle.as_deref().unwrap_or_default() {
        while index < record.instructions.len() && record.instructions[index].0 < pc {
            index += 1;
        }
        let first = index;
        while index < record.instructions.len() && record.instructions[index].0 == pc {
            index += 1;
        }
        if first != index && score.reasons[first..index].iter().all(|r| r.inside()) {
            idle_inside += count;
        }
    }
    let with_idle = inside + u128::from(idle_inside);
    let total = retired + u128::from(record.idle_skipped);
    let passed = limit.reached(inside, retired);
    let loaded = digest(image) == record.cartridge;
    let verdict = Verdict::new(passed, loaded || derived);
    let mut output = json!({
        "format":"pinch64-map-share","version":3,
        "verdict":verdict,"threshold_percent":threshold,
        "retired":record.retired,"inside":score.inside,"inside_masked":score.masked,
        "masked_changes_verdict": passed != limit.reached(exact, retired),
        "idle_changes_verdict": passed != limit.reached(with_idle, total),
        "outside":score.outside,
        "idle_skipped":record.idle_skipped,"idle_inside":idle_inside,"idle_placed":record.idle.is_some(),
        "from_request":record.from_request,"requests":record.requests,
        "functions":score.functions,"call_targets":record.targets.len(),
        "image":if loaded {"cartridge"} else if derived {"derived, unverified"} else {"other"}
    });
    fraction(&mut output, "share", inside, retired);
    fraction(&mut output, "share_exact", exact, retired);
    fraction(&mut output, "share_with_idle", with_idle, total);
    if listed != 0 {
        output["largest_outside"] = ranges(&record.instructions, &score.reasons, listed).into();
    }
    Ok((verdict, output))
}
