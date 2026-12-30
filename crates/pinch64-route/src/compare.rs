// SPDX-License-Identifier: GPL-3.0-or-later

//! Choose one alignment in the reference, then score all named actions in
//! file order. Keep the public aggregate a separate allowlisted type so a
//! new private detail cannot accidentally appear under --counts-only.

mod display;

use crate::input::{Action, Route, SETTINGS, action_pairs, route};
use crate::timing;
use anyhow::{Context, Result, anyhow};
use serde::Serialize;
use serde_json::Value;

#[derive(Clone, Copy)]
pub struct ComparisonOptions<'a> {
    pub align: Option<&'a str>,
    pub window: u32,
    pub same_actions: bool,
    pub earlier: bool,
}
impl Default for ComparisonOptions<'_> {
    fn default() -> Self {
        Self {
            align: None,
            window: 30,
            same_actions: false,
            earlier: false,
        }
    }
}

#[derive(Serialize, Default)]
struct Counts {
    judged: usize,
    within: usize,
    outside: usize,
    not_reached: usize,
    reference_missing: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    earlier: Option<usize>,
    not_judged: usize,
    at_arming: usize,
    order_inversions: u64,
    setup_differences: usize,
}

#[derive(Serialize)]
pub struct Summary<'a> {
    format: &'static str,
    version: u32,
    verdict: &'static str,
    failures: Vec<String>,
    window: u32,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    earlier_allowed: bool,
    counts: Counts,
    largest_difference: Option<u64>,
    timing: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    timing_requests_differ: Option<bool>,
    reference_status: &'a str,
    candidate_status: &'a str,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    route_files_differ: bool,
}

impl Summary<'_> {
    pub fn passed(&self) -> bool {
        self.failures.is_empty()
    }
}

#[derive(Serialize)]
struct Alignment<'a> {
    name: Option<&'a str>,
    selected: &'static str,
    offset: Option<i64>,
    // One tick difference can span the entire unsigned counter range.
    tick_offset: Option<i128>,
}

#[derive(Serialize)]
struct Seen<'a> {
    status: &'a str,
    armed_request: Option<usize>,
    request: Option<usize>,
    ticks: Option<u64>,
}
impl<'a> From<&Action<'a>> for Seen<'a> {
    fn from(action: &Action<'a>) -> Self {
        Self {
            status: action.status,
            armed_request: action.armed,
            request: action.hit.map(|m| m.first),
            ticks: action.hit.map(|m| m.ticks),
        }
    }
}

#[derive(Serialize)]
struct Row<'a> {
    name: &'a str,
    kind: &'a str,
    reference: Seen<'a>,
    candidate: Seen<'a>,
    difference: Option<i64>,
    tick_difference: Option<i128>,
    verdict: &'static str,
    at_arming: Option<&'static str>,
}

#[derive(Serialize)]
struct OrderPair<'a> {
    reference_first: &'a str,
    candidate_first: &'a str,
}

#[derive(Serialize)]
pub struct Comparison<'a> {
    #[serde(flatten)]
    pub summary: Summary<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reference_timing: Option<&'a Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    candidate_timing: Option<&'a Value>,
    order_pair: Option<OrderPair<'a>>,
    setup_differences: Vec<&'static str>,
    program_sha256: &'a str,
    route_sha256: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    candidate_route_sha256: Option<&'a str>,
    grid: &'a str,
    alignment: Alignment<'a>,
    actions: Vec<Row<'a>>,
}

fn alignment<'a>(
    a: &Route<'a>,
    b: &Route,
    name: Option<&str>,
) -> Result<(Option<usize>, Alignment<'a>)> {
    let at = if let Some(name) = name {
        Some(
            a.actions
                .iter()
                .position(|action| action.name == name)
                .context("--align: the route has no action of that name")?,
        )
    } else {
        a.actions
            .iter()
            .zip(&b.actions)
            .enumerate()
            .filter_map(|(i, (x, y))| Some((x.hit?.first, i, y.hit?)))
            .min_by_key(|(request, index, _)| (*request, *index))
            .map(|(_, index, _)| index)
    };
    let both = at.and_then(|i| a.actions[i].hit.zip(b.actions[i].hit));
    Ok((
        at,
        Alignment {
            name: at.map(|i| a.actions[i].name),
            selected: if name.is_some() {
                "named"
            } else {
                "earliest_matched_in_both"
            },
            offset: both.map(|(x, y)| y.first as i64 - x.first as i64),
            tick_offset: both.map(|(x, y)| i128::from(y.ticks) - i128::from(x.ticks)),
        },
    ))
}

fn at_arming(a: &Action, b: &Action) -> Option<&'static str> {
    let early = |action: &Action| action.hit.is_some_and(|m| Some(m.first) == action.armed);
    match (early(a), early(b)) {
        (true, true) => Some("both"),
        (true, false) => Some("reference"),
        (false, true) => Some("candidate"),
        _ => None,
    }
}

/// Count inversions in O(n log n) with a Fenwick tree of candidate ranks.
/// Query each group of equal reference requests before inserting any of it.
/// Equal request numbers on either side are ties, never inversions.
fn inversions<'a>(measured: &mut [(usize, usize, &'a str)]) -> (u64, Option<OrderPair<'a>>) {
    let mut values: Vec<_> = measured
        .iter()
        .map(|(_, candidate, _)| *candidate)
        .collect();
    values.sort_unstable();
    values.dedup();
    let rank = |v| values.binary_search(&v).unwrap() + 1;
    let mut tree = vec![0u64; values.len() + 1];
    measured.sort_by_key(|m| m.0);
    let mut latest = None;
    let mut pair = None;
    let mut placed = 0;
    let mut total = 0;
    for group in measured.chunk_by(|a, b| a.0 == b.0) {
        for &(_, candidate, name) in group {
            let mut i = rank(candidate);
            let mut later = placed;
            while i > 0 {
                later -= tree[i];
                i &= i - 1;
            }
            total += later;
            if pair.is_none()
                && let Some((last, previous)) = latest
                && last > candidate
            {
                pair = Some(OrderPair {
                    reference_first: previous,
                    candidate_first: name,
                });
            }
        }
        for &(_, candidate, name) in group {
            let mut i = rank(candidate);
            while i < tree.len() {
                tree[i] += 1;
                i += i.isolate_lowest_one();
            }
            if latest.is_none_or(|(last, _)| candidate > last) {
                latest = Some((candidate, name));
            }
            placed += 1;
        }
    }
    (total, pair)
}

pub fn compare<'a>(
    reference: &'a Value,
    candidate: &'a Value,
    options: ComparisonOptions,
) -> Result<Comparison<'a>> {
    let a = route(reference).map_err(|e| anyhow!("reference report: {e}"))?;
    let b = route(candidate).map_err(|e| anyhow!("candidate report: {e}"))?;
    action_pairs(&a, &b, options.same_actions)?;
    let (at, alignment) = alignment(&a, &b, options.align)?;
    let start = options
        .align
        .and(at)
        .and_then(|i| a.actions[i].hit)
        .map(|m| m.first);
    let aligned = alignment.offset.is_some();
    let files_differ = a.digest != b.digest;
    let setup_differences: Vec<_> = SETTINGS
        .into_iter()
        .filter(|&key| a.setup[key] != b.setup[key])
        .collect();
    let mut counts = Counts {
        earlier: options.earlier.then_some(0),
        setup_differences: setup_differences.len(),
        ..Counts::default()
    };
    let mut actions = Vec::new();
    let mut measured = Vec::new();
    let mut largest = None;
    let mut earlier_at_arming = false;
    for (i, (first, second)) in a.actions.iter().zip(&b.actions).enumerate() {
        let both = first.hit.zip(second.hit);
        let difference = both
            .zip(alignment.offset)
            .map(|((x, y), offset)| y.first as i64 - offset - x.first as i64);
        let tick_difference = both
            .zip(alignment.tick_offset)
            .map(|((x, y), base)| i128::from(y.ticks) - base - i128::from(x.ticks));
        let armed = at_arming(first, second);
        let verdict = if at == Some(i) {
            if aligned {
                "aligned"
            } else {
                "alignment_unmatched"
            }
        } else if first.hit.is_none() {
            counts.reference_missing += 1;
            "reference_missing"
        } else if first
            .hit
            .zip(start)
            .is_some_and(|(m, lower)| m.first < lower)
        {
            counts.not_judged += 1;
            "not_judged"
        } else if second.hit.is_none() {
            counts.not_reached += 1;
            "not_reached"
        } else if let Some(diff) = difference {
            let magnitude = diff.unsigned_abs();
            largest = Some(largest.unwrap_or(0).max(magnitude));
            if options.earlier && diff < -i64::from(options.window) {
                *counts.earlier.as_mut().unwrap() += 1;
                earlier_at_arming |= matches!(armed, Some("candidate" | "both"));
                "earlier"
            } else if magnitude <= u64::from(options.window) {
                counts.within += 1;
                "within"
            } else {
                counts.outside += 1;
                "outside"
            }
        } else {
            counts.not_judged += 1;
            "not_judged"
        };
        if matches!(verdict, "aligned" | "within" | "outside" | "earlier") {
            let (x, y) = both.unwrap();
            measured.push((x.first, y.first, first.name));
            counts.at_arming += usize::from(armed.is_some());
        }
        actions.push(Row {
            name: first.name,
            kind: first.kind,
            reference: first.into(),
            candidate: second.into(),
            difference,
            tick_difference,
            verdict,
            at_arming: armed,
        });
    }
    counts.judged = counts.within
        + counts.earlier.unwrap_or(0)
        + counts.outside
        + counts.not_reached
        + counts.reference_missing;
    let (swapped, order_pair) = inversions(&mut measured);
    counts.order_inversions = swapped;
    let mut failures = Vec::new();
    if a.status != "completed" {
        failures.push("reference_not_completed".to_owned());
    }
    if matches!(
        b.status,
        "wait_timed_out" | "budget_exhausted" | "halted" | "interrupted"
    ) {
        failures.push(format!("candidate_{}", b.status));
    }
    for (reason, failed) in [
        ("alignment_unmatched", !aligned),
        (
            "alignment_at_arming",
            at.is_some_and(|i| actions[i].at_arming.is_some()),
        ),
        ("outside_window", counts.outside != 0),
        ("order_changed", options.earlier && swapped != 0),
        ("earlier_at_arming", earlier_at_arming),
        ("not_reached", counts.not_reached != 0),
        ("reference_missing", counts.reference_missing != 0),
        ("nothing_judged", aligned && counts.judged == 0),
    ] {
        if failed {
            failures.push(reason.to_owned());
        }
    }
    let summary = Summary {
        format: "pinch64-route-comparison",
        version: 1,
        verdict: if failures.is_empty() { "pass" } else { "fail" },
        failures,
        window: options.window,
        earlier_allowed: options.earlier,
        counts,
        largest_difference: largest,
        timing: timing::compare(a.timing, b.timing),
        timing_requests_differ: a
            .timing
            .zip(b.timing)
            .map(|(x, y)| x["requested"] != y["requested"]),
        reference_status: a.status,
        candidate_status: b.status,
        route_files_differ: files_differ,
    };
    Ok(Comparison {
        summary,
        reference_timing: a.timing,
        candidate_timing: b.timing,
        order_pair,
        setup_differences,
        program_sha256: a.program,
        route_sha256: a.digest,
        candidate_route_sha256: files_differ.then_some(b.digest),
        grid: a.grid,
        alignment,
        actions,
    })
}
