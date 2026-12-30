// SPDX-License-Identifier: GPL-3.0-or-later

use super::{CI, interval, seconds};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

fn count<'a>(items: impl Iterator<Item = &'a str>) -> BTreeMap<&'a str, usize> {
    let mut counts = BTreeMap::new();
    for value in items {
        *counts.entry(value).or_default() += 1;
    }
    counts
}

/// Inclusive linear interpolation. Suppress p90 and p95 until the window
/// contains at least one observation in the relevant tail.
pub(super) fn distribution(items: impl IntoIterator<Item = u64>) -> Value {
    let mut values = Vec::from_iter(items);
    let n = values.len();
    if n == 0 {
        return json!({"n":0});
    }
    values.sort_unstable();
    let percentile = |p: usize| {
        let (index, rem) = ((n - 1) * p / 100, (n - 1) * p % 100);
        let base = values[index];
        if rem == 0 {
            return json!(base);
        }
        json!(base as f64 + (values[index + 1] - base) as f64 * rem as f64 / 100.)
    };
    let mut result = json!({"n":n,"p50":percentile(50),"max":values.last()});
    if n >= 10 {
        result["p90"] = percentile(90);
    }
    if n >= 20 {
        result["p95"] = percentile(95);
    }
    result
}

fn workflow(group: &[&Value]) -> Result<Value> {
    let mut scope = BTreeMap::<_, Vec<_>>::new();
    for row in group {
        if row["completed_at"].is_string() {
            scope
                .entry(row["scope"].as_str().context("Missing scope")?)
                .or_default()
                .push(*row);
        }
    }
    let mut latency = BTreeMap::new();
    let mut work = BTreeMap::new();
    for (name, rows) in scope {
        let samples = rows
            .iter()
            .map(|r| interval(r["created_at"].as_str(), r["completed_at"].as_str()))
            .collect::<Result<Vec<_>>>()?;
        latency.insert(name, distribution(samples.into_iter().flatten()));
        work.insert(
            name,
            distribution(rows.iter().filter_map(|r| r["work"].as_u64())),
        );
    }
    let failures = |state: &str| {
        distribution(
            group
                .iter()
                .filter(|r| r["state"] == state)
                .filter_map(|r| r["first_failure"]["seconds"].as_u64()),
        )
    };
    Ok(json!({
        "runs":group.len(),
        "outcomes":count(group.iter().filter_map(|r|r["state"].as_str())),
        "limits":count(group.iter().filter_map(|r|r["limit"].as_str())),
        "runner_seconds":group.iter().filter_map(|r|r["work"].as_u64()).sum::<u64>(),
        "cancelled_run_seconds":group.iter().filter(|r|r["state"]=="cancelled").filter_map(|r|r["work"].as_u64()).sum::<u64>(),
        "untimed_jobs":group.iter().filter_map(|r|r["untimed"].as_u64()).sum::<u64>(),
        "queue_seconds":distribution(group.iter().flat_map(|r|r["queue"].as_array().into_iter().flatten()).filter_map(Value::as_u64)),
        "success_seconds":latency,"success_runner_seconds":work,
        "first_failed_step_seconds":failures("failure"),"cancelled_first_failed_step_seconds":failures("cancelled")
    }))
}

fn delivery(
    pr: &Value,
    rows: &[Value],
    green: &[&Value],
    rank: &BTreeMap<&str, usize>,
) -> Result<Value> {
    let merged = pr["merged_at"].as_str().context("Missing merge time")?;
    let created = pr["created_at"].as_str().context("Missing PR time")?;
    let squash = pr["merge_commit_sha"].as_str().context("Missing squash")?;
    let mut result = json!({"pr":pr["number"],"squash":squash,"merged_at":merged,"lead":seconds(created,merged)?,"coverage":"pending"});
    // History is in first-parent order, newest first. A later completion
    // from an older revision cannot qualify a more recent merge.
    if let Some(position) = rank.get(squash) {
        if let Some(r) = green.iter().find(|r| {
            rank[r["head_sha"].as_str().unwrap()] <= *position
                && r["completed_at"].as_str().unwrap() >= merged
        }) {
            result["coverage"] = json!(if r["head_sha"] == squash {
                "exact"
            } else {
                "descendant"
            });
            result["tested"] = r["head_sha"].clone();
            result["run"] = r["id"].clone();
            result["delay"] = json!(interval(Some(merged), r["completed_at"].as_str())?);
        } else {
            result["reason"] = json!("no unambiguous covering success in sample");
        }
    } else {
        result["reason"] = json!("outside local main history");
    }

    // A deleted branch may lose its PR link. Record this proxy separately,
    // and exclude mixed repos, ambiguous runs and later branch reuse.
    let Some(repo) = pr["head"]["repo"]["node_id"]
        .as_str()
        .filter(|s| !s.is_empty())
    else {
        return Ok(result);
    };
    let batch: Vec<_> = rows
        .iter()
        .filter(|r| {
            r["event"] == "pull_request"
                && r["head_sha"] == pr["head"]["sha"]
                && r["head_branch"] == pr["head"]["ref"]
                && r["created_at"]
                    .as_str()
                    .is_some_and(|t| t >= created && t <= merged)
        })
        .collect();
    let paths: BTreeSet<_> = batch.iter().filter_map(|r| r["path"].as_str()).collect();
    let linked = json!([[pr["number"], "main"]]);
    if paths.contains(CI)
        && paths.len() == batch.len()
        && batch.iter().all(|r| {
            r["head_repo"] == repo
                && (r["same_head_prs"] == json!([]) || r["same_head_prs"] == linked)
                && r["completed_at"]
                    .as_str()
                    .is_some_and(|stamp| stamp <= merged)
        })
    {
        let first = batch.iter().filter_map(|r| r["created_at"].as_str()).min();
        let finish = batch
            .iter()
            .filter_map(|r| r["completed_at"].as_str())
            .max();
        let mut cohort: Vec<_> = batch.iter().filter_map(|r| r["scope"].as_str()).collect();
        cohort.sort_unstable();
        result["observed"] = json!(interval(first, finish)?);
        result["cohort"] = json!(cohort);
        result["linked"] = json!(batch.iter().all(|r| r["same_head_prs"] == linked));
        result["residual"] = json!(interval(finish, Some(merged))?);
    }
    Ok(result)
}

pub(super) fn summary(rows: &[Value], prs: &[Value], history: &[&str]) -> Result<Value> {
    let rank: BTreeMap<_, _> = history
        .iter()
        .copied()
        .enumerate()
        .map(|(i, s)| (s, i))
        .collect();
    let mut groups = BTreeMap::<String, Vec<_>>::new();
    let mut inspect = vec![];
    for r in rows {
        let key = format!(
            "{} {}",
            r["event"].as_str().context("Missing event")?,
            r["path"].as_str().context("Missing path")?
        );
        groups.entry(key).or_default().push(r);
        if r["scope"] == "reduced"
            || !matches!(r["state"].as_str(), Some("success" | "cancelled"))
            || r.get("first_failure").is_some()
            || r.get("limit").is_some()
        {
            let mut detail = r.clone();
            detail.as_object_mut().unwrap().remove("queue");
            inspect.push(detail);
        }
    }
    let mut workflows = BTreeMap::new();
    for (name, group) in groups {
        workflows.insert(name, workflow(&group)?);
    }
    let pushes = rows
        .iter()
        .filter(|r| r["event"] == "push" && r["head_branch"] == "main" && r["path"] == CI);
    let counts = count(pushes.clone().filter_map(|r| r["head_sha"].as_str()));
    let mut green: Vec<_> = pushes
        .filter(|r| {
            r["completed_at"].is_string()
                && r["head_sha"]
                    .as_str()
                    .is_some_and(|s| counts[s] == 1 && rank.contains_key(s))
        })
        .collect();
    green.sort_by_key(|r| r["completed_at"].as_str());
    let merges = prs
        .iter()
        .map(|pr| delivery(pr, rows, &green, &rank))
        .collect::<Result<Vec<_>>>()?;
    let mut times = BTreeMap::new();
    for name in ["lead", "observed", "residual", "delay"] {
        times.insert(
            name,
            distribution(merges.iter().filter_map(|d| d[name].as_u64())),
        );
    }
    Ok(
        json!({"main_tip":history.first(),"workflows":workflows,"inspect":inspect,"merges":merges,
        "main_coverage":count(merges.iter().filter_map(|d|d["coverage"].as_str())),"merge_seconds":times}),
    )
}
