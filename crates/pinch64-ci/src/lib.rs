// SPDX-License-Identifier: GPL-3.0-or-later

//! GitHub Actions evidence used by the delivery tools and the preview planner.
//! A workflow conclusion by itself cannot qualify a revision.

mod github;
pub mod libtest;
pub use libtest::passed;
mod pr;
pub use github::{GitHub, capture, capture_until};
pub use pr::{associated, pr_run, pr_runs, successful};

use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{collections::HashSet, env, ffi::OsStr, path::Path, process::Command};

pub const REPO: &str = "boburning/pinch64";
pub const WEB: &str = "https://github.com/boburning/pinch64";
pub const CI: &str = ".github/workflows/ci.yml";

/// Run a command against a specific repository, even from a Git hook.
/// Changing directory alone leaves an inherited index, object store or
/// worktree active. Never install a caller's template or global hooks in
/// a synthetic repository.
pub fn isolated_repository(exe: impl AsRef<OsStr>, root: &Path) -> Command {
    let mut cmd = Command::new(exe);
    for (key, _) in env::vars_os() {
        if key.to_string_lossy().to_uppercase().starts_with("GIT_") {
            cmd.env_remove(key);
        }
    }
    cmd.current_dir(root)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .env("GIT_TEMPLATE_DIR", "");
    cmd
}

pub fn valid_sha(sha: &str) -> bool {
    sha.len() == 40
        && sha
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

fn id(item: &Value, field: &str) -> Result<u64> {
    item[field]
        .as_u64()
        .filter(|v| *v > 0)
        .with_context(|| format!("Missing or invalid {field}"))
}

/// A partial page or repeated ID could hide a second candidate.
pub fn records<'a>(data: &'a Value, key: &str, label: &str) -> Result<&'a [Value]> {
    let rows = data[key]
        .as_array()
        .with_context(|| format!("Missing {label}"))?;
    ensure!(
        data["total_count"].as_u64() == Some(rows.len() as u64),
        "Incomplete {label}"
    );
    let mut ids = HashSet::new();
    for row in rows {
        ensure!(ids.insert(id(row, "id")?), "Duplicate ID in {label}");
    }
    Ok(rows)
}

pub fn run_url(run: &Value) -> Result<String> {
    Ok(format!(
        "{WEB}/actions/runs/{}/attempts/{}",
        id(run, "id")?,
        id(run, "run_attempt")?
    ))
}

pub fn main_push(data: &Value, sha: &str) -> Result<Option<Value>> {
    let runs = records(data, "workflow_runs", "main push runs")?;
    ensure!(runs.len() <= 1, "Ambiguous main CI runs");
    let Some(run) = runs.first() else {
        return Ok(None);
    };
    ensure!(
        run["event"] == "push"
            && run["head_branch"] == "main"
            && run["head_sha"] == sha
            && run["path"] == CI,
        "Unexpected main push workflow"
    );
    Ok(Some(run.clone()))
}

fn completion_time(value: &Value) -> Result<time::PrimitiveDateTime> {
    let s = value.as_str().context("Missing job completion time")?;
    let format =
        time::macros::format_description!("[year]-[month]-[day]T[hour]:[minute]:[second]Z");
    let when = time::PrimitiveDateTime::parse(s, format)?;
    ensure!(
        s.len() == 20 && when.year() > 0,
        "Invalid job completion time"
    );
    Ok(when)
}

pub fn required(run: &Value, jobs: &Value) -> Result<Value> {
    let attempt = run_url(run)?;
    let mut matches = records(jobs, "jobs", "Required job list")?
        .iter()
        .filter(|j| j["name"] == "Required");
    let job = matches
        .next()
        .with_context(|| format!("Missing Required job {attempt}"))?;
    ensure!(matches.next().is_none(), "Ambiguous Required job {attempt}");
    ensure!(
        job["run_id"] == run["id"]
            && job["run_attempt"] == run["run_attempt"]
            && job["head_sha"] == run["head_sha"]
            && job["status"] == "completed"
            && job["conclusion"] == "success",
        "Stale or unsuccessful Required job {attempt}"
    );
    completion_time(&job["completed_at"])
        .with_context(|| format!("Invalid Required completion time {attempt}"))?;
    Ok(job.clone())
}

pub fn push_path(sha: &str) -> String {
    format!("actions/workflows/ci.yml/runs?event=push&branch=main&head_sha={sha}")
}

pub fn jobs_path(run: &Value) -> Result<String> {
    Ok(format!(
        "actions/runs/{}/jobs?filter=latest",
        id(run, "id")?
    ))
}

/// A preview or a Markdown-only push may use only this exact main push.
/// Unavailable evidence is an error, never permission to select an older result.
pub fn required_state(api: &mut GitHub, sha: &str) -> Result<&'static str> {
    query_state(sha, |path| api.get(path))
}

/// A finished result of CI on `main`.
#[derive(Debug, PartialEq, Eq)]
pub struct MainResult {
    pub sha: String,
    pub url: String,
    pub passed: bool,
}

/// The newest `main` push that has a result. Skip unfinished pushes and those
/// that a newer push replaced before they ran, so waiting is never needed.
/// GitHub also calls a run canceled when a job timed out or someone stopped it.
/// Its failed `Required` job tells those from a replaced push.
pub fn main_result(mut get: impl FnMut(&str) -> Result<Value>) -> Result<Option<MainResult>> {
    let data = get("actions/workflows/ci.yml/runs?event=push&branch=main&per_page=20")?;
    let runs = data["workflow_runs"]
        .as_array()
        .context("Missing main push runs")?;
    for run in runs {
        let sha = run["head_sha"].as_str().unwrap_or_default();
        ensure!(
            run["event"] == "push"
                && run["head_branch"] == "main"
                && run["path"] == CI
                && valid_sha(sha),
            "Unexpected main push workflow"
        );
        if run["status"].as_str().context("Missing workflow status")? != "completed" {
            continue;
        }
        let passed = match run["conclusion"]
            .as_str()
            .context("Missing workflow conclusion")?
        {
            "success" => {
                required(run, &get(&jobs_path(run)?)?)?;
                true
            }
            "cancelled" => {
                let jobs = get(&jobs_path(run)?)?;
                let failed = records(&jobs, "jobs", "main push jobs")?
                    .iter()
                    .any(|j| j["name"] == "Required" && j["conclusion"] == "failure");
                if !failed {
                    continue;
                }
                false
            }
            _ => false,
        };
        return Ok(Some(MainResult {
            sha: sha.to_owned(),
            url: run_url(run)?,
            passed,
        }));
    }
    Ok(None)
}

fn query_state(sha: &str, mut get: impl FnMut(&str) -> Result<Value>) -> Result<&'static str> {
    ensure!(valid_sha(sha), "Expected a full commit SHA");
    let Some(run) = main_push(&get(&push_path(sha))?, sha)? else {
        return Ok("missing");
    };
    if run["status"].as_str().context("Missing workflow status")? != "completed" {
        return Ok("running");
    }
    if run["conclusion"]
        .as_str()
        .context("Missing workflow conclusion")?
        != "success"
    {
        return Ok("failed");
    }
    required(&run, &get(&jobs_path(&run)?)?)?;
    Ok("success")
}

#[cfg(test)]
mod tests;
