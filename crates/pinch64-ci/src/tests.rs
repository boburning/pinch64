// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use serde_json::json;

const SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn push() -> Value {
    json!({"id":61,"run_attempt":2,"path":".github/workflows/ci.yml","event":"push",
        "head_branch":"main","head_sha":SHA,"status":"completed","conclusion":"success"})
}
fn job() -> Value {
    json!({"id":92, "name":"Required", "run_id":61,"run_attempt":2,"head_sha":SHA,
        "status":"completed","conclusion":"success","completed_at":"2026-12-16T12:00:00Z"})
}

fn state(runs: &[Value], jobs: &[Value]) -> Result<&'static str> {
    let mut requests = 0;
    query_state(SHA, |path| {
        requests += 1;
        match requests {
            1 => {
                assert_eq!(
                    path,
                    format!("actions/workflows/ci.yml/runs?event=push&branch=main&head_sha={SHA}")
                );
                Ok(json!({"workflow_runs": runs, "total_count": runs.len()}))
            }
            2 => {
                assert_eq!(path, "actions/runs/61/jobs?filter=latest");
                Ok(json!({"jobs":jobs,"total_count":jobs.len()}))
            }
            _ => panic!("unexpected read"),
        }
    })
}

#[test]
fn requires_exact_push_and_required_attempt() {
    let mut tests = job();
    tests["id"] = json!(91);
    tests["name"] = json!("Tests");
    assert_eq!(state(&[push()], &[tests, job()]).unwrap(), "success");
    for (field, replacement) in [
        ("event", "workflow_dispatch"),
        ("event", "pull_request"),
        ("head_branch", "another"),
        ("head_sha", "b"),
        ("path", "other.yml"),
    ] {
        let mut changed = push();
        changed[field] = json!(replacement);
        assert!(state(&[changed], &[job()]).is_err());
    }
    for (field, replacement) in [
        ("run_id", json!(62)),
        ("run_attempt", json!(1)),
        ("head_sha", json!("b")),
        ("status", json!("in_progress")),
        ("conclusion", json!("skipped")),
        ("completed_at", json!(null)),
        ("completed_at", json!("2026-02-30T01:02:03Z")),
        ("completed_at", json!("2026-12-1T12:00:00Z")),
    ] {
        let mut changed = job();
        changed[field] = replacement;
        assert!(state(&[push()], &[changed]).is_err());
    }
}

#[test]
fn missing_and_unfinished_runs_are_distinct_from_failures_and_unknown_evidence() {
    assert_eq!(state(&[], &[]).unwrap(), "missing");
    for status in ["queued", "in_progress"] {
        let mut pending = push();
        pending["status"] = json!(status);
        pending["conclusion"] = Value::Null;
        assert_eq!(state(&[pending], &[]).unwrap(), "running");
    }
    for result in ["cancelled", "failure", "skipped"] {
        let mut failed = push();
        failed["conclusion"] = json!(result);
        assert_eq!(state(&[failed], &[job()]).unwrap(), "failed");
    }
    assert!(query_state(SHA, |_| anyhow::bail!("read failed")).is_err());
    assert!(query_state("HEAD", |_| panic!()).is_err());
}

#[test]
fn ambiguous_or_incomplete_evidence_is_an_error() {
    let mut other = push();
    other["id"] = json!(62);
    assert!(state(&[push(), other], &[job()]).is_err());
    assert!(state(&[push()], &[]).is_err());
    let mut other = job();
    other["id"] = json!(93);
    assert!(state(&[push()], &[job(), other]).is_err());
    for data in [
        json!({"total_count":true,"jobs":[job()]}),
        json!({"total_count":2,"jobs":[job()]}),
        json!({"total_count":2,"jobs":[job(),job()]}),
        json!({"total_count":1,"jobs":[{"id":false}]}),
        json!({"total_count":1,"jobs":[{"id":0}]}),
    ] {
        assert!(records(&data, "jobs", "test").is_err());
    }
}

#[test]
fn public_reads_cannot_mutate_issues() {
    let mut api = GitHub::public();
    assert!(api.write("POST", "issues", &json!({})).is_err());
    assert_eq!(api.writes, 0);
}

#[test]
fn an_associated_ci_run_alone_cannot_override_a_failing_platform() -> Result<()> {
    let mut run = push();
    run["event"] = json!("pull_request");
    run["pull_requests"] = json!([{"number":77,"base":{"ref":"main"},"head":{"sha":SHA}}]);
    let mut platform = run.clone();
    platform["id"] = json!(92);
    let pair = |other: &Value| json!({"total_count":2,"workflow_runs":[run,other]});
    assert!(pr_run(&pair(&platform), 77, SHA).is_err());
    platform["path"] = json!(".github/workflows/windows-service.yml");
    assert_eq!(pr_run(&pair(&platform), 77, SHA)?, Some(run.clone()));
    assert_eq!(pr_run(&pair(&platform), 78, SHA)?, None);
    platform["status"] = json!("in_progress");
    assert_eq!(pr_run(&pair(&platform), 77, SHA)?, None);
    platform["status"] = json!("completed");
    platform["conclusion"] = json!("cancelled");
    assert!(pr_run(&pair(&platform), 77, SHA).is_err());
    platform["pull_requests"][0]["base"]["ref"] = json!("other");
    assert_eq!(pr_run(&pair(&platform), 77, SHA)?, Some(run.clone()));
    platform["pull_requests"] = Value::Null;
    assert!(pr_run(&pair(&platform), 77, SHA).is_err());
    Ok(())
}

#[test]
fn main_result_skips_unfinished_and_replaced_pushes_and_catches_timeouts() {
    let run = |id: u64, status: &str, conclusion: Value| {
        let mut run = push();
        run["id"] = json!(id);
        run["status"] = json!(status);
        run["conclusion"] = conclusion;
        run
    };
    let pending = run(1, "in_progress", Value::Null);
    let replaced = run(2, "completed", json!("cancelled"));
    let timed_out = run(3, "completed", json!("cancelled"));
    let failed = run(4, "completed", json!("failure"));
    let passed = run(5, "completed", json!("success"));
    let result = |runs: &[&Value]| {
        main_result(|path| {
            let mut job = job();
            let jobs = match path {
                "actions/workflows/ci.yml/runs?event=push&branch=main&per_page=20" => {
                    return Ok(json!({"total_count":2000,"workflow_runs":runs}));
                }
                "actions/runs/2/jobs?filter=latest" => vec![],
                "actions/runs/3/jobs?filter=latest" => {
                    job["conclusion"] = json!("failure");
                    vec![job]
                }
                "actions/runs/5/jobs?filter=latest" => {
                    job["run_id"] = json!(5);
                    vec![job]
                }
                _ => panic!("unexpected read {path}"),
            };
            Ok(json!({"total_count":jobs.len(),"jobs":jobs}))
        })
    };
    let state = |runs: &[&Value]| {
        result(runs)
            .unwrap()
            .map(|main| (main.passed, main.url.contains("/runs/5/")))
    };
    assert_eq!(state(&[]), None);
    assert_eq!(state(&[&pending, &replaced]), None);
    assert_eq!(
        state(&[&pending, &replaced, &passed, &failed]),
        Some((true, true))
    );
    assert_eq!(state(&[&pending, &failed, &passed]), Some((false, false)));
    assert_eq!(state(&[&timed_out, &passed]), Some((false, false)));
    for (field, value) in [("name", "Tests"), ("conclusion", "failure")] {
        let incomplete = main_result(|path| {
            if path.contains("/runs?") {
                return Ok(json!({"workflow_runs":[&passed]}));
            }
            let mut job = job();
            job["run_id"] = json!(5);
            job[field] = json!(value);
            Ok(json!({"total_count":1,"jobs":[job]}))
        });
        assert!(incomplete.is_err(), "{field}");
    }
    let mut foreign = passed.clone();
    foreign["event"] = json!("workflow_dispatch");
    assert!(result(&[&foreign]).is_err());
}
