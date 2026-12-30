// SPDX-License-Identifier: GPL-3.0-or-later

//! Timing is a per-boot history. Missing history in an old v2 report
//! means unknown, even when its final engine was labeled Exact.

use crate::{field_ticks, unsigned};
use anyhow::{Context, Result, bail, ensure};
use pinch64_artifacts::timing::profile_name;
use serde_json::{Value, json};
use std::collections::HashSet;

fn shape(value: &Value, fields: &[&str]) -> bool {
    value
        .as_object()
        .is_some_and(|map| map.len() == fields.len() && fields.iter().all(|k| map.contains_key(*k)))
}

pub fn history(report: &Value) -> Result<Option<&Value>> {
    let route = &report["route"];
    if report.get("timing").is_none() && route.get("timing").is_none() {
        return Ok(None);
    }
    let timing = &report["timing"];
    ensure!(
        shape(timing, &["schema", "requested", "effective"])
            && timing["schema"].as_u64() == Some(1),
        "invalid timing record or schema"
    );
    ensure!(
        !route.is_object() || route["timing"] == *timing,
        "route timing disagrees with the run"
    );
    profile_name(&timing["requested"])?;
    let invalid = "invalid timing history for a cold run";
    let rows = report["fields"].as_array().context(invalid)?;
    let events = timing["effective"].as_array().context(invalid)?;
    ensure!(
        events.is_empty() == rows.is_empty() && report.get("state").is_none(),
        "{invalid}"
    );
    let mut resets = Vec::new();
    let mut active = None;
    let mut previous = 0;
    let mut contract = if events.is_empty() { "none" } else { "exact" };
    for event in events {
        ensure!(
            shape(event, &["event", "request", "ticks", "profile"]),
            "invalid timing boundary"
        );
        let name = profile_name(&event["profile"])?;
        let kind = event["event"].as_str();
        // A reset may precede a final interrupted request with no row.
        let trailing = kind == Some("reset") && route["status"] == "interrupted";
        let max = if trailing { rows.len() } else { rows.len() - 1 };
        let at = unsigned(&event["request"], max as u64, "timing request")? as usize;
        let tick = unsigned(&event["ticks"], u64::MAX, "timing ticks")?;
        match kind {
            Some("switch") => {
                ensure!(
                    at >= previous
                        && active == Some("exact")
                        && name == "fast"
                        && event["profile"] == timing["requested"],
                    "inconsistent timing switch"
                );
                let start = if at == previous {
                    0
                } else {
                    field_ticks(rows, at - 1)?
                };
                ensure!(
                    (start..=field_ticks(rows, at)?).contains(&tick),
                    "timing switch outside its request"
                );
                contract = "mixed";
            }
            Some("boot") if active.is_none() && (at, tick, name) == (0, 0, "exact") => {}
            Some("reset") if active.is_some() && at > previous && (tick, name) == (0, "exact") => {
                resets.push(at)
            }
            _ => bail!("inconsistent timing history"),
        }
        active = Some(name);
        previous = at;
    }
    let agree = "timing resets disagree with the run";
    if let Some(station) = report.get("snap_station") {
        ensure!(station.is_object(), "{agree}");
        if let Some(recorded) = station.get("resets_before") {
            ensure!(recorded == &json!(resets), "{agree}");
        } else {
            ensure!(resets.is_empty(), "{agree}");
        }
    } else {
        ensure!(resets.is_empty(), "{agree}");
    }

    let resets: HashSet<_> = resets.into_iter().collect();
    let mut last = 0;
    for at in 0..rows.len() {
        let ticks = field_ticks(rows, at)?;
        ensure!(
            ticks >= last || resets.contains(&at),
            "guest ticks go back without a timing reset"
        );
        last = ticks;
    }
    ensure!(
        report["timing_contract"] == contract
            && report.get("engine").map_or(Some("exact"), Value::as_str)
                == Some(active.unwrap_or("exact")),
        "timing history disagrees with the contract or final engine"
    );
    Ok(Some(timing))
}

pub fn exact_reference(report: &Value) -> bool {
    ["timing_contract", "engine"]
        .iter()
        .all(|key| report.get(*key).is_none_or(|v| v == "exact"))
}

pub fn compare(first: Option<&Value>, second: Option<&Value>) -> &'static str {
    match (first, second) {
        (Some(a), Some(b))
            if a["effective"]
                .as_array()
                .is_some_and(|list| !list.is_empty())
                && b["effective"]
                    .as_array()
                    .is_some_and(|list| !list.is_empty()) =>
        {
            if a["effective"] == b["effective"] {
                "same"
            } else {
                "different"
            }
        }
        _ => "unknown",
    }
}
