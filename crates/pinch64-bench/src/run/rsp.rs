// SPDX-License-Identifier: GPL-3.0-or-later

//! Independent consistency bounds for RSP execution evidence. Host blocks
//! can be discarded. Only issued words measure guest coverage.

use super::Mode;
use anyhow::{Result, anyhow, ensure};
use serde_json::{Value, json};

const HOST: [&str; 8] = [
    "enabled",
    "runs",
    "clocks",
    "segment_calls",
    "interpreted_words",
    "builds",
    "compiled",
    "flushes",
];
pub(super) const VECTORS: [&str; 6] = [
    "product_words",
    "transfer_words",
    "sum_words",
    "select_words",
    "logic_words",
    "move_words",
];
const ISSUES: [&str; 4] = ["generated", "helpers", "jumps", "outside"];

// The recognized wire schemas grew by these complete groups. Reject gaps,
// partial groups and unknown members even when their reported counts are zero.
fn schema(stats: &Value) -> bool {
    let Some(map) = stats.as_object() else {
        return false;
    };
    let groups: &[&[&str]] = &[
        &HOST,
        &["issued"],
        &["promotions", VECTORS[0]],
        &VECTORS[1..2],
        &VECTORS[2..3],
        &VECTORS[3..4],
        &VECTORS[4..],
        &["block_words", "issue_pairs"],
    ];
    let mut len = 0;
    for group in groups {
        if !group.iter().all(|key| map.contains_key(*key)) {
            return false;
        }
        len += group.len();
        if len == map.len() {
            return stats["enabled"].is_boolean();
        }
    }
    false
}

pub(super) fn evidence(
    report: &mut Value,
    requested: bool,
    mode: Option<Mode>,
    require_segment: bool,
) -> Result<Value> {
    let stats = report.as_object_mut().unwrap().remove("rsp_blocks");
    let fast = report["engine"] == "fast";
    if stats.is_none() {
        ensure!(!requested, "requested RSP block evidence is missing");
    } else {
        ensure!(requested, "unexpected RSP block evidence");
    }
    let total = stats
        .as_ref()
        .map(|stats| validate(stats, fast, mode, require_segment))
        .transpose()?
        .flatten();
    let fraction = total.filter(|&count| count > 0).map(|count| {
        stats.as_ref().unwrap()["issued"]["generated"]
            .as_u64()
            .unwrap() as f64
            / count as f64
    });
    Ok(json!({
        "rsp_blocks": stats, "rsp_total_issued": total,
        "rsp_native_retirement_fraction": fraction,
    }))
}

// Check every u64 before using it. Widen sums and signed differences so a
// bogus near-limit counter cannot wrap into a plausible set of observations.
fn validate(
    stats: &Value,
    fast: bool,
    mode: Option<Mode>,
    require_segment: bool,
) -> Result<Option<u64>> {
    ensure!(schema(stats), "unsupported rsp_blocks schema");
    let enabled = stats["enabled"] == true;
    ensure!(
        mode.is_none_or(|mode| enabled == (mode == Mode::On)),
        "rsp_blocks.enabled disagrees with --rsp-blocks"
    );
    let mut host_busy = false;
    for (name, count) in stats.as_object().unwrap() {
        if !matches!(name.as_str(), "enabled" | "issued") {
            ensure!(
                count.is_u64(),
                "expected an unsigned 64-bit integer rsp_blocks.{name}"
            );
            host_busy |= name != "issue_pairs" && count != 0;
        }
    }
    let counter = |name: &str| i128::from(stats[name].as_u64().unwrap_or(0));
    let runs = counter("runs");
    let calls = counter("segment_calls");
    let helpers = counter("interpreted_words");
    ensure!(
        !require_segment || calls != 0,
        "required RSP segment did not run"
    );

    // Replacing a compiled plan needs its original helpers, and a generated
    // vector word needs such a replacement. The Fast engine can finish a plan
    // that never runs, and its replacements can also just be longer, which
    // needs only a run of the original. Scalar calls cover distinct words.
    let promotions = counter("promotions");
    let vectors: i128 = VECTORS.into_iter().map(counter).sum();
    let compiled = counter("compiled");
    let initial = compiled - promotions;
    let host_min = calls + vectors;
    let clocks = counter("clocks");
    let words = stats["block_words"].as_u64().map_or(clocks, i128::from);
    ensure!(
        (enabled || !host_busy)
            && (runs > 0) == (clocks > 0)
            && (runs == 0 || initial > 0)
            && initial <= counter("builds")
            && promotions <= initial.min(if fast { runs } else { helpers })
            && (vectors == 0 || promotions > 0)
            && (stats.get("promotions").is_none() || calls <= runs)
            && runs <= host_min + helpers
            && (runs * 2).max(host_min + helpers) <= words
            && words <= clocks * 2,
        "inconsistent RSP block work"
    );

    let Some(issued) = stats.get("issued") else {
        return Ok(None);
    };
    ensure!(
        issued
            .as_object()
            .is_some_and(|object| object.len() == ISSUES.len()
                && ISSUES.iter().all(|name| object.contains_key(*name))),
        "unsupported rsp_blocks.issued schema"
    );
    let mut issues = [0i128; 4];
    for (slot, name) in issues.iter_mut().zip(ISSUES) {
        *slot = i128::from(issued[name].as_u64().ok_or_else(|| {
            anyhow!("expected an unsigned 64-bit integer rsp_blocks.issued.{name}")
        })?);
    }
    let [generated, committed_helpers, jumps, outside] = issues;
    // A direct J ends a block, except in the Fast engine's longer plans.
    let jump_runs = if fast { jumps.min(1) } else { jumps };
    ensure!(
        (generated <= vectors || calls > 0)
            && committed_helpers <= helpers
            && jump_runs <= runs
            && jumps <= generated + committed_helpers
            && host_min.max(generated) + helpers + jumps <= words,
        "inconsistent RSP issue accounting"
    );
    let inside = generated + committed_helpers + jumps;
    if stats.get("issue_pairs").is_some() {
        let pairs = counter("issue_pairs");
        // A block is committed or discarded as a whole. Each J and its slot
        // need distinct clocks, even if J pairs with a preceding vector word.
        let discarded = words - inside;
        ensure!(
            inside != 1
                && discarded != 1
                && i128::from(inside > 0).max(jump_runs) + i128::from(discarded > 0) <= runs,
            "inconsistent RSP block runs"
        );
        // Each pair needs both units. Transfers are scalar. Moves and
        // helpers can use either unit. Discarded helpers consume host words
        // and discarded runs cannot use a committed clock.
        let possible_vu = vectors - counter("transfer_words");
        let definite_vu = possible_vu - counter("move_words");
        let su_limit = words - definite_vu - (helpers - committed_helpers);
        let vu_limit = generated.min(possible_vu) + committed_helpers;
        let block_pairs = pairs
            .min(su_limit)
            .min(vu_limit)
            .min((inside - jumps) / 2)
            .min(inside - 2 * jumps);
        let min_clocks = (inside - block_pairs + (discarded + 1) / 2)
            .max(words - possible_vu - helpers)
            .max(definite_vu);
        ensure!(
            pairs - block_pairs <= outside / 2 && min_clocks <= clocks,
            "inconsistent RSP issue pairs"
        );
    }
    Ok(Some(
        (inside + outside)
            .try_into()
            .map_err(|_| anyhow!("total RSP issues overflow"))?,
    ))
}

#[cfg(test)]
pub(super) mod tests;
