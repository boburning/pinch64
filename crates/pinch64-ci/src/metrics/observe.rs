// SPDX-License-Identifier: GPL-3.0-or-later

use super::{CI, Contract, interval, seconds};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::BTreeSet;

fn windows_mode(label: &str) -> Option<&'static str> {
    Some(match label {
        "Test the controls and rebuild the profile-guided Windows player from offline source" => {
            "candidate"
        }
        "Test the controls and build the Windows player" => "package check",
        "Build and test the Windows development player" => "development",
        "No Windows player changes" => "no player work",
        _ => return None,
    })
}

fn classify(
    row: &mut Value,
    jobs: &[Value],
    steps: &[(&Value, &Value)],
    contract: &Contract,
) -> Result<()> {
    if row["run_attempt"] != 1 {
        row["limit"] = json!("rerun");
        return Ok(());
    }
    let mut names = BTreeSet::new();
    let mut skipped = BTreeSet::new();
    for j in jobs {
        let name = j["name"].as_str().context("Missing job name")?.to_owned();
        names.insert(name.clone());
        if j["conclusion"] == "skipped" {
            skipped.insert(name);
        }
    }
    let labels = steps
        .iter()
        .filter(|(_, s)| s["conclusion"] == "success")
        .filter_map(|(_, s)| s["name"].as_str());
    match row["path"].as_str().context("Missing workflow path")? {
        CI => {
            if names.len() != jobs.len()
                || contract.commands.keys().ne(names.iter())
                || (!skipped.is_empty() && skipped != contract.native)
            {
                row["limit"] = json!("unexpected job set");
            } else {
                row["scope"] = json!(if skipped.is_empty() {
                    "full"
                } else {
                    "reduced"
                });
                if row["state"] == "success" {
                    for j in jobs.iter().filter(|j| j["conclusion"] != "skipped") {
                        let name = j["name"].as_str().unwrap();
                        let passed = steps
                            .iter()
                            .filter(|(job, s)| job["name"] == name && s["conclusion"] == "success");
                        if contract.commands[name].iter().any(|required| {
                            passed
                                .clone()
                                .filter(|(_, s)| s["name"] == *required)
                                .count()
                                != 1
                        }) {
                            row["limit"] = json!("missing or ambiguous CI command");
                        }
                    }
                }
            }
            if !skipped.is_empty() || row.get("limit").is_some() {
                row["jobs"] = jobs
                    .iter()
                    .map(|j| {
                        (
                            j["name"].as_str().unwrap().to_owned(),
                            j["conclusion"].clone(),
                        )
                    })
                    .collect::<Value>();
            }
        }
        ".github/workflows/windows-player.yml" => {
            let modes: Vec<_> = labels.filter_map(windows_mode).collect();
            if let [mode] = modes.as_slice() {
                row["scope"] = json!(mode);
            } else if row["state"] == "success" {
                row["limit"] = json!("unclear Windows player mode");
            }
        }
        ".github/workflows/windows-session.yml" => {
            let launch: Vec<_> = steps
                .iter()
                .filter(|(_, s)| {
                    s["name"]
                        == "Open and close the Windows development player and reject a bad shortcut"
                })
                .map(|(_, s)| s["conclusion"].as_str())
                .collect();
            let labels: BTreeSet<_> = labels.collect();
            if launch == [Some("success")] {
                row["scope"] = json!("development session");
            } else if !launch.is_empty() {
                row["limit"] = json!("incomplete or ambiguous Windows launch");
            } else {
                row["scope"] = json!(if labels
                    .contains("Exercise the Windows development player alongside qualification")
                {
                    "session with development comparison"
                } else if labels.contains("No Windows session changes") {
                    "no session work"
                } else if row["state"] == "success"
                    && !labels.contains("Test the generated Slint UI and real control callbacks")
                {
                    "session without the interface"
                } else {
                    "session"
                });
            }
        }
        _ => {
            row["scope"] = json!(
                names
                    .difference(&skipped)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        }
    }
    Ok(())
}

/// All attempts contribute runner work. Only a first attempt with complete
/// evidence can supply a latency or coverage sample.
pub(super) fn observe(run: &Value, jobs: &[Value], contract: &Contract) -> Result<Value> {
    let attempt = run["run_attempt"]
        .as_u64()
        .filter(|&n| n > 0)
        .context("Invalid attempt")?;
    ensure!(
        jobs.iter().all(|j| j["run_id"] == run["id"]
            && j["head_sha"] == run["head_sha"]
            && j["run_attempt"]
                .as_u64()
                .is_some_and(|n| (1..=attempt).contains(&n))),
        "Inconsistent job identity for run {}",
        run["id"]
    );
    let active: Vec<_> = jobs
        .iter()
        .filter(|j| j["conclusion"] != "skipped")
        .collect();
    let times = |a: &str, b: &str| {
        active
            .iter()
            .map(|j| interval(j[a].as_str(), j[b].as_str()))
            .collect::<Result<Vec<_>>>()
    };
    let work = times("started_at", "completed_at")?;
    let state = if run["status"] == "completed" {
        run["conclusion"].as_str().context("Missing result")?
    } else {
        "pending"
    };
    let prs = run["pull_requests"]
        .as_array()
        .context("Missing associations")?
        .iter()
        .filter(|p| p["head"]["sha"] == run["head_sha"])
        .map(|p| json!([p["number"], p["base"]["ref"]]))
        .collect::<Vec<_>>();
    let mut row = json!({
        "state":state,"work":work.iter().flatten().sum::<u64>(),"untimed":work.iter().filter(|s|s.is_none()).count(),
        "head_repo":run["head_repository"]["node_id"],"same_head_prs":prs,
        "queue":times("created_at","started_at")?,"completed_at":null,"scope":null
    });
    for key in [
        "event",
        "path",
        "head_branch",
        "head_sha",
        "id",
        "run_attempt",
        "created_at",
    ] {
        row[key] = run
            .get(key)
            .with_context(|| format!("Missing {key}"))?
            .clone();
    }
    let created = run["created_at"]
        .as_str()
        .context("Missing creation time")?;
    let steps: Vec<_> = active
        .iter()
        .copied()
        .filter(|j| j["run_attempt"] == 1)
        .flat_map(|j| {
            j["steps"]
                .as_array()
                .into_iter()
                .flatten()
                .map(move |s| (j, s))
        })
        .collect();
    classify(&mut row, jobs, &steps, contract)?;
    if attempt != 1 {
        return Ok(row);
    }
    let ends = active
        .iter()
        .map(|j| j["completed_at"].as_str())
        .collect::<Option<Vec<_>>>();
    if matches!(state, "failure" | "cancelled") {
        // Required fails on cancellation alone. Only count a real failed step.
        let ignore_gate = state == "cancelled" && run["path"] == CI;
        let failed = steps
            .iter()
            .filter(|(j, s)| {
                s["conclusion"] == "failure" && !(ignore_gate && j["name"] == "Required")
            })
            .filter_map(|(j, s)| {
                Some((
                    s["completed_at"].as_str()?,
                    j["id"].as_u64()?,
                    s["name"].as_str()?,
                ))
            })
            .min();
        if let Some((stamp, id, name)) = failed {
            let last = ends.as_ref().and_then(|v| v.iter().copied().max());
            row["first_failure"] = json!({"job":id,"step":name,"seconds":seconds(created,stamp)?,"to_last_job":interval(Some(stamp),last)?});
        }
    }
    if state == "success" && row.get("limit").is_none() {
        let passed: BTreeSet<_> = steps
            .iter()
            .filter(|(_, s)| s["conclusion"] == "success")
            .map(|(j, _)| j["id"].as_u64())
            .collect();
        if active.is_empty()
            || row["untimed"] != 0
            || passed.len() != active.len()
            || jobs.iter().any(|j| j["status"] != "completed")
            || active.iter().any(|j| j["conclusion"] != "success")
            || steps
                .iter()
                .any(|(_, s)| !matches!(s["conclusion"].as_str(), Some("success" | "skipped")))
        {
            row["limit"] = json!("incomplete job results");
        } else {
            let stamp = active
                .iter()
                .filter(|j| run["path"] != CI || j["name"] == "Required")
                .filter_map(|j| j["completed_at"].as_str())
                .max()
                .context("Missing completion")?;
            ensure!(
                seconds(created, stamp)?.is_some(),
                "Invalid completion for {}",
                run["id"]
            );
            if ends
                .context("Incomplete timestamps")?
                .iter()
                .any(|&t| t > stamp)
            {
                row["limit"] = json!("Required completed before its dependencies");
            } else {
                row["completed_at"] = json!(stamp);
            }
        }
    }
    Ok(row)
}
