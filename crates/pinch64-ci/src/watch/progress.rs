// SPDX-License-Identifier: GPL-3.0-or-later

//! Pending jobs can reveal a failure early. Only the separate final reads
//! of the latest attempt can establish success.

use super::{Api, check_pr, workflows};
use anyhow::{Context, Result, bail, ensure};
use pinch64_ci::{CI, WEB, associated, records, run_url};
use serde_json::Value;
use std::{collections::BTreeMap, path::Path};

#[derive(Default)]
pub(super) struct History(BTreeMap<(String, String), Value>);

impl History {
    pub fn previous(&self, sha: &str) -> Option<&Value> {
        self.0.get(&(sha.to_owned(), CI.to_owned()))
    }

    fn remember(&mut self, run: &Value) -> Result<()> {
        let url = run_url(run)?;
        let key = (
            run["head_sha"].as_str().context("Missing run head")?.into(),
            run["path"]
                .as_str()
                .context("Missing workflow path")?
                .into(),
        );
        ensure!(
            !self
                .0
                .iter()
                .any(|(other, r)| *other != key && r["id"] == run["id"]),
            "Conflicting workflow identity {url}"
        );
        if let Some(prior) = self.0.get(&key) {
            let same = prior["run_attempt"] == run["run_attempt"];
            ensure!(
                prior["id"] == run["id"]
                    && prior["run_attempt"].as_u64() <= run["run_attempt"].as_u64()
                    && (!same
                        || prior["status"] != "completed"
                        || (run["status"] == "completed"
                            && prior["conclusion"] == run["conclusion"])),
                "Changed or stale workflow {url}"
            );
        }
        self.0.insert(key, run.clone());
        Ok(())
    }
}

fn jobs(api: &mut impl Api, run: &Value, conditional: bool) -> Result<Vec<Value>> {
    let url = run_url(run)?;
    let query = if conditional {
        format!("attempts/{}/jobs?per_page=100", run["run_attempt"])
    } else {
        "jobs?filter=latest&per_page=100".to_owned()
    };
    let Some(data) = api.fetch(&format!("actions/runs/{}/{query}", run["id"]), conditional)? else {
        ensure!(conditional, "Expected fresh platform jobs");
        return Ok(vec![]);
    };
    let items = records(&data, "jobs", "attempt jobs")?;
    ensure!(
        items.iter().all(|j| j["run_id"] == run["id"]
            && j["run_attempt"] == run["run_attempt"]
            && j["head_sha"] == run["head_sha"]),
        "Stale or unrelated job on {url}"
    );
    Ok(items.to_vec())
}

fn failure(job: &Value) -> Option<String> {
    let failed =
        |item: &Value| matches!(item["conclusion"].as_str(), Some("failure" | "timed_out"));
    if let Some(steps) = job["steps"].as_array()
        && let Some(s) = steps.iter().find(|s| failed(s))
    {
        return Some(format!(
            "step {} {} {}",
            s["number"], s["name"], s["conclusion"]
        ));
    }
    failed(job).then(|| format!("job {}", job["conclusion"]))
}

#[derive(Default)]
pub(super) struct Progress {
    pub runs: Vec<Value>,
    pub last: String,
}

impl Progress {
    /// A supersession or rerun can race an attempt-specific job query.
    /// Invalidate the whole snapshot if the newer observation supersedes it.
    pub fn observe(
        &mut self,
        api: &mut impl Api,
        seen: &mut History,
        number: Option<u64>,
        runs: Option<Vec<Value>>,
    ) -> Result<bool> {
        if let Some(runs) = runs {
            for run in &runs {
                seen.remember(run)?;
            }
            self.runs = runs;
        }
        for run in &self.runs {
            if matches!(
                run["status"].as_str(),
                Some("queued" | "waiting" | "pending")
            ) || matches!(
                run["conclusion"].as_str(),
                Some("success" | "cancelled" | "skipped")
            ) {
                continue;
            }
            for job in jobs(api, run, true)? {
                let Some(problem) = failure(&job) else {
                    continue;
                };
                // Required can fail while GitHub cancels a superseded push.
                if job["name"] == "Required" && run["status"] != "completed" {
                    continue;
                }
                let current = api.read(&format!("actions/runs/{}", run["id"]))?;
                ensure!(
                    ["id", "path", "event", "head_sha"]
                        .iter()
                        .all(|k| current[*k] == run[*k]),
                    "Workflow identity changed during failure inspection"
                );
                seen.remember(&current)?;
                if current["run_attempt"] != run["run_attempt"]
                    || matches!(
                        current["conclusion"].as_str(),
                        Some("cancelled" | "success")
                    )
                {
                    api.reset();
                    self.runs.clear();
                    return Ok(false);
                }
                let sha = run["head_sha"].as_str().context("Missing run head")?;
                if let Some(number) = number {
                    check_pr(api, number, sha)?;
                    ensure!(
                        associated(&current, number, sha)?,
                        "PR association changed during failure inspection"
                    );
                } else {
                    ensure!(
                        current["head_branch"] == "main",
                        "Main branch changed during failure inspection"
                    );
                }
                bail!(
                    "Observed failure on {sha} {} {}\n{}, {problem} {WEB}/actions/runs/{}/job/{}\nInspect the failed attempt. This watch never cancels other work.",
                    run["path"],
                    run_url(run)?,
                    job["name"],
                    run["id"],
                    job["id"]
                );
            }
        }
        Ok(true)
    }

    pub fn pending(&mut self, missing: &[String]) -> Result<()> {
        let mut items = Vec::new();
        for run in &self.runs {
            if run["status"] != "completed" {
                items.push(format!(
                    "{} {}",
                    run["path"].as_str().context("Missing workflow path")?,
                    run_url(run)?
                ));
            }
        }
        items.extend(missing.iter().map(|s| format!("{s} (not listed)")));
        items.sort();
        let message = items.join(", ");
        if !message.is_empty() && message != self.last {
            eprintln!("Pending: {message}");
        }
        self.last = message;
        Ok(())
    }

    pub fn platforms(&self, api: &mut impl Api, directory: &Path) -> Result<Vec<String>> {
        let mut results = vec![];
        for run in &self.runs {
            let path = run["path"].as_str().context("Missing workflow path")?;
            if path == CI {
                continue;
            }
            let url = run_url(run)?;
            let jobs = jobs(api, run, false)?;
            ensure!(
                jobs.len() == 1
                    && jobs[0]["status"] == "completed"
                    && jobs[0]["conclusion"] == "success"
                    && failure(&jobs[0]).is_none(),
                "Missing or unsuccessful platform jobs {url}"
            );
            let steps = jobs[0]["steps"]
                .as_array()
                .context("Missing platform steps")?;
            for command in workflows::commands(path, directory)? {
                ensure!(
                    steps
                        .iter()
                        .filter(|s| s["conclusion"] == "success" && s["name"] == command)
                        .count()
                        == 1,
                    "Missing or ambiguous passing step {command:?} {url}"
                );
            }
            results.push(format!("{path} passed {url}"));
        }
        Ok(results)
    }
}
