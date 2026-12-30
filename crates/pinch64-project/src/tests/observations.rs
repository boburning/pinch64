// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::context::{Options, inspect, recent};
use crate::model::PROJECT;
use crate::{audit, snapshot};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use std::time::Instant;

fn args() -> Options {
    Options {
        issue: 1,
        ..Options::default()
    }
}
fn reader(count: u64) -> Repo {
    let mut repo = Repo::new();
    repo.comments = (1..=count).map(|id| comment(id, "current claim")).collect();
    repo.issue["comments"] = json!(count);
    repo.paths
        .insert(format!("{API}/pulls?state=open&per_page=100"), json!([]));
    repo.paths.insert(
        format!("{API}/issues/1/sub_issues?per_page=100"),
        json!([issue(3)]),
    );
    repo.paths.insert(
        format!("{API}/issues/1/dependencies/blocked_by?per_page=100"),
        json!([]),
    );
    let data = json!({"schema":1,"project":PROJECT,"read_started_at":"2026-12-23T00:00:00Z",
        "issues":{"1":{"status":"Ready","priority":null,"size":null}}});
    repo.paths.insert(
        format!("{API}/contents/project.json?ref=project-snapshot"),
        json!({"encoding":"base64","sha":"snapshot","content":STANDARD.encode(data.to_string())}),
    );
    repo
}

#[test]
fn omitted_claims_and_lag_remain_explicit_when_other_observations_succeed() {
    let mut repo = reader(12);
    repo.label("status:review");
    let result = inspect(&mut repo, &args()).unwrap();
    assert_eq!(result["project"]["status"], "Ready");
    assert_eq!(result["project"]["predates_known_change"], true);
    assert_eq!(result["dependencies/blocked_by"], json!([]));
    assert!(result.get("dependencies/blocking").is_none());
    assert!(result["sub_issues"][0].get("body").is_none());
    assert_eq!(result["older_comments_omitted"], 2);
    repo.events.clear();
    let result = inspect(&mut repo, &args()).unwrap();
    assert!(result.get("project").is_none());
    assert!(result.get("reopened_event_id").is_none());
    assert_eq!(result["comments"].as_array().unwrap().len(), 10);
    let fields: Vec<_> = result["unknown"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["field"].as_str().unwrap())
        .collect();
    for field in [
        "historical_ownership",
        "history",
        "project",
        "dependencies/blocking",
    ] {
        assert!(fields.contains(&field));
    }
    assert!(repo.writes.is_empty());
}

fn unknown_fields(result: &Value) -> Vec<&str> {
    result["unknown"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["field"].as_str().unwrap())
        .collect()
}
fn pointer_reads(repo: &Repo) -> usize {
    let single = |path: &&String| path.contains("/issues/comments/");
    repo.requests.iter().filter(single).count()
}
/// A body that points at every comment, one of them twice, and at another issue.
fn point_at_every_comment(repo: &mut Repo) {
    let links: Vec<_> = repo
        .comments
        .iter()
        .map(|c| c["html_url"].as_str().unwrap())
        .collect();
    repo.issue["body"] = json!(format!(
        "{}\n{}\n{WEB}/issues/2#issuecomment-80",
        links.join("\n"),
        links[0]
    ));
}

#[test]
fn pointers_within_the_read_bound_are_all_read_and_none_is_reported_unread() {
    let mut repo = reader(23);
    point_at_every_comment(&mut repo);
    let result = inspect(&mut repo, &args()).unwrap();
    assert_eq!(pointer_reads(&repo), 13);
    assert_eq!(result["comments"].as_array().unwrap().len(), 23);
    assert_eq!(result["unread_comment_pointers"], 0);
    assert_eq!(result["older_comments_omitted"], 0);
    assert!(result.get("unread_comment_pointer_ids").is_none());
    assert!(result.get("comment_discovery").is_none());
    assert!(!unknown_fields(&result).contains(&"comment_pointers"));
}

#[test]
fn pointers_past_the_read_bound_are_reported_unread_and_triage_never_expands_them() {
    let mut repo = reader(35);
    point_at_every_comment(&mut repo);
    let result = inspect(&mut repo, &args()).unwrap();
    assert_eq!(pointer_reads(&repo), 20);
    assert_eq!(result["comments"].as_array().unwrap().len(), 30);
    assert_eq!(result["unread_comment_pointers"], 5);
    assert_eq!(result["unread_comment_pointer_ids"], json!([1, 2, 3, 4, 5]));
    assert_eq!(result["older_comments_omitted"], 5);
    let discovery = result["comment_discovery"].as_str().unwrap();
    assert!(discovery.starts_with("Incomplete."), "{discovery}");
    assert!(unknown_fields(&result).contains(&"comment_pointers"));
    repo.requests.clear();
    let result = inspect(
        &mut repo,
        &Options {
            recent_comments: true,
            ..args()
        },
    )
    .unwrap();
    assert_eq!(result["unread_comment_pointers"], 25);
    assert_eq!(result["comments"][0]["id"], 26);
    assert_eq!(pointer_reads(&repo), 0);
    let selected = inspect(
        &mut repo,
        &Options {
            comments: vec![1, 1, 2],
            ..args()
        },
    )
    .unwrap();
    assert_eq!(selected["older_comments_omitted"], 23);
    assert_eq!(selected["comments"].as_array().unwrap().len(), 12);
    // An explicit selection is the caller's override of the bound.
    repo.requests.clear();
    let selected = inspect(
        &mut repo,
        &Options {
            comments: (1..=25).collect(),
            ..args()
        },
    )
    .unwrap();
    assert_eq!(pointer_reads(&repo), 25);
    assert_eq!(selected["older_comments_omitted"], 0);
    assert!(selected.get("unread_comment_pointers").is_none());
    assert!(!unknown_fields(&selected).contains(&"comment_pointers"));
    assert!(
        inspect(
            &mut repo,
            &Options {
                comments: vec![1],
                recent_comments: true,
                ..args()
            }
        )
        .is_err()
    );
    repo.comments[0]["issue_url"] = json!("https://api.github.com/repos/other/issue/1");
    assert!(
        inspect(
            &mut repo,
            &Options {
                comments: vec![1],
                ..args()
            }
        )
        .is_err()
    );
}

#[test]
fn comment_window_checks_count_and_all_identities_across_page_boundary() {
    let mut repo = reader(201);
    let data = repo.issue.clone();
    let (comments, omitted) = recent(&mut repo, &data, 10).unwrap();
    assert_eq!(omitted, 191);
    assert_eq!(comments[0]["id"], 192);
    assert_eq!(repo.requests.len(), 2);
    assert!(repo.requests[0].ends_with("page=2"));
    repo.comments[200] = repo.comments[131].clone();
    assert!(recent(&mut repo, &data, 10).is_err());
    repo.comments.pop();
    assert!(recent(&mut repo, &data, 10).is_err());
    repo.comments.push(comment(201, "new comment"));
    repo.comments[100]["issue_url"] = json!("https://api.github.com/repos/other/issue/1");
    assert!(recent(&mut repo, &data, 10).is_err());
}

#[test]
fn pr_discovery_preserves_failed_open_checks_and_only_defers_closed_prs() {
    let mut repo = reader(1);
    let head = "a".repeat(40);
    repo.comments[0]["body"] = json!(format!("Also see {WEB}/pull/4"));
    repo.paths.insert(
        format!("{API}/pulls?state=open&per_page=100"),
        json!([{"number":3,"body":"Addresses #1"},{"number":5,"body":"Refs #11"}]),
    );
    for (number, state) in [(3, "open"), (4, "closed")] {
        repo.paths.insert(
            format!("{API}/pulls/{number}"),
            json!({"number":number,"head":{"sha":head},"state":state}),
        );
    }
    repo.paths.insert(format!("{API}/actions/runs?event=pull_request&head_sha={head}&per_page=100"),
        json!({"total_count":1,"workflow_runs":[{"id":51,"head_sha":head,"status":"completed","conclusion":"failure"}]}));
    let result = inspect(
        &mut repo,
        &Options {
            defer_closed_ci: true,
            ..args()
        },
    )
    .unwrap();
    assert_eq!(result["pull_requests"].as_array().unwrap().len(), 2);
    assert_eq!(result["pull_requests"][0]["ci"][0]["conclusion"], "failure");
    assert_eq!(result["pull_requests"][1]["ci_deferred"], true);
    let result = inspect(&mut repo, &args()).unwrap();
    assert_eq!(result["pull_requests"][1]["ci"][0]["conclusion"], "failure");
    repo.issue["body"] = json!(
        (1..22)
            .map(|n| format!("{WEB}/pull/{n}\n"))
            .collect::<String>()
    );
    let selected = Options {
        prs: vec![4],
        ..args()
    };
    assert_eq!(
        inspect(&mut repo, &selected).unwrap()["pull_requests"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    repo.paths.get_mut(&format!("{API}/pulls/4")).unwrap()["number"] = json!(8);
    assert!(inspect(&mut repo, &selected).is_err());
}

#[test]
fn prs_past_the_read_bound_are_listed_unread_and_open_citations_are_read_first() {
    let mut repo = reader(1);
    let head = "a".repeat(40);
    repo.issue["body"] = json!(
        (1..22)
            .map(|n| format!("{WEB}/pull/{n}\n"))
            .collect::<String>()
    );
    repo.paths.insert(
        format!("{API}/pulls?state=open&per_page=100"),
        json!([{"number":1,"body":"Addresses #1"}]),
    );
    for number in 1..22 {
        let state = if number == 1 { "open" } else { "closed" };
        repo.paths.insert(
            format!("{API}/pulls/{number}"),
            json!({"number":number,"head":{"sha":head},"state":state}),
        );
    }
    repo.paths.insert(
        format!("{API}/actions/runs?event=pull_request&head_sha={head}&per_page=100"),
        json!({"total_count":0,"workflow_runs":[]}),
    );
    let numbers = |result: &Value| -> Vec<u64> {
        let rows = result["pull_requests"].as_array().unwrap();
        rows.iter()
            .map(|row| row["number"].as_u64().unwrap())
            .collect()
    };
    let triage = Options {
        defer_closed_ci: true,
        ..args()
    };
    let result = inspect(&mut repo, &triage).unwrap();
    let mut expected = vec![1];
    expected.extend(3..22);
    assert_eq!(numbers(&result), expected);
    assert_eq!(result["pull_requests_not_read"], json!([2]));
    let discovery = result["pr_discovery"].as_str().unwrap();
    assert!(discovery.starts_with("Incomplete."), "{discovery}");
    assert!(unknown_fields(&result).contains(&"pull_requests"));
    // An explicit selection is the caller's override of the bound.
    let selected = Options {
        prs: (1..22).collect(),
        ..triage
    };
    let result = inspect(&mut repo, &selected).unwrap();
    assert_eq!(numbers(&result).len(), 21);
    assert!(result.get("pull_requests_not_read").is_none());
    assert!(!unknown_fields(&result).contains(&"pull_requests"));
}

fn page(nodes: Value, count: u64, more: bool) -> Value {
    json!({"data":{"user":{"projectV2":{"public":true,"field":{"__typename":"ProjectV2SingleSelectField"},
        "items":{"totalCount":count,"nodes":nodes,"pageInfo":{"hasNextPage":more,"endCursor":"next"}}}}}})
}
fn card(n: u64) -> Value {
    json!({"isArchived":false,"content":{"number":n,"repository":{"isPrivate":false,"nameWithOwner":REPO}},
        "status":{"name":"Review"},"size":null,"priority":null})
}

struct Pages(VecDeque<Value>);
impl Api for Pages {
    fn send(&mut self, r: Request<'_>) -> Result<Reply> {
        assert!(!r.write());
        assert_eq!(r.scope, Scope::Project);
        let vars = &r.payload.unwrap()["variables"];
        assert!(matches!(&vars["endCursor"], Value::Null) || vars["endCursor"] == "next");
        Ok(reply(self.0.pop_front().context("extra page")?))
    }
}

#[test]
fn export_contains_only_public_active_issue_fields() {
    let mut archived = card(2);
    archived["isArchived"] = json!(true);
    let mut private = card(3);
    private["content"]["repository"]["isPrivate"] = json!(true);
    let mut foreign = card(4);
    foreign["content"]["repository"]["nameWithOwner"] = json!("other/repo");
    let mut api = Pages(
        [
            page(json!([card(1), archived, private]), 5, true),
            page(json!([foreign, card(5)]), 5, false),
        ]
        .into(),
    );
    let exported = snapshot::export(&mut api).unwrap();
    snapshot::validate_export(exported.as_bytes()).unwrap();
    let data: Value = serde_json::from_str(&exported).unwrap();
    assert_eq!(
        data["issues"],
        json!({"1":{"status":"Review","priority":null,"size":null},
        "5":{"status":"Review","priority":null,"size":null}})
    );
}

#[test]
fn incomplete_private_duplicate_or_partial_graphql_never_exports() {
    for variant in 0..8 {
        let mut first = page(json!([card(1)]), 2, true);
        let mut second = page(json!([card(2)]), 2, false);
        match variant {
            0 => first["errors"] = json!([{"message":"partial"}]),
            1 => first["data"]["user"]["projectV2"]["public"] = json!(false),
            2 => first["data"]["user"]["projectV2"]["field"] = Value::Null,
            3 => second = page(json!([card(1)]), 2, false),
            4 => second = page(json!([card(2)]), 3, false),
            5 => second = page(json!([]), 2, false),
            6 => first["data"]["user"]["projectV2"]["items"]["pageInfo"]["endCursor"] = Value::Null,
            _ => first = page(json!([]), 0, false),
        }
        assert!(
            snapshot::export(&mut Pages([first, second].into())).is_err(),
            "case {variant}"
        );
    }
}

struct Discovery {
    repo: Repo,
    variant: u8,
}
impl Api for Discovery {
    fn send(&mut self, r: Request<'_>) -> Result<Reply> {
        assert!(!r.write());
        if !r.path.starts_with("search/issues?") {
            return self.repo.send(r);
        }
        let item = json!({"number":1,"repository_url":format!("https://api.github.com/{API}")});
        let mut result = json!({"total_count":1,"incomplete_results":false,"items":[item]});
        match self.variant {
            1 => result["incomplete_results"] = json!(true),
            2 => {
                result["items"][0]["repository_url"] =
                    json!("https://api.github.com/repos/other/project")
            }
            3 => {
                if r.path.ends_with("page=2") {
                    bail!("offline")
                }
                result["total_count"] = json!(102);
            }
            _ => {}
        }
        Ok(reply(result))
    }
}

#[test]
fn audit_deduplicates_and_reports_truncation_deadline_and_uncertainty() {
    for variant in 0..5 {
        let mut api = Discovery {
            repo: reader(0),
            variant,
        };
        api.repo.push("closed", "");
        let deadline = Instant::now() + Duration::from_secs(if variant == 4 { 0 } else { 3 });
        let result = audit::inspect(&mut api, 200, deadline).unwrap();
        assert_eq!(result["mode"], "report-only");
        assert_eq!(result["changes"], 0);
        assert_eq!(result["coverage"], "partial");
        if matches!(variant, 2 | 4) {
            assert_eq!(result["checked_issues"], 0);
        } else {
            assert_eq!(result["checked_issues"], 1);
            assert_eq!(result["findings"][0]["kind"], "closure_projection");
            assert_eq!(result["discovery"][0]["complete"], variant == 0);
        }
        if variant == 4 {
            assert!(result["unknown"].to_string().contains("time budget"));
        }
    }
}

#[test]
fn a_public_card_cannot_hide_missing_issue_metadata_on_the_same_page() {
    let export = |second| {
        snapshot::export(&mut Pages(
            [page(json!([card(1), second]), 2, false)].into(),
        ))
    };
    for path in [
        "/isArchived",
        "/content",
        "/content/number",
        "/content/repository",
        "/content/repository/nameWithOwner",
        "/content/repository/isPrivate",
    ] {
        let mut second = card(2);
        let (parent, key) = path.rsplit_once('/').unwrap();
        second
            .pointer_mut(parent)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove(key)
            .unwrap();
        assert!(export(second).is_err(), "missing {path}");
    }
    for content in [Value::Null, json!({})] {
        assert!(export(json!({"isArchived":false,"content":content})).is_ok());
    }
}
