// SPDX-License-Identifier: GPL-3.0-or-later

use super::{
    Api, check_pr,
    progress::{History, Progress},
    workflows,
};
use anyhow::{Context, Result, bail, ensure};
use pinch64_ci::{
    CI, WEB, jobs_path, main_push, pr_runs, push_path, required, run_url, successful, valid_sha,
};
use serde_json::Value;
use std::{collections::BTreeSet, path::Path, time::Duration};

/// GitHub can take a moment to list the runs of a fresh push. Past this grace
/// an expected workflow that is still unlisted will normally not appear by waiting,
/// for example when a path filter missed the change or the PR closed. Stop
/// then and keep the rest of the job budget. The grace runs from the start of
/// the wait. The value comes from #1330 and was not measured.
const LISTING_GRACE: Duration = Duration::from_secs(60);

pub(super) struct Watch<'a> {
    number: Option<u64>,
    commits: &'a [String],
    directory: &'a Path,
    expected: BTreeSet<String>,
    target: String,
    /// The PR was a draft at the first read, before any waiting.
    pub draft: bool,
    first: bool,
    last_pr: Duration,
    seen: History,
    progress: Progress,
    others: Progress,
}

pub(super) struct Success {
    pub message: String,
    pub pr: Option<Value>,
}

fn main_tip(api: &mut impl Api) -> Result<String> {
    let data = api.read("git/ref/heads/main")?;
    let sha = data["object"]["sha"]
        .as_str()
        .filter(|s| valid_sha(s))
        .context("Invalid main tip")?;
    Ok(sha.into())
}

fn ancestor(api: &mut impl Api, older: &str, newer: &str) -> Result<()> {
    if older != newer {
        let comparison = api.read(&format!("compare/{older}...{newer}?per_page=1"))?;
        ensure!(
            comparison["status"] == "ahead" && comparison["merge_base_commit"]["sha"] == older,
            "Cannot prove {newer} contains {older}"
        );
    }
    Ok(())
}

impl<'a> Watch<'a> {
    pub fn start(
        api: &mut impl Api,
        number: Option<u64>,
        commits: &'a [String],
        directory: &'a Path,
    ) -> Result<(Self, Duration)> {
        let mut budget = Duration::from_secs(2700);
        let mut expected = BTreeSet::new();
        let mut target = commits[0].clone();
        let mut draft = false;
        if let Some(number) = number {
            let pr = check_pr(api, number, &target)?;
            draft = pr["draft"] == true;
            let count = pr["changed_files"]
                .as_u64()
                .context("Missing PR file count")?;
            let paths = workflows::changed_paths(count, |page| {
                api.read(&format!("pulls/{number}/files?per_page=100&page={page}"))
            })?;
            let selected = workflows::selected(&paths, directory)?;
            ensure!(
                selected.contains_key(CI),
                "Missing CI trigger in the trusted checkout"
            );
            let minutes = *selected.values().max().unwrap();
            let seconds = minutes
                .checked_add(10)
                .and_then(|m| m.checked_mul(60))
                .context("Invalid workflow timeout")?;
            budget = Duration::from_secs(seconds);
            expected.extend(selected.into_keys());
        } else if commits.len() > 1 {
            target = main_tip(api)?;
        }
        Ok((
            Self {
                number,
                commits,
                directory,
                expected,
                target,
                draft,
                first: true,
                last_pr: Duration::ZERO,
                seen: History::default(),
                progress: Progress::default(),
                others: Progress::default(),
            },
            budget,
        ))
    }

    fn pull_request(
        &mut self,
        api: &mut impl Api,
        number: u64,
        elapsed: Duration,
        refresh: bool,
    ) -> Result<Option<Value>> {
        let sha = &self.target;
        if refresh
            || elapsed.saturating_sub(self.last_pr) + super::JOB_REFRESH >= Duration::from_secs(300)
        {
            check_pr(api, number, sha)?;
            self.last_pr = elapsed;
        }
        let Some(data) = api.fetch(
            &format!("actions/runs?event=pull_request&head_sha={sha}&per_page=100"),
            true,
        )?
        else {
            self.progress
                .observe(api, &mut self.seen, Some(number), None)?;
            return Ok(None);
        };
        let runs = pr_runs(&data, number, sha)?;
        if data["workflow_runs"].as_array().unwrap().iter().any(|row| {
            row["head_sha"] == *sha && row["pull_requests"].as_array().is_none_or(Vec::is_empty)
        }) {
            check_pr(api, number, sha)?;
            bail!("Unconfirmed PR workflow association. Check Actions.");
        }
        let paths: BTreeSet<_> = runs
            .iter()
            .map(|r| r["path"].as_str().unwrap().to_owned())
            .collect();
        self.expected.extend(paths.iter().cloned());
        if !self
            .progress
            .observe(api, &mut self.seen, Some(number), Some(runs))?
        {
            return Ok(None);
        }
        let mut complete = true;
        for run in &self.progress.runs {
            complete &= successful(run)?;
        }
        let missing: Vec<_> = self.expected.difference(&paths).cloned().collect();
        self.progress.pending(&missing)?;
        if !missing.is_empty() {
            api.reset();
            if elapsed >= LISTING_GRACE {
                check_pr(api, number, sha)?;
                bail!(
                    "Missing CI for this PR and head after {}s: {}",
                    LISTING_GRACE.as_secs(),
                    missing.join(", ")
                );
            }
        } else if complete {
            return Ok(self.progress.runs.iter().find(|r| r["path"] == CI).cloned());
        }
        Ok(None)
    }

    fn main(&mut self, api: &mut impl Api) -> Result<(String, Option<Value>)> {
        let sha = &self.target;
        let Some(data) = api.fetch(&push_path(sha), true)? else {
            self.progress.observe(api, &mut self.seen, None, None)?;
            return Ok((sha.clone(), None));
        };
        let Some(run) = main_push(&data, sha)? else {
            ensure!(
                self.seen.previous(sha).is_none(),
                "Missing previously observed main CI for {sha}"
            );
            self.progress.runs.clear();
            self.progress.pending(&[format!("main CI for {sha}")])?;
            api.reset();
            if self.first {
                return Ok((sha.clone(), None));
            }
            let tip = main_tip(api)?;
            ensure!(&tip != sha, "Missing push CI for {sha}. Check Actions.");
            eprintln!("Main {sha} no push run listed, following {tip}");
            return Ok((tip, None));
        };
        if !self
            .progress
            .observe(api, &mut self.seen, None, Some(vec![run.clone()]))?
        {
            return Ok((sha.clone(), None));
        }
        self.progress.pending(&[])?;
        if run["status"] != "completed" {
            return Ok((sha.clone(), None));
        }
        let tip = main_tip(api)?;
        if run["conclusion"] == "cancelled" && &tip != sha {
            api.reset();
            eprintln!("Main {sha} cancelled {} following {tip}", run_url(&run)?);
            return Ok((tip, None));
        }
        successful(&run)?;
        ancestor(api, sha, &tip)?;
        for merge in self.commits {
            ancestor(api, merge, sha)?;
        }
        Ok((sha.clone(), Some(run)))
    }

    /// A covering push cannot erase a previous named failure. Re-read all
    /// named attempts without validators before accepting the whole group.
    fn settled(&mut self, api: &mut impl Api, final_read: bool) -> Result<bool> {
        let mut current = vec![];
        let mut visited = BTreeSet::new();
        for sha in self.commits {
            if sha == &self.target || !visited.insert(sha) {
                continue;
            }
            let previous = self.seen.previous(sha);
            let data = api.fetch(&push_path(sha), previous.is_some() && !final_read)?;
            match data {
                None => current.push(previous.context("No cached observation")?.clone()),
                Some(data) => {
                    if let Some(run) = main_push(&data, sha)? {
                        current.push(run);
                    } else {
                        ensure!(
                            previous.is_none(),
                            "Missing previously observed main CI for {sha}"
                        );
                    }
                }
            }
        }
        if !self
            .others
            .observe(api, &mut self.seen, None, Some(current))?
        {
            return Ok(false);
        }
        self.others.pending(&[])?;
        let mut settled = true;
        for run in &self.others.runs {
            if run["status"] != "completed" {
                settled = false;
            } else if run["conclusion"] != "cancelled" {
                successful(run)?;
            }
        }
        Ok(settled)
    }

    pub fn inspect(
        &mut self,
        api: &mut impl Api,
        elapsed: Duration,
        refresh: bool,
    ) -> Result<Option<Success>> {
        let run = if let Some(number) = self.number {
            self.pull_request(api, number, elapsed, refresh)?
        } else {
            let (next, mut run) = self.main(api)?;
            if self.commits.len() > 1 && !self.settled(api, run.is_some())? && run.is_some() {
                api.reset();
                run = None;
            }
            self.first = self.target != next;
            self.target = next;
            run
        };
        let Some(run) = run else {
            return Ok(None);
        };
        let job = required(&run, &api.read(&jobs_path(&run)?)?)?;
        let platforms = self.progress.platforms(api, self.directory)?;
        let pr = self
            .number
            .map(|n| check_pr(api, n, &self.target))
            .transpose()?;
        let mut message = format!(
            "Required passed on {} at {} {}\n{WEB}/actions/runs/{}/job/{}",
            self.target,
            job["completed_at"].as_str().context("Invalid completion")?,
            run_url(&run)?,
            run["id"],
            job["id"]
        );
        for status in platforms {
            message.push_str(&format!("\n{status}"));
        }
        if self.number.is_none() && (self.commits.len() > 1 || self.target != self.commits[0]) {
            message.push_str(&format!("\nCovers main {}", self.commits.join(" ")));
        }
        Ok(Some(Success { message, pr }))
    }

    pub fn pending(&self) -> String {
        let items = [&self.progress.last, &self.others.last]
            .into_iter()
            .map(String::as_str)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>();
        if items.is_empty() {
            self.target.clone()
        } else {
            items.join(", ")
        }
    }
}
