// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::finish::finish;
use crate::model::{CHECKPOINT, DISPOSITION, record, sha};
use crate::update::{Checkpoint, checkpoint};
use std::fs;

fn claim(file: &tempfile::NamedTempFile) -> Checkpoint {
    fs::write(file.path(), "Runner A owns setup.\n").unwrap();
    Checkpoint {
        issue: 1,
        session: "runner-a".into(),
        body_file: file.path().into(),
        state: "active".into(),
        next_check: None,
        comment_id: None,
        expected_comment_sha: None,
    }
}

#[test]
fn checkpoint_reuses_uncertain_posts_and_guards_edits() {
    let mut repo = Repo::new();
    let file = tempfile::NamedTempFile::new().unwrap();
    let mut args = claim(&file);
    repo.after = |_, event| {
        if event == "post" {
            bail!("lost")
        } else {
            Ok(())
        }
    };
    assert!(checkpoint(&mut repo, &args).is_err());
    repo.after = |_, _| Ok(());
    let old = checkpoint(&mut repo, &args).unwrap();
    assert_eq!(old["result"], "unchanged");
    assert_eq!(repo.comments.len(), 1);
    fs::write(file.path(), "Runner A pauses until device access.").unwrap();
    args.state = "paused".into();
    assert!(checkpoint(&mut repo, &args).is_err());
    args.next_check = Some(WHEN.into());
    assert!(checkpoint(&mut repo, &args).is_err());
    args.comment_id = old["comment"]["id"].as_u64();
    args.expected_comment_sha = Some(sha("old body"));
    assert!(checkpoint(&mut repo, &args).is_err());
    args.expected_comment_sha = Some(old["comment"]["body_sha256"].as_str().unwrap().into());
    assert_eq!(checkpoint(&mut repo, &args).unwrap()["result"], "recorded");
    let recorded = record(&repo.comments[0], CHECKPOINT).unwrap().unwrap();
    assert_eq!(recorded["state"], "paused");
    assert_eq!(recorded["next_check"], WHEN);
    assert_eq!(repo.writes, ["post", "edit"]);
}

#[test]
fn duplicate_foreign_and_edited_checkpoint_records_stop_updates() {
    for variant in 0..3 {
        let mut repo = Repo::new();
        let file = tempfile::NamedTempFile::new().unwrap();
        let args = claim(&file);
        repo.paths.insert("variant".into(), json!(variant));
        repo.after = |repo, action| {
            if action == "post" {
                match repo.paths["variant"].as_i64().unwrap() {
                    0 => repo.comments.push(repo.comments[0].clone()),
                    1 => {
                        repo.comments[0]["issue_url"] =
                            json!("https://api.github.com/repos/other/issue/1")
                    }
                    _ => {
                        repo.comments[0]["body"] = json!(format!(
                            "{}edited",
                            repo.comments[0]["body"].as_str().unwrap()
                        ))
                    }
                }
            }
            Ok(())
        };
        assert!(checkpoint(&mut repo, &args).is_err());
        assert!(checkpoint(&mut repo, &args).is_err());
        assert_eq!(repo.writes, ["post"]);
    }
}

fn investigation() -> Value {
    json!({"schema":1,"issue":1,"operation":"probe-1","session":"runner-a","body_sha256":sha(BODY),
        "reopened_event_id":null,"kind":"investigation","outcome":"completed","acceptance_confirmed":true,
        "summary":"A negative control answered this question.","criteria":[{"criterion":"Bound the effect",
            "result":"satisfied","explanation":"Repeated controlled trials ruled it out.",
            "evidence":[format!("{WEB}/issues/1#issuecomment-9")]}]})
}

#[test]
fn preview_only_then_separate_issue_and_project_confirmation() {
    let packet = investigation();
    let mut repo = Repo::new();
    let preview = finish(&mut repo, 1, &packet, false, 0).unwrap();
    assert_eq!(preview["result"], "preview");
    assert_eq!(
        preview["close"],
        json!({"state":"closed","state_reason":"completed"})
    );
    assert!(repo.writes.is_empty());
    assert!(!repo.requests.iter().any(|s| s.contains("/actions/")));
    let result = finish(&mut repo, 1, &packet, true, 0).unwrap();
    assert_eq!(result["result"], "closed");
    assert_eq!(result["projection"]["confirmed"], false);
    assert!(record(&repo.comments[0], DISPOSITION).unwrap().is_some());
    assert_eq!(repo.writes, ["post", "close"]);
    repo.card["isArchived"] = json!(true);
    repo.sync().unwrap();
    let writes = repo.writes.len();
    let replay = finish(&mut repo, 1, &packet, true, 0).unwrap();
    assert_eq!(replay["result"], "already_closed");
    assert_eq!(replay["projection"]["confirmed"], true);
    assert_eq!(replay["projection"]["preserved_archive"], true);
    assert_eq!(repo.writes.len(), writes);
    repo.push("reopened", "");
    assert!(finish(&mut repo, 1, &packet, true, 0).is_err());
    assert_eq!(repo.writes.len(), writes);
}

#[test]
fn disposition_precedes_closure_and_each_lost_reply_is_recoverable_once() {
    for lost in ["post", "close"] {
        let mut repo = Repo::new();
        repo.paths.insert("lost".into(), json!(lost));
        repo.after = |repo, event| {
            if repo.paths["lost"] == event {
                bail!("no confirmation")
            } else {
                Ok(())
            }
        };
        let packet = investigation();
        assert!(finish(&mut repo, 1, &packet, true, 0).is_err());
        assert_eq!(repo.issue["state"] == "closed", lost == "close");
        assert_eq!(repo.comments.len(), 1);
        repo.after = |_, _| Ok(());
        finish(&mut repo, 1, &packet, true, 0).unwrap();
        assert_eq!(repo.writes, ["post", "close"]);
    }
}

#[test]
fn delayed_close_history_can_confirm_only_the_current_episode() {
    for reopened in [false, true] {
        let mut repo = Repo::new();
        repo.paths.insert("reopened".into(), json!(reopened));
        repo.after = |repo, event| {
            if event == "close" {
                repo.after = |_, _| Ok(());
                if repo.paths["reopened"] == true {
                    repo.push("reopened", "");
                    repo.push("closed", "");
                }
                repo.sync()?;
                let events = std::mem::take(&mut repo.events);
                repo.paths.insert("delayed".into(), json!(events));
                repo.after = |repo, path| {
                    if path.contains("/events?") && repo.issue["state"] == "closed" {
                        repo.events = serde_json::from_value(repo.paths["delayed"].clone())?;
                        repo.after = |_, _| Ok(());
                    }
                    Ok(())
                };
            }
            Ok(())
        };
        let result = finish(&mut repo, 1, &investigation(), true, 1);
        if reopened {
            assert!(result.is_err());
        } else {
            assert_eq!(result.unwrap()["projection"]["confirmed"], true);
        }
        assert_eq!(repo.writes.iter().filter(|&&s| s == "close").count(), 1);
    }
}

#[test]
fn incomplete_evidence_or_changed_scope_never_closes() {
    for variant in 0..11 {
        let mut repo = Repo::new();
        let mut packet = investigation();
        match variant {
            0 => packet["acceptance_confirmed"] = Value::Null,
            1 => packet["criteria"][0]["result"] = json!("unmet"),
            2 => packet["criteria"][0]["evidence"] = json!([]),
            3 => packet["criteria"][0]["evidence"] = json!(["file:///home/agent/private"]),
            4 => {
                packet["criteria"][0]["evidence"] = json!(["https://credential@github.com/review"])
            }
            5 => packet["body_sha256"] = json!(sha("different body")),
            6 => packet["reopened_event_id"] = json!(4),
            7 => {
                repo.after = |repo, event| {
                    if event == "post" {
                        repo.issue["body"] = json!("new scope");
                    }
                    Ok(())
                }
            }
            8 => {
                repo.after = |repo, event| {
                    if event == "post" {
                        repo.comments[0]["author_association"] = json!("NONE");
                    }
                    Ok(())
                }
            }
            9 => {
                repo.after = |repo, event| {
                    if event == "post" {
                        repo.comments[0]["body"] = json!(format!(
                            "{}edited",
                            repo.comments[0]["body"].as_str().unwrap()
                        ));
                    }
                    Ok(())
                }
            }
            _ => {
                repo.after = |repo, event| {
                    if event == "post" {
                        repo.comments.push(repo.comments[0].clone());
                    }
                    Ok(())
                }
            }
        }
        assert!(
            finish(&mut repo, 1, &packet, true, 0).is_err(),
            "case {variant}"
        );
        assert_eq!(repo.issue["state"], "open");
        assert!(!repo.writes.contains(&"close"));
        if variant < 7 {
            assert!(repo.writes.is_empty());
        }
    }
}

#[test]
fn another_closed_episode_or_pending_receipt_does_not_confirm_completion() {
    let mut repo = Repo::new();
    let packet = investigation();
    finish(&mut repo, 1, &packet, true, 0).unwrap();
    repo.sync().unwrap();
    let original = repo.saved().receipt;
    for variant in 0..4 {
        let mut invalid = original.clone();
        match variant {
            0 => invalid.state = "pending".into(),
            1 => invalid.acknowledged_through = Some(5000),
            2 => invalid.observed_status = Some("Review".into()),
            _ => invalid.issue_state = "open".into(),
        }
        repo.comments[1]["body"] = json!(invalid.body().unwrap());
        assert!(
            !finish(&mut repo, 1, &packet, true, 0)
                .is_ok_and(|v| v["projection"]["confirmed"] == true)
        );
    }
    repo.comments[1]["body"] = json!(original.body().unwrap());
    repo.issue["state_reason"] = json!("not_planned");
    assert!(finish(&mut repo, 1, &packet, true, 0).is_err());
}

#[test]
fn duplicate_and_stopped_work_keep_distinct_close_reasons() {
    for reason in ["duplicate", "not_planned"] {
        let mut repo = Repo::new();
        repo.paths.insert(issue_path(2), issue(2));
        let mut packet = investigation();
        packet["outcome"] = json!(reason);
        packet["criteria"][0]["result"] = json!("unmet");
        if reason == "duplicate" {
            assert!(finish(&mut repo, 1, &packet, false, 0).is_err());
            packet["duplicate_of"] = json!(2);
            assert_eq!(
                finish(&mut repo, 1, &packet, false, 0).unwrap()["close"]["duplicate_issue_id"],
                42
            );
        }
        finish(&mut repo, 1, &packet, true, 0).unwrap();
        assert_eq!(repo.issue["state_reason"], reason);
    }
}

// Preserved synthetic REST objects and raw checkout log from the v1 fixtures.
fn implementation(native: bool) -> (Repo, Value) {
    let fixture: Value = serde_json::from_str(include_str!("merged.json")).unwrap();
    let mut repo = Repo::new();
    repo.paths = serde_json::from_value(fixture["responses"].clone()).unwrap();
    let packet = fixture["input"].clone();
    if native {
        paths(&mut repo, "?event=pull_request")["workflow_runs"][0]["pull_requests"] = json!([
            {"number":3,"head":{"sha":packet["pull_requests"][0]["head"]},"base":{"ref":"main"}}
        ]);
    }
    (repo, packet)
}

fn paths<'a>(repo: &'a mut Repo, part: &str) -> &'a mut Value {
    repo.paths
        .iter_mut()
        .find(|(s, _)| s.contains(part))
        .unwrap()
        .1
}

#[test]
fn delivery_reuses_native_ci_and_retains_an_independent_historical_route() {
    for native in [true, false] {
        let (mut repo, packet) = implementation(native);
        let log = paths(&mut repo, "/31/logs");
        *log = json!(format!(
            "{}\n\x1b[32mSensitive diagnostic\x1b[0m",
            log.as_str().unwrap()
        ));
        let result = finish(&mut repo, 1, &packet, false, 0).unwrap();
        let evidence = result["comment"].as_str().unwrap();
        assert!(evidence.contains(packet["main_sha"].as_str().unwrap()));
        assert!(evidence.contains(if native {
            "native PR association"
        } else {
            "historical checkout and issue events"
        }));
        assert!(!evidence.contains("Sensitive diagnostic"));
        assert_eq!(repo.requests.iter().any(|p| p.ends_with("/logs")), !native);
        assert!(repo.writes.is_empty());
    }
}

fn main_runs(repo: &mut Repo, runs: &Value) {
    repo.paths.insert(
        "repos/boburning/pinch64/actions/workflows/ci.yml/runs?event=push&branch=main&per_page=20"
            .into(),
        json!({"total_count":2000,"workflow_runs":runs}),
    );
}

#[test]
fn an_unfinished_main_run_does_not_hold_up_completion_but_a_failure_does() {
    let push = |sha: &str, status: &str, conclusion: Value| {
        json!({"id":11,"run_attempt":1,"event":"push","head_branch":"main","head_sha":sha.repeat(40),
            "path":".github/workflows/ci.yml","status":status,"conclusion":conclusion})
    };
    let pending = push("c", "in_progress", Value::Null);
    let passed = push("c", "completed", json!("success"));
    let failed = push("c", "completed", json!("failure"));
    let older = push("f", "completed", json!("failure"));
    let unfinished = "not finished for this merge";
    for (runs, expected) in [
        (json!([]), Some(unfinished)),
        (json!([pending]), Some(unfinished)),
        // main already failed before this merge.
        (json!([pending, older]), Some(unfinished)),
        (json!([passed, older]), Some("/actions/runs/11/attempts/1")),
        (json!([failed]), None),
        (json!([pending, failed]), None),
    ] {
        for omitted in [true, false] {
            let (mut repo, mut packet) = implementation(true);
            if omitted {
                packet.as_object_mut().unwrap().remove("main_sha");
            } else {
                packet["main_sha"] = Value::Null;
            }
            main_runs(&mut repo, &runs);
            repo.paths.insert(
                format!(
                    "repos/boburning/pinch64/compare/{}...{}?per_page=1",
                    "b".repeat(40),
                    "f".repeat(40)
                ),
                json!({"status":"behind","merge_base_commit":{"sha":"f".repeat(40)}}),
            );
            let result = finish(&mut repo, 1, &packet, false, 0);
            match expected {
                Some(text) => {
                    let result = result.unwrap();
                    assert!(result["comment"].as_str().unwrap().contains(text), "{runs}");
                }
                None => assert!(
                    format!("{:#}", result.unwrap_err()).contains("Fix it forward"),
                    "{runs}"
                ),
            }
            assert!(repo.writes.is_empty());
        }
    }
}

#[test]
fn completion_still_needs_main_to_contain_the_merge() {
    let (mut repo, mut packet) = implementation(true);
    packet["main_sha"] = Value::Null;
    main_runs(&mut repo, &json!([]));
    paths(&mut repo, "/compare/")["status"] = json!("diverged");
    assert!(finish(&mut repo, 1, &packet, true, 0).is_err());
    assert!(repo.writes.is_empty());
}

#[test]
fn failed_unassociated_workflows_require_complete_identity_before_exclusion() {
    for native in [true, false] {
        for variant in 0..7 {
            let (mut repo, packet) = implementation(native);
            let data = paths(&mut repo, "?event=pull_request");
            let mut other = data["workflow_runs"][0].clone();
            other["pull_requests"] = json!([]);
            other["path"] = json!(".github/workflows/other.yml");
            other["id"] = json!(35);
            other["conclusion"] = json!("failure");
            other["head_branch"] = json!("independent");
            match variant {
                0 => other["repository"] = Value::Null,
                1 => other["head_repository"]["full_name"] = json!("bad name"),
                2 => other["head_branch"] = json!(""),
                3 => other["head_branch"] = json!("work/selected"),
                4 => other["head_repository"] = Value::Null,
                5 => other["head_branch"] = json!(false),
                _ => {}
            }
            data["total_count"] = json!(2);
            data["workflow_runs"].as_array_mut().unwrap().push(other);
            assert_eq!(
                finish(&mut repo, 1, &packet, false, 0).is_ok(),
                variant == 6
            );
            assert!(repo.writes.is_empty());
        }
    }
}

#[test]
fn incomplete_pr_integration_or_historical_identity_never_writes() {
    for variant in 0..24 {
        let (mut repo, mut packet) = implementation(false);
        match variant {
            0 => packet["pull_requests"][0]["review_confirmed"] = json!(false),
            1 => packet["pull_requests"][0]["pr_ci_run"] = json!(11),
            2 => paths(&mut repo, "/pulls/3")["merged"] = json!(false),
            3 => paths(&mut repo, "?event=pull_request")["total_count"] = json!(2),
            4 => paths(&mut repo, "/31/logs").clone_from(&json!("unknown log")),
            5 => {
                let log = paths(&mut repo, "/31/logs");
                *log = json!(log.as_str().unwrap().replace("pull/3", "pull/4"));
            }
            6 => {
                let log = paths(&mut repo, "/31/logs");
                *log = json!(log.as_str().unwrap().repeat(2));
            }
            7 => paths(&mut repo, "/git/commits/")["parents"][1]["sha"] = json!("f".repeat(40)),
            8 => paths(&mut repo, "/3/events?")[2]["event"] = json!("base_ref_changed"),
            9 => paths(&mut repo, "/3/events?")[2]["url"] = json!("https://example.org/foreign"),
            10 => paths(&mut repo, "/3/events?")[0]["event"] = json!("closed"),
            11 => paths(&mut repo, "/10/jobs?")["jobs"][1]["run_attempt"] = json!(2),
            12 => {
                paths(&mut repo, "/10/jobs?")["jobs"][1]["steps"][0]["conclusion"] =
                    json!("failure")
            }
            13 => {
                paths(&mut repo, "/10/jobs?")["jobs"][0]["completed_at"] =
                    json!("2026-12-24T12:11:00Z")
            }
            14 => {
                paths(&mut repo, "?event=pull_request")["workflow_runs"][0]["created_at"] =
                    json!("2026-12-24T13:00:00Z")
            }
            15 => {
                paths(&mut repo, "?event=pull_request")["workflow_runs"][0]["head_branch"] =
                    json!("other")
            }
            16 => {
                paths(&mut repo, "?event=push")["workflow_runs"][0]["conclusion"] = json!("failure")
            }
            17 => paths(&mut repo, "/11/jobs?")["jobs"][0]["run_attempt"] = json!(2),
            18 => paths(&mut repo, "/compare/")["status"] = json!("diverged"),
            19 => {
                paths(&mut repo, "/issues/comments/9")["issue_url"] = json!("https://example.org")
            }
            20 => {
                repo.after = |repo, event| {
                    if event.contains("/logs") {
                        paths(repo, "/pulls/3")["head"]["ref"] = json!("retargeted");
                    }
                    Ok(())
                }
            }
            21 => {
                paths(&mut repo, "/3/events?")[2]["event"] =
                    json!("automatic_base_change_succeeded")
            }
            22 => paths(&mut repo, "/10/jobs?")["jobs"][1]["head_sha"] = json!("f".repeat(40)),
            _ => {
                paths(&mut repo, "?event=pull_request")["workflow_runs"][0]["pull_requests"] =
                    json!([{"number":4,"head":{"sha":"a".repeat(40)},"base":{"ref":"main"}}])
            }
        }
        assert!(
            finish(&mut repo, 1, &packet, true, 0).is_err(),
            "case {variant}"
        );
        assert!(repo.writes.is_empty(), "case {variant}");
    }
}

const FOOTER: &str = "\n\n---\n_Generated by [Claude Code](https://claude.ai/code)_";
fn append_footer(repo: &mut Repo, event: &str) -> Result<()> {
    if matches!(event, "post" | "edit") {
        let body = &mut repo.comments.last_mut().unwrap()["body"];
        *body = json!(format!("{}{FOOTER}", body.as_str().unwrap()));
    }
    Ok(())
}

#[test]
fn client_footer_keeps_disposition_replay_safe_across_clients() {
    let mut repo = Repo::new();
    repo.after = append_footer;
    let packet = investigation();
    assert_eq!(
        finish(&mut repo, 1, &packet, true, 0).unwrap()["result"],
        "closed"
    );
    assert!(repo.comments[0]["body"].as_str().unwrap().ends_with(FOOTER));
    repo.after = |_, _| Ok(());
    assert_eq!(
        finish(&mut repo, 1, &packet, true, 0).unwrap()["result"],
        "already_closed"
    );
    assert_eq!(repo.writes, ["post", "close"]);
}

#[test]
fn checkpoint_footer_is_allowed_once_but_guards_use_complete_stored_body() {
    let mut repo = Repo::new();
    repo.after = append_footer;
    let file = tempfile::NamedTempFile::new().unwrap();
    let mut args = claim(&file);
    let first = checkpoint(&mut repo, &args).unwrap();
    let body = repo.comments[0]["body"].as_str().unwrap().to_owned();
    assert_eq!(first["comment"]["body_sha256"], sha(&body));
    assert_eq!(checkpoint(&mut repo, &args).unwrap()["result"], "unchanged");
    args.comment_id = first["comment"]["id"].as_u64();
    args.expected_comment_sha = Some(sha(&body));
    assert_eq!(checkpoint(&mut repo, &args).unwrap()["result"], "unchanged");
    fs::write(file.path(), "Runner A pauses.").unwrap();
    args.state = "paused".into();
    args.next_check = Some(WHEN.into());
    args.expected_comment_sha = Some(sha(body.strip_suffix(FOOTER).unwrap()));
    assert!(checkpoint(&mut repo, &args).is_err());
    args.expected_comment_sha = Some(sha(&body));
    assert_eq!(checkpoint(&mut repo, &args).unwrap()["result"], "recorded");
    assert_eq!(
        record(&repo.comments[0], CHECKPOINT).unwrap().unwrap()["state"],
        "paused"
    );
    assert_eq!(repo.writes, ["post", "edit"]);
    repo.comments[0]["body"] = json!(body.replace("Runner A", "Runner B"));
    assert!(checkpoint(&mut repo, &args).is_err());
}

#[test]
fn one_exact_terminal_footer_is_the_only_permitted_change() {
    use crate::model::record_body;
    let body = record_body(CHECKPOINT, json!({"schema":1}), "Runner A owns setup.");
    let (meta, _) = body.split_once("\n\n").unwrap();
    let check = |stored: &str| record(&comment(1, stored), CHECKPOINT);
    let original = check(&body).unwrap();
    assert_eq!(check(&format!("{body}{FOOTER}")).unwrap(), original);
    for edit in [
        format!("{body}{FOOTER}\n"),
        format!("{body}{FOOTER} "),
        format!("{body}{}", &FOOTER[1..]),
        format!("{body}\n{FOOTER}"),
        format!("{}  \n{FOOTER}", body.trim_end()),
        format!("{body}\u{a0}{FOOTER}"),
        format!("{body}{}", FOOTER.replace('\n', "\r\n")),
        format!("{meta}\n\n Runner A owns setup.\n{FOOTER}"),
        format!("{body}Extra text\n{FOOTER}"),
        format!("{body}{FOOTER}\nExtra text\n"),
        format!("{body}{}", FOOTER.replace("Code", "code")),
        format!("{body}{}", FOOTER.replace("---", "")),
        format!("{} {}", body.trim_end(), FOOTER.trim_start()),
        format!("{body}{FOOTER}{FOOTER}"),
        format!("{}{FOOTER}", body.replace("setup.", "")),
        format!("{meta}\n\n{}", FOOTER.trim_start()),
    ] {
        assert!(check(&edit).is_err(), "{edit:?}");
        assert!(!crate::model::same_body(&json!(edit), &body), "{edit:?}");
    }
    // Hand-made records can digest the footer as part of their own body.
    let text = format!("Claim.{FOOTER}");
    let signed = format!(
        "{CHECKPOINT}\n{}\n\n{text}",
        json!({"schema":1, "text_sha256":sha(&text)})
    );
    assert!(check(&signed).unwrap().is_some());
    let authored = record_body(
        CHECKPOINT,
        json!({"schema":1}),
        &format!("Own claim.{FOOTER}"),
    );
    assert!(check(&authored).unwrap().is_some());
    assert_eq!(
        check(&authored).unwrap(),
        check(&format!("{authored}{FOOTER}")).unwrap()
    );
    assert!(check(&authored.replace("claim.", "claim!")).is_err());
}

#[test]
fn windows_text_retries_the_original_lf_record_without_writing() {
    // Captured v1 encoding of A, B with an LF after each line.
    let record = r#"<!-- pinch64:work-checkpoint:v1 -->
{"issue": 1, "next_check": null, "schema": 1, "session": "runner-a", "state": "active", "text_sha256": "daee1cd25194ae952d046ad9b9c81d3c07dc5332440b58d6d7461b248be56712"}

A
B
"#;
    let file = tempfile::NamedTempFile::new().unwrap();
    let args = claim(&file);
    for body in ["A\r\nB\r\n", "A\rB\r"] {
        fs::write(file.path(), body).unwrap();
        for suffix in ["", FOOTER] {
            let mut repo = Repo::new();
            let saved = format!("{record}{suffix}");
            repo.comments.push(comment(32, &saved));
            let result = checkpoint(&mut repo, &args).unwrap();
            assert_eq!(result["result"], "unchanged");
            assert_eq!(result["comment"]["body_sha256"], sha(&saved));
            assert!(repo.writes.is_empty());
        }
    }
}

#[test]
fn a_different_valid_checkpoint_after_post_or_patch_is_unconfirmed() -> Result<()> {
    for edit in [false, true] {
        let mut repo = Repo::new();
        let file = tempfile::NamedTempFile::new()?;
        let mut args = claim(&file);
        if edit {
            repo.after = append_footer;
            let first = checkpoint(&mut repo, &args)?;
            args.comment_id = first["comment"]["id"].as_u64();
            args.expected_comment_sha =
                Some(first["comment"]["body_sha256"].as_str().unwrap().into());
            args.state = "paused".into();
            args.next_check = Some(WHEN.into());
            fs::write(file.path(), "Paused.")?;
        }
        // A concurrent editor can supply a valid digest for the very same
        // issue and session. Only the requested body confirms our write.
        repo.after = |repo, event| {
            if matches!(event, "post" | "edit") {
                let other = crate::model::record_body(
                    CHECKPOINT,
                    json!({
                        "schema":1,"issue":1,"session":"runner-a","state":"released","next_check":null
                    }),
                    "Someone else's text.",
                );
                repo.comments[0]["body"] = json!(format!("{other}{FOOTER}"));
            }
            Ok(())
        };
        let error = checkpoint(&mut repo, &args).unwrap_err().to_string();
        assert!(error.contains("unconfirmed"), "{error}");
        assert_eq!(
            record(&repo.comments[0], CHECKPOINT)?.unwrap()["state"],
            "released"
        );
        assert_eq!(
            repo.writes,
            if edit {
                vec!["post", "edit"]
            } else {
                vec!["post"]
            }
        );
    }
    Ok(())
}

#[test]
fn unchanged_checkpoint_text_cannot_change_state_without_a_guard() -> Result<()> {
    let mut repo = Repo::new();
    repo.after = append_footer;
    let file = tempfile::NamedTempFile::new()?;
    let mut args = claim(&file);
    checkpoint(&mut repo, &args)?;
    args.state = "released".into();
    let error = checkpoint(&mut repo, &args).unwrap_err().to_string();
    assert!(error.contains("already has a checkpoint"), "{error}");
    assert_eq!(repo.writes, ["post"]);
    assert_eq!(
        record(&repo.comments[0], CHECKPOINT)?.unwrap()["state"],
        "active"
    );
    Ok(())
}
