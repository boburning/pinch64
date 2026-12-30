// SPDX-License-Identifier: GPL-3.0-or-later
//! Finding a preview is read-only. Supplying a new state file authorizes one
//! request. Persist intent before dispatch, then reconcile only that ID. A
//! timeout, interruption, ambiguous response or restart must never repost.

use super::{
    history::{self, Publication},
    preview,
};
use crate::{
    inputs::{field, hex},
    interrupt,
};
use anyhow::{Context, Result, ensure};
use pinch64_ci::{GitHub, records, run_url, valid_sha};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::ExitCode,
    thread,
    time::{Duration, Instant},
};

const WORKFLOW: &str = "actions/workflows/release.yml";
const REFRESH: Duration = Duration::from_secs(40);
/// The longest chain of job limits in `release.yml`, in seconds: plan 50
/// minutes, reserve 5, a player 90 and publish 20. A shorter default gives up
/// on a run that is still inside its own limits. Queue time and a Release
/// already running come on top, so `--timeout` can raise it. A test in
/// `workflow.rs` compares this value with the workflows.
pub(super) const TIMEOUT: u64 = 165 * 60;

#[derive(clap::Args)]
pub struct Preview {
    /// Full merged revision on main.
    minimum: String,
    /// Request and follow a preview, or resume this private state file.
    #[arg(long)]
    state: Option<PathBuf>,
    /// Request another number for unchanged source.
    #[arg(long, requires = "state")]
    rebuild: bool,
    /// Total wait budget in seconds, including GitHub reads.
    #[arg(long, default_value_t=TIMEOUT, value_parser=clap::value_parser!(u64).range(1..))]
    timeout: u64,
    #[arg(long)]
    json: bool,
}

#[derive(Serialize, Deserialize, Debug)]
struct State {
    minimum: String,
    rebuild: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    request_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    run_attempt: Option<u64>,
}

impl State {
    fn read(path: &Path, args: &Preview) -> Result<Self> {
        let state: Self = serde_json::from_slice(&fs::read(path)?)?;
        ensure!(
            state.minimum == args.minimum && state.rebuild == args.rebuild,
            "state belongs to a different request"
        );
        if let Some(token) = &state.request_id {
            ensure!(
                token.len() == 32 && token.bytes().all(|b| b.is_ascii_hexdigit()),
                "invalid saved request ID"
            );
        }
        match (state.id, state.run_attempt) {
            (None, None) if state.request_id.is_some() => (),
            (Some(n), Some(attempt)) if n > 0 && attempt > 0 => (),
            _ => anyhow::bail!("invalid saved run identity"),
        }
        Ok(state)
    }

    fn save(&self, path: &Path, new: bool) -> Result<()> {
        let mut temp =
            tempfile::NamedTempFile::new_in(path.parent().context("invalid state path")?)?;
        serde_json::to_writer(&mut temp, self)?;
        temp.as_file().sync_all()?;
        if new {
            temp.persist_noclobber(path)?;
        } else {
            temp.persist(path)?;
        }
        Ok(())
    }

    fn follow_dispatch(&mut self, path: &Path, id: u64) -> Result<()> {
        ensure!(id > 0, "invalid dispatch run");
        self.id = Some(id);
        self.run_attempt = Some(1);
        self.save(path, false)
    }
}

fn suitable(
    api: &mut GitHub,
    minimum: &str,
    publisher: Option<&str>,
) -> Result<Option<Publication>> {
    for item in history::all(api.deadline)? {
        if publisher.is_some() && item.publisher.as_deref() != publisher {
            continue;
        }
        if history::contains(api, &item.source, minimum)?
            && history::contains(api, "main", &item.source)?
        {
            return Ok(Some(item));
        }
    }
    Ok(None)
}

fn main_release(run: &Value) -> bool {
    run["path"] == ".github/workflows/release.yml"
        && run["head_branch"] == "main"
        && matches!(
            run["event"].as_str(),
            Some("schedule" | "workflow_dispatch")
        )
}

fn choose_run(runs: &[Value], request_id: Option<&str>) -> Result<Option<Value>> {
    let runs = runs.iter().filter(|r| main_release(r));
    if let Some(id) = request_id {
        let title = format!("Preview {id}");
        let mut matches =
            runs.filter(|r| r["event"] == "workflow_dispatch" && r["display_title"] == title);
        let result = matches.next().cloned();
        ensure!(
            matches.next().is_none(),
            "ambiguous request ID, inspect Release runs"
        );
        return Ok(result);
    }
    let mut active = Vec::new();
    for run in runs.filter(|r| r["status"] != "completed") {
        run_url(run)?;
        active.push(run);
    }
    Ok(active
        .into_iter()
        .min_by_key(|r| (r["status"] != "in_progress", r["id"].as_u64()))
        .cloned())
}

fn find_run(api: &mut GitHub, token: Option<&str>) -> Result<Option<Value>> {
    // Only recent runs are relevant. Older attempts remain addressable by a saved ID.
    let data = api.get(&format!("{WORKFLOW}/runs?branch=main&per_page=100"))?;
    choose_run(
        data["workflow_runs"]
            .as_array()
            .context("missing Release runs")?,
        token,
    )
}

fn dispatch(api: &mut GitHub, state: &State) -> Result<Option<u64>> {
    let body = json!({"ref":"main","return_run_details":true,
        "inputs":{"minimum":state.minimum,"request_id":state.request_id,"rebuild":state.rebuild.to_string()}});
    let result = api.write("POST", &format!("{WORKFLOW}/dispatches"), &body)?;
    if result.is_null() {
        return Ok(None);
    }
    Ok(Some(
        result["workflow_run_id"]
            .as_u64()
            .filter(|n| *n > 0)
            .context("missing dispatch ID")?,
    ))
}

fn status(outcome: &str, reason: &str) -> Value {
    json!({"outcome":outcome,"reason":reason})
}

fn publication(item: Publication, outcome: &str) -> Result<Value> {
    let mut data = serde_json::to_value(item)?;
    data["outcome"] = json!(outcome);
    Ok(data)
}

fn completed(run: &Value, url: &str, token: Option<&str>, evidence: &mut Value) -> Result<bool> {
    ensure!(
        main_release(run) && run_url(run)? == url,
        "unexpected Release attempt"
    );
    if let Some(id) = token {
        ensure!(
            run["event"] == "workflow_dispatch",
            "unexpected Release event"
        );
        if run["display_title"] != format!("Preview {id}") {
            // GitHub may supply a placeholder while evaluating run-name.
            ensure!(
                run["status"] == "queued" && run["display_title"] == "Release",
                "unexpected Release title"
            );
            return Ok(false);
        }
    }
    let sha = field(run, "head_sha")?;
    ensure!(valid_sha(sha), "invalid workflow revision");
    evidence["workflow_sha"] = json!(sha);
    if run["status"] != "completed" {
        return Ok(false);
    }
    evidence["conclusion"] = json!(field(run, "conclusion")?);
    Ok(true)
}

fn outcome(
    jobs: &[Value],
    item: Option<Publication>,
    url: &str,
    evidence: &mut Value,
    mut covers: impl FnMut(&str) -> Result<bool>,
) -> Result<Value> {
    let mut blocked = false;
    let mut reused = false;
    for job in jobs {
        if let Some(steps) = job["steps"].as_array() {
            for step in steps.iter().filter(|s| s["conclusion"] == "success") {
                blocked |= step["name"] == "Preview eligibility blocked";
                reused |= step["name"] == "Reused published preview";
            }
        }
        if let Some((tag, sha)) = field(job, "name")?
            .strip_prefix("Publish ")
            .and_then(|s| s.split_once(" from "))
            && preview(tag).is_some()
            && valid_sha(sha)
        {
            ensure!(
                evidence["qualified_sha"].is_null(),
                "ambiguous publisher jobs"
            );
            evidence["qualified_sha"] = json!(sha);
            if job["conclusion"] != "skipped" {
                evidence["planned_tag"] = json!(tag);
            }
        }
    }
    if let Some(item) = item {
        if item.publisher.as_deref() != Some(url) {
            return publication(item, "reused");
        }
        if evidence["planned_tag"] != item.tag || evidence["qualified_sha"] != item.source {
            return Ok(status("failed", "publisher and selected source disagree"));
        }
        return publication(item, "published");
    }
    Ok(if blocked {
        status(
            "blocked",
            "inspect plan gates and main push Required for minimum",
        )
    } else if evidence["conclusion"] != "success" {
        status(
            "failed",
            "inspect the exact attempt and any superseding Release",
        )
    } else if let Some(sha) = evidence["qualified_sha"].as_str()
        && !covers(sha)?
    {
        status(
            "blocked",
            "adopted candidate predates minimum, request a fresh plan",
        )
    } else if !evidence["planned_tag"].is_null() || reused {
        status(
            "failed",
            "no complete matching publication, inspect tag, source and assets",
        )
    } else {
        status(
            "skipped",
            "no suitable publication, inspect plan and compatible main CI",
        )
    })
}

fn follow(
    api: &mut GitHub,
    path: &Path,
    mut state: State,
    end: Instant,
    evidence: &mut Value,
) -> Result<Value> {
    let mut first = true;
    while Instant::now() < end {
        if !first {
            // Keep the network interval. A local interrupt must not wait a
            // whole interval to print the request and attempt identifiers.
            let wake = (Instant::now() + REFRESH).min(end);
            while let Some(left) = wake.checked_duration_since(Instant::now()) {
                interrupt::check()?;
                thread::sleep(left.min(Duration::from_millis(200)));
            }
            if Instant::now() >= end {
                break;
            }
        }
        first = false;
        if state.id.is_none() {
            let Some(run) = find_run(api, state.request_id.as_deref())? else {
                continue;
            };
            state.follow_dispatch(path, run["id"].as_u64().context("missing run ID")?)?;
        }
        let url = run_url(&serde_json::to_value(&state)?)?;
        if evidence["run"] != url {
            eprintln!("Following {url}");
        }
        evidence["run"] = json!(url);
        let endpoint = format!(
            "actions/runs/{}/attempts/{}",
            state.id.context("missing run ID")?,
            state.run_attempt.context("missing attempt")?
        );
        let Some(run) = api.get_conditional(&endpoint)? else {
            continue;
        };
        if !completed(&run, &url, state.request_id.as_deref(), evidence)? {
            continue;
        }
        let data = api.get(&format!("{endpoint}/jobs?per_page=100"))?;
        let jobs = records(&data, "jobs", "Release jobs")?;
        let item = suitable(api, &state.minimum, state.rebuild.then_some(url.as_str()))?;
        return outcome(jobs, item, &url, evidence, |sha| {
            history::contains(api, sha, &state.minimum)
        });
    }
    Ok(status(
        "timeout",
        "resume with the same state file without dispatching again",
    ))
}

impl Preview {
    fn request(&self, api: &mut GitHub, end: Instant, evidence: &mut Value) -> Result<Value> {
        let minimum = &self.minimum;
        if !valid_sha(minimum) || !history::contains(api, "main", minimum)? {
            return Ok(status(
                "blocked",
                "minimum must be a full commit SHA on main",
            ));
        }
        if let Some(path) = &self.state
            && path.try_exists()?
        {
            let saved = State::read(path, self)?;
            if let Some(id) = &saved.request_id {
                evidence["request_id"] = json!(id);
            }
            return follow(api, path, saved, end, evidence);
        }
        if !self.rebuild
            && let Some(item) = suitable(api, minimum, None)?
        {
            return publication(item, "reused");
        }
        let active = find_run(api, None)?;
        if self.state.is_none() || (self.rebuild && active.is_some()) {
            if let Some(run) = active {
                return Ok(
                    json!({"outcome":"active","run":run_url(&run)?,"workflow_sha":field(&run,"head_sha")?,
                    "reason":"candidate not yet verified, reconcile after completion"}),
                );
            }
            return Ok(status(
                "missing",
                "no suitable published preview or active main release",
            ));
        }
        let path = self.state.as_deref().context("expected a state file")?;
        let mut state = State {
            minimum: minimum.clone(),
            rebuild: self.rebuild,
            id: None,
            run_attempt: None,
            request_id: None,
        };
        if let Some(run) = active {
            state.id = run["id"].as_u64();
            state.run_attempt = run["run_attempt"].as_u64();
        } else {
            let mut entropy = [0; 16];
            getrandom::fill(&mut entropy).map_err(|e| anyhow::anyhow!("request ID: {e}"))?;
            let id = hex(&entropy);
            evidence["request_id"] = json!(id);
            state.request_id = Some(id);
        }
        ensure!(Instant::now() < end, "deadline before dispatch");
        interrupt::check()?;
        state.save(path, true)?;
        if state.request_id.is_some() {
            let id = match dispatch(api, &state) {
                Ok(id) => id,
                Err(error) => {
                    evidence["dispatch_error"] = json!(format!("{error:#}"));
                    let Ok(Some(run)) = find_run(api, state.request_id.as_deref()) else {
                        return Ok(status(
                            "uncertain",
                            "inspect Release by request ID, then resume the same state",
                        ));
                    };
                    run["id"].as_u64()
                }
            };
            if let Some(id) = id {
                state.follow_dispatch(path, id)?;
            }
        }
        follow(api, path, state, end, evidence)
    }

    pub fn run(self) -> ExitCode {
        let mut evidence = json!({"minimum":self.minimum});
        let mut api = GitHub::default();
        api.deadline = Instant::now().checked_add(Duration::from_secs(self.timeout));
        let result = api.deadline.context("invalid wait budget").and_then(|end| {
            interrupt::listen()?;
            api.interrupted = Some(std::sync::Arc::clone(&interrupt::STOP));
            self.request(&mut api, end, &mut evidence)
        });
        let extra = result.unwrap_or_else(|err| {
            if interrupt::pending() {
                status("failed", "interrupted, resume with the same state file")
            } else if api.deadline.is_some_and(|end| Instant::now() >= end) {
                status(
                    "timeout",
                    "resume with the same state file without dispatching again",
                )
            } else {
                status("failed", &format!("{err:#}"))
            }
        });
        evidence
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        if self.json {
            println!("{evidence}");
        } else {
            for (key, value) in evidence.as_object().unwrap() {
                if let Some(text) = value.as_str() {
                    println!("{key}={text}");
                } else if !value.is_null() {
                    println!("{key}={value}");
                }
            }
        }
        if matches!(evidence["outcome"].as_str(), Some("published" | "reused")) {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SOURCE: &str = "1111111111111111111111111111111111111111";
    const TIP: &str = "2222222222222222222222222222222222222222";
    const TOKEN: &str = "99999999999999999999999999999999";
    const URL: &str = "https://github.com/boburning/pinch64/actions/runs/52/attempts/1";

    fn run() -> Value {
        json!({"id":52,"run_attempt":1,"path":".github/workflows/release.yml","head_branch":"main",
            "event":"workflow_dispatch","head_sha":TIP,"status":"completed","conclusion":"success",
            "display_title":format!("Preview {TOKEN}")})
    }
    fn item() -> Publication {
        Publication {
            tag: "v1.2.0-preview.10".into(),
            source: SOURCE.into(),
            publisher: Some(URL.into()),
            url: "https://example.org".into(),
            assets: Default::default(),
        }
    }

    #[test]
    fn pending_file_cannot_be_replaced_before_post_and_survives_a_lost_response() -> Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("private state");
        let mut args = Preview {
            minimum: SOURCE.into(),
            state: Some(path.clone()),
            rebuild: false,
            timeout: 10,
            json: true,
        };
        let saved = State {
            minimum: SOURCE.into(),
            rebuild: false,
            id: None,
            run_attempt: None,
            request_id: Some(TOKEN.into()),
        };
        saved.save(&path, true)?;
        assert!(saved.save(&path, true).is_err());
        let mut state = State::read(&path, &args)?;
        assert_eq!(state.request_id.as_deref(), Some(TOKEN));
        assert_eq!(state.id, None);
        state.follow_dispatch(&path, 52)?;
        assert_eq!(
            run_url(&serde_json::to_value(State::read(&path, &args)?)?)?,
            URL
        );
        args.rebuild = true;
        assert!(State::read(&path, &args).is_err());
        Ok(())
    }

    #[test]
    fn matching_attempt_can_gain_a_title_but_never_confirm_a_placeholder() -> Result<()> {
        let mut queued = run();
        queued["display_title"] = json!("Release");
        queued["status"] = json!("queued");
        let mut other = queued.clone();
        other["id"] = json!(91);
        other["status"] = json!("in_progress");
        let runs = [run(), queued.clone(), other];
        assert_eq!(choose_run(&runs, None)?.unwrap()["id"], 91);
        assert_eq!(choose_run(&runs, Some(TOKEN))?.unwrap(), run());
        assert!(choose_run(&[run(), run()], Some(TOKEN)).is_err());
        let mut evidence = json!({});
        assert!(!completed(&queued, URL, Some(TOKEN), &mut evidence)?);
        assert!(completed(&run(), URL, Some(TOKEN), &mut evidence)?);
        assert_eq!(evidence["workflow_sha"], TIP);
        queued["status"] = json!("completed");
        assert!(completed(&queued, URL, Some(TOKEN), &mut evidence).is_err());
        queued["status"] = json!("queued");
        queued["run_attempt"] = json!(2);
        assert!(completed(&queued, URL, Some(TOKEN), &mut evidence).is_err());
        Ok(())
    }

    #[test]
    fn compare_the_publication_against_the_selected_source_even_if_the_workflow_head_differs()
    -> Result<()> {
        let job = |sha: &str| json!({"name":format!("Publish v1.2.0-preview.10 from {sha}")});
        let mut evidence = json!({"conclusion":"success","workflow_sha":TIP});
        let result = outcome(
            &[job(SOURCE)],
            Some(item()),
            URL,
            &mut evidence,
            |_| panic!(),
        )?;
        assert_eq!(result["outcome"], "published");
        assert_eq!(evidence["qualified_sha"], SOURCE);
        let mut evidence = json!({"conclusion":"success"});
        assert_eq!(
            outcome(&[job(TIP)], Some(item()), URL, &mut evidence, |_| panic!())?["outcome"],
            "failed"
        );
        assert_eq!(
            outcome(&[], Some(item()), "other", &mut evidence, |_| panic!())?["outcome"],
            "reused"
        );
        assert_eq!(
            outcome(&[], None, URL, &mut evidence, |_| Ok(false))?["outcome"],
            "blocked"
        );
        let mut evidence = json!({"conclusion":"cancelled"});
        assert_eq!(
            outcome(&[], None, URL, &mut evidence, |_| panic!())?["outcome"],
            "failed"
        );
        let job = json!({"name":"Plan","steps":[{"name":"Preview eligibility blocked","conclusion":"success"}]});
        assert_eq!(
            outcome(&[job], None, URL, &mut evidence, |_| panic!())?["outcome"],
            "blocked"
        );
        Ok(())
    }
}
