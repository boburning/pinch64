// SPDX-License-Identifier: GPL-3.0-or-later

//! Read-only measurements. Timing samples never authorize delivery.
//! Keep the accepted push contract separate from PR source.
mod contract;
mod observe;
mod report;
#[cfg(test)]
mod tests;

use anyhow::{Context, Result, ensure};
use clap::Args;
use contract::Contract;
use pinch64_ci::{CI, GitHub, REPO, capture, records, valid_sha};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    process::{Command, ExitCode},
    time::Duration,
};
use time::{OffsetDateTime, PrimitiveDateTime, macros::format_description};

const UTC: &[time::format_description::BorrowedFormatItem<'_>] =
    format_description!("[year]-[month]-[day]T[hour]:[minute]:[second]Z");

#[derive(Args)]
pub struct Metrics {
    /// Inclusive UTC date or timestamp (YYYY-MM-DD or YYYY-MM-DDThh:mm:ssZ).
    start: String,
    /// Exclusive end in the same format.
    end: String,
    /// Only main pushes and merged PRs.
    #[arg(long)]
    main: bool,
}

fn bound(s: &str) -> Result<PrimitiveDateTime> {
    Ok(PrimitiveDateTime::parse(
        &if s.len() == 10 {
            format!("{s}T00:00:00Z")
        } else {
            s.to_string()
        },
        UTC,
    )?)
}

fn seconds(start: &str, end: &str) -> Result<Option<u64>> {
    let interval = PrimitiveDateTime::parse(end, UTC)? - PrimitiveDateTime::parse(start, UTC)?;
    Ok(interval.whole_seconds().try_into().ok())
}

fn interval(start: Option<&str>, end: Option<&str>) -> Result<Option<u64>> {
    start
        .zip(end)
        .map(|(s, e)| seconds(s, e))
        .transpose()
        .map(Option::flatten)
}

fn git(args: &[&str]) -> Result<String> {
    let (ok, text) = capture(
        Command::new("git").arg("--no-replace-objects").args(args),
        None,
        Duration::from_secs(30),
    )?;
    ensure!(
        ok,
        "Cannot read integrated main history. Fetch origin main before measuring."
    );
    Ok(text)
}

fn runs(
    mut get: impl FnMut(&str) -> Result<Value>,
    event: &str,
    window: &str,
) -> Result<Vec<Value>> {
    let mut count = None;
    let mut all = vec![];
    for page in 1..=10 {
        let batch = get(&format!(
            "actions/runs?event={event}&created={window}&per_page=100&page={page}"
        ))?;
        let n = batch["total_count"]
            .as_u64()
            .context("Invalid Actions result count")?;
        ensure!(
            n < 1000 && *count.get_or_insert(n) == n,
            "Run list too large or changing. Narrow the window."
        );
        let rows = batch["workflow_runs"]
            .as_array()
            .context("Missing workflow runs")?;
        all.extend_from_slice(rows);
        if rows.is_empty() || all.len() as u64 >= n {
            break;
        }
    }
    let page = json!({"total_count":count,"workflow_runs":all});
    records(&page, "workflow_runs", "Actions runs")?;
    Ok(all)
}

fn merges(
    mut get: impl FnMut(&str) -> Result<Value>,
    start: &str,
    end: &str,
) -> Result<Vec<Value>> {
    let mut seen = BTreeSet::new();
    let mut merges = vec![];
    for page in 1..=100 {
        let batch = get(&format!(
            "pulls?state=closed&base=main&sort=updated&direction=desc&per_page=100&page={page}"
        ))?;
        let rows = batch.as_array().context("Invalid PR list")?;
        for pr in rows {
            let number = pr["number"].as_u64().context("Invalid PR number")?;
            ensure!(
                number > 0 && seen.insert(number),
                "PR list changed while reading. Retry."
            );
            if let Some(stamp) = pr["merged_at"].as_str()
                && stamp >= start
                && stamp < end
            {
                ensure!(
                    pr["merge_commit_sha"].as_str().is_some_and(valid_sha),
                    "Invalid merge commit"
                );
                merges.push(pr.clone());
            }
        }
        if rows.len() < 100
            || rows.last().unwrap()["updated_at"]
                .as_str()
                .context("Missing update time")?
                < start
        {
            return Ok(merges);
        }
    }
    anyhow::bail!("Too many PRs. Choose a later window.")
}

impl Metrics {
    fn collect(&self, api: &mut GitHub) -> Result<Value> {
        let (start, end) = (bound(&self.start)?, bound(&self.end)?);
        ensure!(end > start, "End must be after start");
        let window = format!(
            "{}..{}",
            start.format(UTC)?,
            (end - time::Duration::SECOND).format(UTC)?
        );
        let observed = OffsetDateTime::now_utc().format(UTC)?;
        let tip = api.get("git/ref/heads/main")?;
        let tip = tip["object"]["sha"]
            .as_str()
            .filter(|s| valid_sha(s))
            .context("Invalid main tip")?;
        let revisions = git(&["rev-list", "--first-parent", tip])?;
        let history: Vec<_> = revisions.lines().collect();
        ensure!(history.first() == Some(&tip), "Incomplete main history");
        let prs = merges(|s| api.get(s), &start.format(UTC)?, &end.format(UTC)?)?;
        let checkout = Contract::parse(&fs::read_to_string(CI)?)?;
        let mut rows = vec![];
        for event in ["pull_request", "push&branch=main"] {
            if self.main && event == "pull_request" {
                continue;
            }
            for run in runs(|s| api.get(s), event, &window)? {
                let sha = run["head_sha"]
                    .as_str()
                    .filter(|s| valid_sha(s))
                    .context("Invalid run SHA")?;
                let push = event != "pull_request";
                ensure!(
                    run["repository"]["full_name"] == REPO
                        && run["event"] == if push { "push" } else { "pull_request" }
                        && (!push || run["head_branch"] == "main"),
                    "Unexpected run {}",
                    run["id"]
                );
                let jobs = api.get(&format!(
                    "actions/runs/{}/jobs?filter=all&per_page=100",
                    run["id"]
                ))?;
                let jobs = records(&jobs, "jobs", "run jobs")?;
                let integrated;
                let contract = if push && run["path"] == CI && history.contains(&sha) {
                    integrated =
                        Contract::parse(&git(&["cat-file", "blob", &format!("{sha}:{CI}")])?)?;
                    &integrated
                } else {
                    &checkout
                };
                rows.push(observe::observe(&run, jobs, contract)?);
            }
        }
        let mut output = report::summary(&rows, &prs, &history)?;
        output["window"] = json!(window);
        output["main_only"] = json!(self.main);
        output["read_started_at"] = json!(observed);
        output["rest_reads"] = json!(api.reads);
        Ok(output)
    }

    pub fn run(self) -> ExitCode {
        match self.collect(&mut GitHub::default()) {
            Ok(result) => {
                println!("{result:#}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("Incomplete metrics: {e:#}");
                ExitCode::from(2)
            }
        }
    }
}
