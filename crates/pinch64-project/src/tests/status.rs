// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::source::Source;
use crate::update::{RequestStatus, request_status};

fn review() -> Repo {
    let mut repo = Repo::new();
    repo.label("status:review");
    repo
}

fn repair(repo: &mut Repo, expected: &str, status: &str) -> Result<Value> {
    sync::reconcile(
        repo,
        1,
        &Trigger::Repair {
            status: status.into(),
            expected: expected.into(),
        },
        "",
    )
}

fn request(repo: &mut Repo, phase: &str) -> Result<Value> {
    request_status(
        repo,
        &RequestStatus {
            issue: 1,
            phase: phase.into(),
            wait: 0,
        },
    )
}

#[test]
fn first_request_requires_matching_event_and_live_state() {
    for variant in 0..9 {
        let mut repo = review();
        match variant {
            0 => repo.issue["labels"] = json!([]),
            1 => repo.issue["updated_at"] = json!("2026-12-24T13:00:00Z"),
            2 => repo.events[0]["actor"] = Value::Null,
            3 => repo.label("status:unknown"),
            4 => {
                repo.push("unlabeled", "status:review");
                repo.label("status:review");
            }
            5 => repo.issue["state"] = json!("closed"),
            6 => repo.card["fieldValueByName"]["name"] = json!("Unknown"),
            7 => repo.events.push(repo.events[0].clone()),
            _ => {
                repo.after = |repo, path| {
                    if path == "graphql" {
                        repo.push("closed", "");
                    }
                    Ok(())
                }
            }
        }
        assert!(repo.sync().is_err(), "case {variant}");
        assert!(repo.writes.is_empty());
    }
    let mut repo = Repo::new();
    repo.label("area:cpu");
    assert_eq!(repo.sync().unwrap()["result"], "no_request");
    assert!(repo.writes.is_empty());
}

#[test]
fn bot_receipt_requires_complete_unambiguous_identity_and_source() {
    let mut repo = review();
    repo.sync().unwrap();
    let original = repo.comments[0].clone();
    let mut foreign = original.clone();
    foreign["user"]["type"] = json!("User");
    assert!(Saved::parse(&foreign, 1).unwrap().is_none());
    foreign["user"] = Value::Null;
    assert!(Saved::parse(&foreign, 1).is_err());
    assert!(Saved::parse(&original, 2).is_err());
    let saved = repo.saved();
    for variant in 0..7 {
        let mut changed = saved.receipt.clone();
        match variant {
            0 => changed.project_number = 4,
            1 => changed.repository = "other/repo".into(),
            2 => changed.label = Some("status:ready".into()),
            3 => changed.acknowledged_through = Some(98),
            4 => changed.event_id = None,
            5 => changed.recorded_at = "2026-12-24".into(),
            _ => changed.observed_status = Some("Maybe".into()),
        }
        repo.comments[0]["body"] = json!(changed.body().unwrap());
        assert!(repo.sync().is_err(), "case {variant}");
    }
    repo.comments = vec![original.clone(), original.clone()];
    assert!(repo.sync().is_err());
    repo.comments = vec![original];
    repo.after = |_, path| {
        if path.contains("/comments?") {
            bail!("offline")
        } else {
            Ok(())
        }
    };
    assert!(repo.sync().is_err());
    assert_eq!(repo.writes, ["post", "set", "edit"]);
}

#[test]
fn newest_unacknowledged_request_wins_then_board_edits_are_preserved() {
    let mut repo = review();
    assert_eq!(repo.sync().unwrap()["result"], "applied");
    assert_eq!(repo.writes, ["post", "set", "edit"]);
    repo.card["fieldValueByName"]["name"] = json!("Verification");
    assert_eq!(repo.sync().unwrap()["result"], "already_acknowledged");
    assert_eq!(repo.writes.len(), 3);
    repo.label("status:in-progress");
    repo.label("status:ready");
    repo.writes.clear();
    let result = sync::reconcile(
        &mut repo,
        1,
        &Trigger::Event(json!({"action":"labeled","label":{"name":"status:in-progress"}})),
        "",
    )
    .unwrap();
    assert_eq!(result["request_event_id"], 3);
    assert_eq!(result["observed_status"], "Ready");
    assert_eq!(repo.issue["labels"], json!([{"name":"status:ready"}]));
    assert_eq!(repo.writes, ["edit", "set", "delete", "delete", "edit"]);
}

#[test]
fn exact_match_and_archived_lifecycle_do_not_mutate_board() {
    let mut repo = Repo::new();
    repo.label("status:ready");
    repo.sync().unwrap();
    assert_eq!(repo.writes, ["post"]);
    repo.card["isArchived"] = json!(true);
    repo.push("closed", "");
    assert_eq!(repo.sync().unwrap()["result"], "archived");
    assert_eq!(repo.issue["labels"], json!([]));
    repo.push("reopened", "");
    assert_eq!(repo.sync().unwrap()["result"], "archived");
    assert!(!repo.writes.contains(&"set"));
    repo.label("status:review");
    repo.writes.clear();
    assert_eq!(repo.sync().unwrap()["observed_status"], "Review");
    assert_eq!(repo.writes, ["edit", "unarchive", "set", "edit"]);
}

#[test]
fn close_enrolls_as_done_and_reopen_never_replays_retained_labels() {
    let mut repo = review();
    repo.label("status:unknown");
    repo.card = Value::Null;
    repo.push("closed", "");
    repo.issue["state_reason"] = json!("not_planned");
    let result = repo.sync().unwrap();
    assert_eq!(result["observed_status"], "Done");
    assert_eq!(repo.issue["state_reason"], "not_planned");
    assert_eq!(repo.saved().receipt.event, "closed");
    assert_eq!(
        repo.writes,
        ["post", "add", "set", "delete", "delete", "edit"]
    );
    assert_eq!(
        repo.requests
            .iter()
            .filter(|s| s.ends_with("/events?per_page=100"))
            .count(),
        7
    );
    let mut repo = review();
    repo.push("closed", "");
    repo.push("reopened", "");
    assert!(repo.sync().is_err());
    let mut repo = review();
    repo.sync().unwrap();
    repo.push("closed", "");
    repo.push("reopened", "");
    assert_eq!(repo.sync().unwrap()["observed_status"], "Backlog");
    assert!(repo.issue["labels"].as_array().unwrap().is_empty());
}

#[test]
fn repair_requires_current_card_and_cannot_change_lifecycle() {
    let mut repo = review();
    for (expected, status) in [
        ("missing", "Review"),
        ("unset", "Review"),
        ("Ready", "Done"),
        ("Review", "Verification"),
        ("Ready", "Unknown"),
    ] {
        assert!(repair(&mut repo, expected, status).is_err());
    }
    repo.card["isArchived"] = json!(true);
    assert!(repair(&mut repo, "Ready", "Review").is_err());
    assert!(repo.writes.is_empty());
    repo.card = Value::Null;
    assert_eq!(
        repair(&mut repo, "missing", "Review").unwrap()["result"],
        "repaired"
    );
    assert_eq!(repo.saved().receipt.event, "repair");
    assert!(repo.saved().receipt.event_id.is_none());
    repo.card["fieldValueByName"] = Value::Null;
    assert_eq!(
        repair(&mut repo, "unset", "Verification").unwrap()["observed_status"],
        "Verification"
    );
    assert_eq!(repo.waits, 0);
}

#[test]
fn recent_card_waits_for_default_with_one_minute_bound() {
    for appears in [true, false] {
        let mut repo = review();
        repo.card["createdAt"] = json!(now());
        repo.card["fieldValueByName"] = Value::Null;
        if appears {
            repo.defaults
                .extend([Value::Null, json!({"name":"Backlog"})]);
        }
        assert_eq!(repo.sync().is_ok(), appears);
        assert_eq!(repo.waits, if appears { 2 } else { 30 });
        assert_eq!(repo.writes.contains(&"set"), appears);
    }
}

#[test]
fn uncertain_writes_resume_from_pending_without_replaying() {
    for failure in ["post", "set", "delete", "edit"] {
        let mut repo = Repo::new();
        repo.label("status:ready");
        repo.label("status:review");
        repo.paths.insert("failure".into(), json!(failure));
        repo.after = |repo, event| {
            if repo.paths["failure"] == event {
                bail!("reply lost")
            }
            Ok(())
        };
        assert!(repo.sync().is_err());
        let before = repo.writes.len();
        repo.after = |_, _| Ok(());
        if failure == "post" {
            assert!(repo.sync().is_err());
            assert_eq!(repo.writes.len(), before);
            assert_eq!(repo.saved().receipt.state, "pending");
        } else {
            assert_eq!(
                repo.sync().unwrap()["result"],
                if failure == "edit" {
                    "already_acknowledged"
                } else {
                    "confirmed_pending"
                }
            );
            assert_eq!(repo.writes, ["post", "set", "delete", "edit"]);
            assert_eq!(repo.saved().receipt.state, "applied");
        }
    }
}

#[test]
fn competing_requested_change_or_missing_proof_stops_receipt_and_cleanup() {
    for variant in 0..6 {
        let mut repo = Repo::new();
        repo.label("status:ready");
        repo.label("status:review");
        repo.push("closed", "");
        repo.paths.insert("variant".into(), json!(variant));
        repo.after = |repo, event| {
            if event == "delete" {
                match repo.paths["variant"].as_i64().unwrap() {
                    0 => repo.label("status:in-progress"),
                    1 => repo.label("status:ready"),
                    2 => repo.issue["state_reason"] = json!("not_planned"),
                    3 => repo.card["fieldValueByName"]["name"] = json!("Verification"),
                    4 => {
                        repo.events.remove(0);
                        repo.events.pop();
                    }
                    _ => {
                        if repo.events.len() == 5 {
                            repo.events[3]["id"] = json!(51)
                        }
                    }
                }
            }
            Ok(())
        };
        assert!(repo.sync().is_err(), "case {variant}");
        if matches!(variant, 0 | 1 | 2 | 4) {
            assert_eq!(repo.writes, ["post", "set", "delete"]);
        }
        assert_eq!(repo.saved().receipt.state, "pending");
    }
}

#[test]
fn client_preserves_uncertain_attempt_and_manual_repair() {
    for variant in 0..6 {
        let mut repo = review();
        repo.after = |_, event| {
            if event == "set" {
                bail!("lost")
            } else {
                Ok(())
            }
        };
        if variant == 5 {
            assert!(repair(&mut repo, "Ready", "Review").is_err());
        } else {
            assert!(repo.sync().is_err());
        }
        repo.after = |_, _| Ok(());
        match variant {
            0 => repo.card["fieldValueByName"]["name"] = json!("Verification"),
            1 => repo.card["isArchived"] = json!(true),
            2 => repo.events.clear(),
            3 => repo.push("closed", ""),
            4 => repo.label("status:verification"),
            _ => {}
        }
        let result = request(&mut repo, "verification").unwrap();
        assert_eq!(result["result"], "unconfirmed");
        assert_eq!(result["receipt"]["state"], "pending");
        if variant == 5 {
            assert!(result["event_id"].is_null());
            assert!(result["next"].as_str().unwrap().contains("manual repair"));
        } else {
            assert!(repo.sync().is_err());
        }
        assert_eq!(repo.writes, ["post", "set"]);
    }
}

#[test]
fn client_relabels_once_but_stops_on_intervening_intent_or_pending() {
    let mut repo = review();
    let result = request(&mut repo, "review").unwrap();
    assert_eq!(result["result"], "unconfirmed");
    assert_eq!(result["event_id"], 3);
    assert_eq!(repo.writes, ["delete", "label"]);
    let mut repo = review();
    repo.after = |repo, event| {
        if event == "delete" {
            repo.label("status:ready");
        }
        Ok(())
    };
    assert!(request(&mut repo, "review").is_err());
    assert_eq!(repo.writes, ["delete"]);
    let mut repo = review();
    repo.sync().unwrap();
    repo.events.clear();
    assert!(request(&mut repo, "verification").is_err());
    assert!(!repo.writes.contains(&"label"));
}

#[test]
fn fresh_receipt_is_rechecked_against_current_intent() {
    for superseded in [false, true] {
        let mut repo = Repo::new();
        repo.paths.insert("superseded".into(), json!(superseded));
        repo.after = |repo, event| {
            if event == "label" {
                repo.after = |_, _| Ok(());
                repo.sync()?;
                if repo.paths["superseded"] == true {
                    repo.after = |repo, path| {
                        if path.contains("/comments?") {
                            repo.label("status:verification");
                        }
                        Ok(())
                    };
                }
            }
            Ok(())
        };
        let result = request(&mut repo, "review");
        if superseded {
            assert!(result.is_err());
        } else {
            assert_eq!(result.unwrap()["result"], "acknowledged");
            Source::read(&mut repo, 1)
                .unwrap()
                .verify(&repo.saved().receipt)
                .unwrap();
        }
    }
}
