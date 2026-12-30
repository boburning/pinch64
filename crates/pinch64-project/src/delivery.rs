// SPDX-License-Identifier: GPL-3.0-or-later

//! Implementation dispositions reuse the live CI validators. A merged PR
//! with missing Actions associations additionally needs the tested merge,
//! checkout log and issue event history to agree.

use crate::api::Api;
use crate::model::{API, history, id, list, text, timestamp};
use anyhow::{Context, Result, ensure};
use pinch64_ci::{
    CI, REPO, WEB, associated, main_push, main_result, pr_run, records, required, run_url,
    successful, valid_sha,
};
use regex::Regex;
use serde_json::{Value, json};
use std::collections::HashSet;

pub fn public_link(value: &Value) -> Result<&str> {
    let value = text(value)?;
    ensure!(
        value
            .strip_prefix("https://")
            .and_then(|tail| tail.split('/').next())
            .is_some_and(|host| !host.is_empty() && !host.contains(['@', '\\', '?', '#']))
            && !value.chars().any(|c| c.is_whitespace() || c.is_control()),
        "Provide public HTTPS evidence links. Keep private paths and inputs out of dispositions."
    );
    Ok(value)
}

fn review(api: &mut dyn Api, n: u64, supplied: &Value) -> Result<String> {
    ensure!(
        supplied["review_confirmed"] == true,
        "Assess the independent review before reporting completion"
    );
    let url = public_link(&supplied["review_url"])?;
    let suffix = url
        .strip_prefix(&format!("{WEB}/pull/{n}#"))
        .context("Link the review on the applicable PR")?;
    let (kind, number) = suffix.split_once('-').context("Missing review ID")?;
    let number = number.parse::<u64>()?;
    ensure!(
        number > 0 && suffix == format!("{kind}-{number}"),
        "Invalid review ID"
    );
    let record = match kind {
        "issuecomment" => {
            let row = api.get(&format!("{API}/issues/comments/{number}"))?;
            ensure!(
                row["issue_url"] == format!("https://api.github.com/{API}/issues/{n}"),
                "Review comment belongs to another PR"
            );
            row
        }
        "pullrequestreview" => {
            let row = api.get(&format!("{API}/pulls/{n}/reviews/{number}"))?;
            ensure!(
                row["commit_id"] == supplied["head"],
                "Review submission does not cover the declared head"
            );
            row
        }
        _ => anyhow::bail!("Link the independent review record on this PR"),
    };
    ensure!(
        record.get("id").is_none_or(|v| v == number),
        "Unexpected review identity"
    );
    text(&record["body"]).context("Review record has no substantive assessment")?;
    Ok(url.to_owned())
}

fn identity(pr: &Value) -> Value {
    json!([
        pr["number"],
        pr["merged"],
        pr["base"]["ref"],
        pr["base"]["repo"]["full_name"],
        pr["head"]["sha"],
        pr["head"]["ref"],
        pr["head"]["repo"]["full_name"],
        pr["merge_commit_sha"],
        pr["created_at"],
        pr["merged_at"]
    ])
}

fn jobs(api: &mut dyn Api, run: &Value) -> Result<Value> {
    api.get(&format!(
        "{API}/actions/runs/{}/jobs?filter=latest",
        id(&run["id"])?
    ))
}

fn checkout_job<'a>(runs: &'a Value, run: &Value) -> Result<(&'a Value, u64)> {
    let mut matches = records(runs, "jobs", "historical PR jobs")?
        .iter()
        .filter(|j| j["name"] == "Select native checks");
    let job = matches
        .next()
        .context("Historical checkout job is missing")?;
    ensure!(
        matches.next().is_none()
            && job["run_id"] == run["id"]
            && job["run_attempt"] == run["run_attempt"]
            && job["head_sha"] == run["head_sha"]
            && successful(job)?,
        "Historical checkout job does not match the successful run attempt"
    );
    let mut matches = list(&job["steps"])?
        .iter()
        .filter(|s| s["name"] == "Check out the tested source");
    let step = matches
        .next()
        .context("Historical checkout step is missing")?;
    ensure!(
        matches.next().is_none()
            && step["status"] == "completed"
            && step["conclusion"] == "success",
        "Historical checkout step is ambiguous or unsuccessful"
    );
    Ok((job, id(&step["number"])?))
}

/// Never replay any job output, even in an error. Accept exactly one
/// fetch, checkout and tested object observation from this known job.
fn tested_commit(log: &str, n: u64) -> Result<String> {
    let stamp = Regex::new(r"^[0-9]{4}-[0-9]{2}-[0-9]{2}T\S+[ \t]")?;
    let lines = log
        .lines()
        .map(|line| stamp.replace(line, ""))
        .collect::<Vec<_>>()
        .join("\n");
    let fetch = Regex::new(
        r"(?m)^\[command\][^\n]*\bgit\b[^\n]*\bfetch\b[^\n]* \+([0-9a-f]{40}):refs/remotes/pull/([0-9]+)/merge$",
    )?;
    let checkout = Regex::new(
        r"(?m)^\[command\][^\n]*\bgit checkout --progress --force refs/remotes/pull/([0-9]+)/merge$",
    )?;
    let observed = Regex::new(r"(?m)^\[command\][^\n]*\bgit log -1 --format=%H\n([0-9a-f]{40})$")?;
    let mut fetched = fetch.captures_iter(&lines);
    let mut checked = checkout.captures_iter(&lines);
    let mut tested = observed.captures_iter(&lines);
    let commit = tested.next().context("Missing tested commit")?[1].to_owned();
    let n = n.to_string();
    ensure!(
        tested.next().is_none()
            && fetched.next().is_some_and(|m| m[1] == commit && m[2] == n)
            && fetched.next().is_none()
            && checked.next().is_some_and(|m| m[1] == n)
            && checked.next().is_none(),
        "Historical checkout log has missing or conflicting PR identity"
    );
    Ok(commit)
}

fn historical(api: &mut dyn Api, pr: &Value, n: u64, run: &Value) -> Result<Value> {
    let opened = timestamp(&pr["created_at"])?;
    let merged = timestamp(&pr["merged_at"])?;
    let created = timestamp(&run["created_at"])?;
    ensure!(
        pr["number"] == n
            && run["pull_requests"] == json!([])
            && run["repository"]["full_name"] == REPO
            && run["head_repository"]["full_name"] == pr["head"]["repo"]["full_name"]
            && run["head_branch"] == pr["head"]["ref"]
            && opened <= created
            && created <= merged,
        "Historical CI repository, branch or time is unconfirmed"
    );
    let events = history(api, n)?;
    let mut seen = HashSet::new();
    let mut merges = 0;
    for event in &events {
        let number = id(&event["id"])?;
        let when = timestamp(&event["created_at"])?;
        ensure!(
            seen.insert(number)
                && event["url"] == format!("https://api.github.com/{API}/issues/events/{number}")
                && when >= opened,
            "Incomplete or conflicting historical PR events"
        );
        match text(&event["event"])? {
            "base_ref_changed" | "automatic_base_change_succeeded" => {
                anyhow::bail!("Historical CI for a retargeted PR needs explicit assessment")
            }
            "merged" => {
                ensure!(
                    event["commit_id"] == pr["merge_commit_sha"] && when == merged,
                    "Conflicting historical PR merge event"
                );
                merges += 1;
            }
            _ => {}
        }
    }
    ensure!(
        merges == 1,
        "Historical PR merge event is missing or ambiguous"
    );
    let data = jobs(api, run)?;
    let (job, step) = checkout_job(&data, run)?;
    let checkout = id(&job["id"])?;
    let tested = tested_commit(&api.job_log(checkout)?, n)?;
    let commit = api.get(&format!("{API}/git/commits/{tested}"))?;
    let parents = list(&commit["parents"])?;
    ensure!(
        commit["sha"] == tested
            && parents.len() == 2
            && valid_sha(text(&parents[0]["sha"])?)
            && parents[1]["sha"] == run["head_sha"],
        "Historical tested merge does not contain the reviewed PR head"
    );
    let required = required(run, &jobs(api, run)?)?;
    ensure!(
        timestamp(&required["completed_at"])? <= merged,
        "Historical Required result did not finish before merge"
    );
    ensure!(
        identity(&api.get(&format!("{API}/pulls/{n}"))?) == identity(pr),
        "Merged PR identity changed during historical verification"
    );
    Ok(
        json!({"route":"historical checkout and issue events","checkout_job":checkout,"checkout_step":step,
        "tested_merge":tested,"tested_base":parents[0]["sha"],"issue_events_read":events.len(),
        "limits":"Retargeted PRs and unavailable, expired or unfamiliar logs stay unconfirmed."}),
    )
}

fn missing_association(run: &Value, pr: &Value) -> Result<bool> {
    if run["pull_requests"] != json!([]) {
        return Ok(false);
    }
    let incomplete = "Unassociated PR workflow identity is incomplete. Relevance is unknown.";
    let branch = text(&run["head_branch"]).context(incomplete)?;
    let target = text(&pr["head"]["ref"]).context(incomplete)?;
    let origin = text(&run["head_repository"]["full_name"]).context(incomplete)?;
    let repo = text(&run["repository"]["full_name"]).context(incomplete)?;
    let head = text(&pr["head"]["repo"]["full_name"]).context(incomplete)?;
    let name = Regex::new(r"^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$")?;
    ensure!(
        !branch.chars().any(char::is_whitespace)
            && !target.chars().any(char::is_whitespace)
            && [origin, repo, head].iter().all(|v| name.is_match(v)),
        "{incomplete}"
    );
    Ok(branch == target && origin == head && repo == REPO)
}

fn completed(
    api: &mut dyn Api,
    pr: &Value,
    n: u64,
    sha: &str,
    expected: u64,
) -> Result<(Value, Value)> {
    let data = api.get(&format!(
        "{API}/actions/runs?event=pull_request&head_sha={sha}&per_page=100"
    ))?;
    let native = pr_run(&data, n, sha)?;
    let mut selected = None;
    for row in records(&data, "workflow_runs", "completed PR workflow list")? {
        if row["head_sha"] != sha || row["event"] != "pull_request" {
            continue;
        }
        if associated(row, n, sha)? || missing_association(row, pr)? {
            ensure!(successful(row)?, "A relevant PR workflow is incomplete");
            if text(&row["path"])? == CI {
                ensure!(selected.replace(row).is_none(), "Ambiguous PR CI");
            }
        }
    }
    let run = selected.context("No qualifying PR CI run")?;
    ensure!(
        run["id"] == expected && id(&run["run_attempt"]).is_ok(),
        "Supplied PR CI workflow or attempt differs"
    );
    let proof = if let Some(native) = native {
        ensure!(
            native["id"] == expected,
            "Supplied PR CI differs from qualifying native run"
        );
        required(run, &jobs(api, run)?)?;
        json!({"route":"native PR association"})
    } else {
        historical(api, pr, n, run)?
    };
    Ok((run.clone(), proof))
}

fn contains(api: &mut dyn Api, newer: &str, older: &str) -> Result<bool> {
    if older == newer {
        return Ok(true);
    }
    let data = api.get(&format!("{API}/compare/{older}...{newer}?per_page=1"))?;
    match text(&data["status"])? {
        "ahead" if data["merge_base_commit"]["sha"] == older => Ok(true),
        "behind" | "diverged" => Ok(false),
        _ => anyhow::bail!("Cannot compare {newer} with {older}"),
    }
}

fn ancestor(api: &mut dyn Api, older: &str, newer: &str) -> Result<()> {
    ensure!(
        contains(api, newer, older)?,
        "Cannot prove {newer} contains {older}"
    );
    Ok(())
}

/// The supplied `main` push passed and contains every merge.
fn covered(api: &mut dyn Api, merges: &[&str], target: &str, tip: &str) -> Result<Value> {
    ensure!(
        valid_sha(target),
        "Supply a main SHA that passed CI, or omit main_sha"
    );
    let data = api.get(&format!(
        "{API}/actions/workflows/ci.yml/runs?event=push&branch=main&head_sha={target}"
    ))?;
    let run = main_push(&data, target)?.context("This main SHA has no CI run")?;
    ensure!(successful(&run)?, "This main CI run has not passed");
    ancestor(api, target, tip)?;
    for merge in merges {
        ancestor(api, merge, target)?;
    }
    let job = required(&run, &jobs(api, &run)?)?;
    Ok(json!({"main_sha":target,"main_ci":run_url(&run)?,
        "required_completed_at":job["completed_at"]}))
}

/// Without a supplied push, do not wait for one. Refuse only while the newest
/// finished result fails on a commit that contains a merge.
fn integration(api: &mut dyn Api, merges: &[&str], tip: &str) -> Result<Value> {
    for merge in merges {
        ancestor(api, merge, tip)?;
    }
    let mut covers = !merges.is_empty();
    if let Some(newest) = main_result(|path| api.get(&format!("{API}/{path}")))? {
        for merge in merges {
            let contained = contains(api, &newest.sha, merge)?;
            ensure!(
                !contained || newest.passed,
                "main CI failed with this merge at {}. Check for an existing fix, or claim one and fix it forward. Run this again after main passes, or supply main_sha of a passing push that contains the merge.",
                newest.url
            );
            covers &= contained;
        }
        if covers {
            return Ok(json!({"main_sha":newest.sha,"main_ci":newest.url}));
        }
    }
    Ok(json!({"main_sha":tip,"main_ci":"not finished for this merge"}))
}

pub fn verify(api: &mut dyn Api, packet: &Value) -> Result<Value> {
    if packet["kind"] != "implementation" || packet["outcome"] != "completed" {
        return Ok(
            json!({"kind":packet["kind"],"ci":"Assess the applicable disposition separately."}),
        );
    }
    let supplied = list(&packet["pull_requests"])?;
    ensure!(
        !supplied.is_empty(),
        "Completed implementation needs applicable PR evidence"
    );
    let mut merges = Vec::new();
    let mut evidence = Vec::new();
    for entry in supplied {
        let n = id(&entry["number"])?;
        let sha = text(&entry["head"])?;
        let merge = text(&entry["merge"])?;
        let pr = api.get(&format!("{API}/pulls/{n}"))?;
        ensure!(
            pr["merged"] == true
                && pr["base"]["ref"] == "main"
                && pr["base"]["repo"]["full_name"] == REPO
                && pr.get("number").is_none_or(|number| number == n)
                && pr["head"]["sha"] == sha
                && pr["merge_commit_sha"] == merge
                && valid_sha(sha)
                && valid_sha(merge),
            "PR identity, merge or reviewed head is missing"
        );
        let url = review(api, n, entry)?;
        let (run, proof) = completed(api, &pr, n, sha, id(&entry["pr_ci_run"])?)?;
        merges.push(merge);
        evidence.push(json!({"pr":n,"head":sha,"merge":merge,"pr_ci":run_url(&run)?,"review":url,"ci_identity":proof}));
    }
    let data = api.get(&format!("{API}/git/ref/heads/main"))?;
    let tip = text(&data["object"]["sha"])?;
    ensure!(valid_sha(tip), "Invalid main tip");
    let mut result = match &packet["main_sha"] {
        Value::Null => integration(api, &merges, tip)?,
        target => covered(api, &merges, text(target)?, tip)?,
    };
    result["pull_requests"] = json!(evidence);
    result["limits"] = json!("The caller assesses review quality and behavioral acceptance.");
    Ok(result)
}
