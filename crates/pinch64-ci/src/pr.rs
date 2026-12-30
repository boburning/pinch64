// SPDX-License-Identifier: GPL-3.0-or-later

use crate::{CI, records, run_url, valid_sha};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::collections::HashSet;

pub fn associated(run: &Value, number: u64, sha: &str) -> Result<bool> {
    if run["head_sha"] != sha || run["event"] != "pull_request" {
        return Ok(false);
    }
    for pr in run["pull_requests"]
        .as_array()
        .context("Incomplete PR workflow association")?
    {
        let head = pr["head"]["sha"].as_str().context("Missing PR head")?;
        let base = pr["base"]["ref"].as_str().context("Missing PR base")?;
        if crate::id(pr, "number")? == number && head == sha && base == "main" {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn successful(run: &Value) -> Result<bool> {
    if run["status"].as_str().context("Missing workflow status")? != "completed" {
        return Ok(false);
    }
    ensure!(
        run["conclusion"] == "success",
        "{} {} {} {}",
        run["head_sha"],
        run["path"],
        run["conclusion"],
        run_url(run)?
    );
    Ok(true)
}

/// Return all associated runs only after checking the complete response.
/// Multiple attempts belong to one run, two runs of the same path are ambiguous.
pub fn pr_runs(data: &Value, number: u64, sha: &str) -> Result<Vec<Value>> {
    ensure!(valid_sha(sha) && number > 0, "Invalid PR identity");
    let mut paths = HashSet::new();
    let mut selected = Vec::new();
    for run in records(data, "workflow_runs", "PR workflow list")? {
        if associated(run, number, sha)? {
            let path = run["path"].as_str().context("Missing workflow path")?;
            ensure!(
                !path.is_empty() && paths.insert(path),
                "Ambiguous PR workflow runs"
            );
            selected.push(run.clone());
        }
    }
    Ok(selected)
}

/// One observation of GitHub's PR associations. The live waiter additionally
/// requires triggered workflows and steps. Project history may need explicit
/// merge-parent evidence for old runs that have lost their PR association.
pub fn pr_run(data: &Value, number: u64, sha: &str) -> Result<Option<Value>> {
    let runs = pr_runs(data, number, sha)?;
    let mut all_passed = true;
    for run in &runs {
        all_passed &= successful(run)?;
    }
    Ok(runs.into_iter().find(|run| all_passed && run["path"] == CI))
}
