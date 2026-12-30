// SPDX-License-Identifier: GPL-3.0-or-later

use super::{
    observe::observe,
    report::{distribution, summary},
    *,
};

const TIP: &str = "1111111111111111111111111111111111111111";
const PARENT: &str = "2222222222222222222222222222222222222222";
const START: &str = "2026-12-24T00:10:00Z";
const END: &str = "2026-12-24T00:11:00Z";

fn run() -> Value {
    json!({"id":42,"run_attempt":1,"event":"push","path":CI,"head_branch":"main",
        "head_repository":{"node_id":"R1"},"head_sha":TIP,"created_at":START,"status":"completed","conclusion":"success","pull_requests":[]})
}

fn closed() -> Value {
    json!({"number":7,"created_at":"2026-12-24T00:00:00Z","merged_at":"2026-12-24T00:09:00Z",
        "merge_commit_sha":PARENT,"head":{"ref":"work","sha":TIP,"repo":{"node_id":"R1"}}})
}

fn jobs() -> [Value; 3] {
    let job = |id: u64, name: &str, step: &str, end: &str| {
        json!({"id":id,"name":name,"run_id":42,"run_attempt":1,"head_sha":TIP,
            "status":"completed","conclusion":"success","created_at":"2026-12-24T00:10:06Z",
            "started_at":"2026-12-24T00:10:08Z","completed_at":end,
            "steps":[{"name":step,"conclusion":"success","completed_at":end}]})
    };
    [
        job(1, "Select", "Choose", "2026-12-24T00:10:10Z"),
        job(2, "Native", "Compare", "2026-12-24T00:10:40Z"),
        job(3, "Required", "Require", END),
    ]
}

fn contract() -> Contract {
    Contract {
        commands: [
            ("Select", "Choose"),
            ("Native", "Compare"),
            ("Required", "Require"),
        ]
        .into_iter()
        .map(|(k, v)| (k.into(), BTreeSet::from([v.into()])))
        .collect(),
        native: BTreeSet::from(["Native".into()]),
    }
}

#[test]
fn accepts_current_jobs_and_detects_layout_drift() -> Result<()> {
    let source = include_str!("../../../../.github/workflows/ci.yml");
    let parsed = Contract::parse(source)?;
    assert!(parsed.commands.contains_key("Required"));
    assert!(parsed.native.contains("Arm64 native checks"));
    assert!(Contract::parse(&source.replace("name: Required", "name: Renamed")).is_err());
    assert!(Contract::parse(&source.replace("needs: [scope, ", "needs: [")).is_err());
    Ok(())
}

#[test]
fn tails_require_enough_observations() -> Result<()> {
    assert_eq!(distribution([]), json!({"n":0}));
    assert_eq!(distribution([1, 2]), json!({"n":2,"p50":1.5,"max":2}));
    assert_eq!(
        distribution(1..=10),
        json!({"n":10,"p50":5.5,"max":10,"p90":9.1})
    );
    assert_eq!(distribution(1..=20)["p95"], 19.05);
    assert!(seconds(END, START)?.is_none());
    assert!(bound("2026-02-30").is_err());
    Ok(())
}

#[test]
fn reduced_requires_the_exact_skipped_set_and_passing_commands() -> Result<()> {
    let c = contract();
    let mut jobs = jobs();
    let row = observe(&run(), &jobs, &c)?;
    assert_eq!(row["work"], 86);
    assert_eq!(row["queue"], json!([2, 2, 2]));
    assert_eq!(row["completed_at"], END);
    assert_eq!(row["scope"], "full");
    jobs[1]["conclusion"] = json!("skipped");
    let reduced = observe(&run(), &jobs, &c)?;
    assert_eq!(reduced["scope"], "reduced");
    assert_eq!(reduced["work"], 54);
    let output = summary(&[row, reduced], &[], &[TIP])?;
    assert_eq!(output["inspect"].as_array().unwrap().len(), 1);
    assert_eq!(
        output["workflows"][format!("push {CI}")]["success_seconds"]["full"]["p50"],
        60
    );
    jobs[0]["conclusion"] = json!("skipped");
    assert_eq!(observe(&run(), &jobs, &c)?["limit"], "unexpected job set");
    Ok(())
}

#[test]
fn no_success_from_ambiguous_commands_or_a_late_dependency() -> Result<()> {
    let c = contract();
    let mut missing = jobs();
    missing[1]["steps"] = json!([]);
    assert_eq!(
        observe(&run(), &missing, &c)?["limit"],
        "missing or ambiguous CI command"
    );
    let mut late = jobs();
    late[1]["completed_at"] = json!("2026-12-24T00:11:04Z");
    assert_eq!(
        observe(&run(), &late, &c)?["limit"],
        "Required completed before its dependencies"
    );
    late[1]["run_attempt"] = json!(2);
    assert!(observe(&run(), &late, &c).is_err());
    let mut partial = jobs();
    partial[2]["started_at"] = Value::Null;
    assert_eq!(
        observe(&run(), &partial, &c)?["limit"],
        "incomplete job results"
    );
    assert_eq!(
        observe(&run(), &jobs()[1..], &c)?["limit"],
        "unexpected job set"
    );
    Ok(())
}

#[test]
fn cancelled_gate_alone_does_not_count_as_a_failed_step_or_a_retry_sample() -> Result<()> {
    let mut run = run();
    let mut jobs = jobs();
    run["conclusion"] = json!("cancelled");
    jobs[2]["steps"][0]["conclusion"] = json!("failure");
    assert!(
        observe(&run, &jobs, &contract())?
            .get("first_failure")
            .is_none()
    );
    jobs[1]["steps"][0]["conclusion"] = json!("failure");
    let cancelled = observe(&run, &jobs, &contract())?;
    assert_eq!(
        cancelled["first_failure"],
        json!({"job":2,"step":"Compare","seconds":40,"to_last_job":20})
    );
    run["conclusion"] = json!("failure");
    let failure = observe(&run, &jobs, &contract())?;
    run["run_attempt"] = json!(2);
    let rerun = observe(&run, &jobs, &contract())?;
    assert_eq!(rerun["limit"], "rerun");
    assert!(rerun.get("first_failure").is_none());
    let report = summary(&[cancelled, failure, rerun], &[], &[TIP])?;
    let samples = &report["workflows"][format!("push {CI}")];
    assert_eq!(samples["cancelled_run_seconds"], 86);
    assert_eq!(samples["runner_seconds"], 258);
    for field in [
        "cancelled_first_failed_step_seconds",
        "first_failed_step_seconds",
    ] {
        assert_eq!(samples[field], json!({"n":1,"max":40,"p50":40}));
    }
    Ok(())
}

#[test]
fn historical_windows_modes_are_separate_cohorts() -> Result<()> {
    for (file, label, scope) in [
        (
            "windows-session",
            "Open and close the Windows development player and reject a bad shortcut",
            "development session",
        ),
        (
            "windows-player",
            "Test the controls and build the Windows player",
            "package check",
        ),
        (
            "windows-player",
            "Build and test the Windows development player",
            "development",
        ),
        (
            "windows-player",
            "No Windows player changes",
            "no player work",
        ),
    ] {
        let mut r = run();
        r["path"] = json!(format!(".github/workflows/{file}.yml"));
        let mut job = jobs()[0].clone();
        job["steps"][0]["name"] = json!(label);
        assert_eq!(observe(&r, &[job.clone()], &contract())?["scope"], scope);
        job["steps"] = json!([job["steps"][0], job["steps"][0]]);
        assert!(observe(&r, &[job], &contract())?["limit"].is_string());
    }
    Ok(())
}

#[test]
fn main_needs_unique_ancestry_and_pr_proxies_require_a_matching_repository() -> Result<()> {
    let row = observe(&run(), &jobs(), &contract())?;
    let mut other = row.clone();
    other["head_sha"] = json!(PARENT);
    other["completed_at"] = json!("2026-12-24T00:12:00Z");
    let report = summary(&[other.clone(), row.clone()], &[closed()], &[TIP, PARENT])?;
    assert_eq!(report["merges"][0]["coverage"], "descendant");
    assert_eq!(report["merges"][0]["delay"], 120);
    assert_eq!(
        summary(&[row.clone(), row.clone()], &[closed()], &[TIP, PARENT])?["merges"][0]["coverage"],
        "pending"
    );
    assert_eq!(
        summary(&[other], &[closed()], &[PARENT])?["merges"][0]["coverage"],
        "exact"
    );
    let mut pr = row;
    pr["event"] = json!("pull_request");
    pr["head_branch"] = json!("work");
    pr["created_at"] = json!("2026-12-24T00:07:00Z");
    pr["completed_at"] = json!("2026-12-24T00:08:00Z");
    let report = summary(&[pr.clone()], &[closed()], &[TIP])?;
    assert_eq!(report["merges"][0]["linked"], false);
    assert_eq!(report["merges"][0]["observed"], 60);
    assert_eq!(report["merges"][0]["residual"], 60);
    pr["head_repo"] = json!("another");
    assert!(
        summary(&[pr], &[closed()], &[TIP])?["merges"][0]
            .get("observed")
            .is_none()
    );
    Ok(())
}

#[test]
fn truncated_or_shifting_pages_never_supply_a_sample() -> Result<()> {
    let batch = json!({"total_count":2,"workflow_runs":[run()]});
    assert!(runs(|_| Ok(batch.clone()), "push", "").is_err());
    let mut n = 0;
    assert!(
        runs(
            |_| {
                n += 1;
                Ok(json!({"total_count":n+1,"workflow_runs":[{"id":n}]}))
            },
            "push",
            ""
        )
        .is_err()
    );
    assert!(merges(|_| Ok(json!([closed(), closed()])), START, END).is_err());
    assert!(merges(|_| Ok(json!([closed()])), START, END)?.is_empty());
    assert_eq!(
        merges(|_| Ok(json!([closed()])), "2026-12-24T00:09:00Z", END)?.len(),
        1
    );
    Ok(())
}
