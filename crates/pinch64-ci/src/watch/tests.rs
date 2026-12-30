// SPDX-License-Identifier: GPL-3.0-or-later

use super::{state::Watch, *};
use pinch64_ci::CI;
use std::collections::VecDeque;
use tempfile::TempDir;

const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const TIP: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const PLATFORM: &str = ".github/workflows/platform.yml";
const NOW: Duration = Duration::ZERO;

fn directory() -> Result<TempDir> {
    let dir = tempfile::tempdir()?;
    fs::write(
        dir.path().join("ci.yml"),
        "on:\n  pull_request:\njobs:\n  check:\n    timeout-minutes: 5\n",
    )?;
    fs::write(
        dir.path().join("platform.yml"),
        "on:\n  pull_request:\n    paths:\n      - \"native/**\"\njobs:\n  build:\n    timeout-minutes: 32\n    steps:\n      - name: Native\n        run: cargo test\n",
    )?;
    Ok(dir)
}

#[derive(Default)]
struct Mock {
    responses: VecDeque<Value>,
    reads: Vec<(String, bool)>,
    resets: usize,
}

impl Mock {
    fn supply<const N: usize>(&mut self, rows: [Value; N]) {
        assert!(
            self.responses.is_empty(),
            "unused data {:?}",
            self.responses
        );
        self.responses.extend(rows);
    }
    fn pr(file: &str) -> Self {
        let mut api = Self::default();
        api.supply([pr(), json!([{"filename":file,"status":"modified"}])]);
        api
    }
}

impl Api for Mock {
    fn fetch(&mut self, path: &str, conditional: bool) -> Result<Option<Value>> {
        self.reads.push((path.into(), conditional));
        let item = self
            .responses
            .pop_front()
            .unwrap_or_else(|| panic!("unexpected read {path}"));
        if item.is_null() {
            assert!(conditional, "304 on a fresh read {path}");
            return Ok(None);
        }
        Ok(Some(item))
    }
    fn reset(&mut self) {
        self.resets += 1;
    }
}

fn pr() -> Value {
    json!({"number":17,"base":{"repo":{"full_name":REPO},"ref":"main"},"head":{"sha":HEAD},
        "changed_files":1,"state":"open","merged":false,"mergeable":null,
        "draft":false,"title":"Preserve the final subject","body":"Body *with* `markup`.\n\n#3\n"})
}

fn run(path: &str) -> Value {
    json!({"id":if path==CI {41}else{42},"run_attempt":2,"event":"pull_request","path":path,
        "head_sha":HEAD,"pull_requests":[pr()],"status":"completed","conclusion":"success"})
}

fn push(sha: &str) -> Value {
    json!({"id":if sha==HEAD {41}else{42},"run_attempt":2,"event":"push","head_branch":"main",
        "path":CI,"head_sha":sha,"status":"completed","conclusion":"success"})
}

fn pending(mut run: Value) -> Value {
    run["status"] = json!("in_progress");
    run["conclusion"] = Value::Null;
    run
}
fn conclusion(mut run: Value, c: &str) -> Value {
    run["conclusion"] = json!(c);
    run
}
fn runs<const N: usize>(items: [Value; N]) -> Value {
    json!({"total_count":N,"workflow_runs":items.as_slice()})
}
fn jobs<const N: usize>(items: [Value; N]) -> Value {
    json!({"total_count":N,"jobs":items.as_slice()})
}
fn job(run: &Value) -> Value {
    json!({"id":111,"run_id":run["id"],"name":"Required","head_sha":run["head_sha"],"run_attempt":2,
        "status":"completed","conclusion":"success","completed_at":"2026-12-30T01:00:00Z",
        "steps":[{"name":"Native","conclusion":"success","number":1}]})
}
fn tip(sha: &str) -> Value {
    json!({"object":{"sha":sha}})
}
fn ahead() -> Value {
    json!({"status":"ahead","merge_base_commit":{"sha":HEAD}})
}

#[test]
fn rechecks_metadata_after_reading_required_and_exports_the_last_body() -> Result<()> {
    let dir = directory()?;
    let mut api = Mock::pr("README.md");
    let heads = [HEAD.into()];
    let (mut watch, budget) = Watch::start(&mut api, Some(17), &heads, dir.path())?;
    assert_eq!(budget, Duration::from_secs(900));
    let mut final_pr = pr();
    final_pr["body"] = json!("edited");
    api.supply([runs([run(CI)]), jobs([job(&run(CI))]), final_pr]);
    let success = watch.inspect(&mut api, NOW, false)?.unwrap();
    assert!(success.message.contains("runs/41/attempts/2"));
    assert_eq!(api.reads.last().unwrap(), &("pulls/17".into(), false));
    let path = dir.path().join("message.json");
    export(&path, &success.pr.unwrap())?;
    assert!(export(&path, &pr()).is_err());
    let data: Value = serde_json::from_slice(&fs::read(path)?)?;
    assert_eq!(
        data,
        json!({"sha":HEAD,"merge_method":"squash","commit_title":"Preserve the final subject (#17)","commit_message":"edited"})
    );
    Ok(())
}

#[test]
fn a_draft_is_seen_at_the_first_read_and_a_later_draft_still_stops_the_export() -> Result<()> {
    let dir = directory()?;
    let heads = [HEAD.into()];
    let mut draft = pr();
    draft["draft"] = json!(true);
    let mut api = Mock::default();
    api.supply([
        draft.clone(),
        json!([{"filename":"README.md","status":"modified"}]),
    ]);
    let (watch, _) = Watch::start(&mut api, Some(17), &heads, dir.path())?;
    assert!(watch.draft);

    let mut api = Mock::pr("README.md");
    let (mut watch, _) = Watch::start(&mut api, Some(17), &heads, dir.path())?;
    assert!(!watch.draft);
    api.supply([runs([run(CI)]), jobs([job(&run(CI))]), draft]);
    let success = watch.inspect(&mut api, NOW, false)?.unwrap();
    let path = dir.path().join("message.json");
    assert!(export(&path, &success.pr.unwrap()).is_err());
    assert!(!path.exists());
    Ok(())
}

#[test]
fn validate_the_subject_as_data_and_preserve_body() -> Result<()> {
    let mut data = pr();
    assert_eq!(squash_message(&data)?["commit_message"], data["body"]);
    for subject in [
        "",
        " a",
        "b ",
        "a\nb",
        "a\u{0}b",
        "a\u{85}b",
        "a\u{2028}b",
        "a\u{2029}b",
    ] {
        data["title"] = json!(subject);
        assert!(squash_message(&data).is_err());
    }
    data["title"] = json!("Fix: an owner's «example»");
    data["body"] = Value::Null;
    assert_eq!(squash_message(&data)?["commit_message"], "");
    for (k, v) in [
        ("body", json!(5)),
        ("draft", json!(true)),
        ("number", json!(true)),
        ("head", json!({"sha":"short"})),
    ] {
        let mut changed = data.clone();
        changed[k] = v;
        assert!(squash_message(&changed).is_err());
    }
    Ok(())
}

#[test]
fn final_or_periodic_checks_refuse_closed_conflicting_or_moved_prs() -> Result<()> {
    let dir = directory()?;
    let heads = [HEAD.into()];
    for (field, value) in [
        ("head", json!({"sha":TIP})),
        ("merged", json!(true)),
        ("state", json!("closed")),
        ("mergeable", json!(false)),
        ("base", json!({"ref":"other"})),
    ] {
        for (elapsed, refresh) in [(NOW, false), (NOW, true), (Duration::from_secs(280), false)] {
            let mut api = Mock::pr("README.md");
            let (mut watch, _) = Watch::start(&mut api, Some(17), &heads, dir.path())?;
            let mut stale = pr();
            stale[field] = value.clone();
            if refresh || elapsed != NOW {
                api.supply([stale]);
            } else {
                api.supply([runs([run(CI)]), jobs([job(&run(CI))]), stale]);
            }
            assert!(watch.inspect(&mut api, elapsed, refresh).is_err());
            assert!(api.responses.is_empty());
        }
    }
    Ok(())
}

#[test]
fn require_selected_and_observed_platforms_and_every_step() -> Result<()> {
    let dir = directory()?;
    let heads = [HEAD.into()];
    for file in ["native/code", "other"] {
        let mut api = Mock::pr(file);
        let (mut watch, budget) = Watch::start(&mut api, Some(17), &heads, dir.path())?;
        if file == "native/code" {
            assert_eq!(budget.as_secs(), 42 * 60);
        }
        api.supply([runs([run(CI), pending(run(PLATFORM))]), jobs([])]);
        assert!(watch.inspect(&mut api, NOW, false)?.is_none());
        api.supply([runs([run(CI)])]);
        assert!(watch.inspect(&mut api, NOW, false)?.is_none());
        assert!(watch.pending().contains(PLATFORM));
        api.supply([runs([run(CI)]), pr()]);
        assert!(
            watch
                .inspect(&mut api, Duration::from_secs(60), false)
                .is_err()
        );
    }
    let platform = job(&run(PLATFORM));
    for state in ["skipped", "failure", "success", "absent", "duplicate"] {
        let mut api = Mock::pr("native/code");
        let (mut watch, _) = Watch::start(&mut api, Some(17), &heads, dir.path())?;
        let mut evidence = platform.clone();
        evidence["steps"][0]["conclusion"] = json!(state);
        if state == "duplicate" {
            evidence["steps"] = json!([platform["steps"][0], platform["steps"][0]]);
        }
        api.supply([
            runs([run(CI), run(PLATFORM)]),
            jobs([job(&run(CI))]),
            if state == "absent" {
                jobs([])
            } else {
                jobs([evidence])
            },
            pr(),
        ]);
        assert_eq!(
            watch.inspect(&mut api, NOW, false).is_ok(),
            state == "success"
        );
    }
    Ok(())
}

#[test]
fn unchanged_workflow_still_detects_a_failed_step_in_the_running_job() -> Result<()> {
    let dir = directory()?;
    let heads = [HEAD.into()];
    for outcome in ["failure", "superseded", "retry", "stale-pr"] {
        let mut api = Mock::pr("x");
        let (mut watch, _) = Watch::start(&mut api, Some(17), &heads, dir.path())?;
        let active = pending(run(CI));
        api.supply([runs([active.clone()]), jobs([])]);
        assert!(watch.inspect(&mut api, NOW, false)?.is_none());
        let mut broken = pending(job(&active));
        broken["name"] = json!("Build");
        broken["steps"][0]["conclusion"] = json!("failure");
        let mut current = active.clone();
        match outcome {
            "superseded" => current = conclusion(run(CI), "cancelled"),
            "retry" => current["run_attempt"] = json!(3),
            _ => (),
        }
        if matches!(outcome, "failure" | "stale-pr") {
            let mut last = pr();
            if outcome == "stale-pr" {
                last["head"]["sha"] = json!(TIP);
            }
            api.supply([Value::Null, jobs([broken]), current, last]);
            let reason = watch
                .inspect(&mut api, JOB_REFRESH, false)
                .err()
                .unwrap()
                .to_string();
            assert!(reason.contains(if outcome == "failure" {
                "Native"
            } else {
                "head or base changed"
            }));
        } else {
            api.supply([Value::Null, jobs([broken]), current]);
            assert!(watch.inspect(&mut api, JOB_REFRESH, false)?.is_none());
            assert_eq!(api.resets, 1);
            api.supply([runs([run(CI)])]);
            assert!(watch.inspect(&mut api, JOB_REFRESH, false).is_err());
        }
        assert_eq!(api.reads[3], api.reads[5]);
        assert!(api.reads[3].0.contains("attempts/2/jobs"));
    }
    Ok(())
}

#[test]
fn cancelled_or_missing_push_requires_a_passing_descendant() -> Result<()> {
    let dir = directory()?;
    let heads = [HEAD.into()];
    for cancelled in [false, true] {
        for valid in [false, true] {
            let mut api = Mock::default();
            let (mut watch, budget) = Watch::start(&mut api, None, &heads, dir.path())?;
            assert_eq!(budget.as_secs(), 2700);
            if cancelled {
                api.supply([runs([conclusion(push(HEAD), "cancelled")]), tip(TIP)]);
            } else {
                api.supply([runs([])]);
                assert!(watch.inspect(&mut api, NOW, false)?.is_none());
                api.supply([runs([]), tip(TIP)]);
            }
            assert!(watch.inspect(&mut api, NOW, false)?.is_none());
            api.supply([
                runs([push(TIP)]),
                tip(TIP),
                if valid {
                    ahead()
                } else {
                    json!({"status":"diverged"})
                },
                jobs([job(&push(TIP))]),
            ]);
            let result = watch.inspect(&mut api, NOW, false);
            if valid {
                assert!(
                    result?
                        .unwrap()
                        .message
                        .contains(&format!("Covers main {HEAD}"))
                );
            } else {
                assert!(result.is_err());
            }
        }
    }
    Ok(())
}

#[test]
fn a_group_cannot_hide_a_named_failure_or_ignore_a_queued_attempt() -> Result<()> {
    let dir = directory()?;
    let heads = [HEAD.into(), TIP.into()];
    for state in ["failure", "success", "cancelled"] {
        let mut api = Mock::default();
        api.supply([tip(TIP)]);
        let (mut watch, _) = Watch::start(&mut api, None, &heads, dir.path())?;
        api.supply([
            runs([push(TIP)]),
            tip(TIP),
            ahead(),
            runs([pending(push(HEAD))]),
            jobs([]),
        ]);
        assert!(watch.inspect(&mut api, NOW, false)?.is_none());
        assert!(watch.pending().contains("runs/41/"));
        assert!(!watch.pending().contains("runs/42/"));
        let final_job = if state == "failure" {
            jobs([])
        } else {
            jobs([job(&push(TIP))])
        };
        api.supply([
            runs([push(TIP)]),
            tip(TIP),
            ahead(),
            runs([conclusion(push(HEAD), state)]),
            final_job,
        ]);
        let result = watch.inspect(&mut api, JOB_REFRESH, false);
        assert_eq!(result.is_err(), state == "failure");
        assert_eq!(api.reads[9], (pinch64_ci::push_path(HEAD), false));
    }
    Ok(())
}
