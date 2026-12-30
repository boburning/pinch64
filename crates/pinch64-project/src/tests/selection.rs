// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::next::{Options, candidates};

fn item(n: u64, labels: &[&str], parent: Option<u64>, children: u64) -> Value {
    let mut row = issue(n);
    row["labels"] = Value::Array(labels.iter().map(|name| json!({"name":name})).collect());
    row["sub_issues_summary"]["total"] = json!(children);
    if let Some(parent) = parent {
        row["parent_issue_url"] = json!(format!("https://api.github.com/{API}/issues/{parent}"));
    }
    row
}

fn ranked(n: u64) -> Value {
    item(n, &["priority:now"], None, 0)
}
fn open() -> String {
    format!("{API}/issues?state=open&sort=created&direction=asc&per_page=100")
}
fn blockers(n: u64) -> String {
    format!("{API}/issues/{n}/dependencies/blocked_by?per_page=100")
}

fn backlog(mut rows: Vec<Value>, deps: &[(u64, &[u64])]) -> Repo {
    let mut api = Repo::new();
    for &(n, parents) in deps {
        let open = rows
            .iter()
            .filter(|r| parents.contains(&r["number"].as_u64().unwrap()) && r["state"] == "open")
            .count();
        let row = rows.iter_mut().find(|r| r["number"] == n).unwrap();
        row["issue_dependencies_summary"]["blocked_by"] = json!(open);
        row["issue_dependencies_summary"]["total_blocked_by"] = json!(parents.len());
    }
    for &(n, parents) in deps {
        let data = parents
            .iter()
            .map(|&n| rows.iter().find(|r| r["number"] == n).unwrap().clone())
            .collect();
        api.paths.insert(blockers(n), Value::Array(data));
    }
    rows.retain(|r| r["state"] == "open");
    api.paths.insert(open(), Value::Array(rows));
    api
}

fn run(api: &mut Repo) -> Value {
    let result = candidates(
        api,
        &Options {
            limit: 5,
            skips: vec![],
            timeout: 180,
        },
    )
    .unwrap();
    assert!(api.writes.is_empty());
    result
}
fn ids(result: &Value, key: &str) -> Vec<u64> {
    result[key]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["issue"].as_u64().unwrap())
        .collect()
}

#[test]
fn closest_priority_local_urgency_and_ancestor_pauses_are_live() {
    let mut api = backlog(
        vec![
            item(3, &["priority:later"], None, 1),
            item(4, &["priority:next", "work:urgent"], Some(3), 2),
            item(5, &[], Some(4), 0),
            item(6, &["priority:now"], Some(4), 0),
            item(7, &["work:urgent"], None, 0),
            issue(8),
        ],
        &[],
    );
    let result = run(&mut api);
    assert_eq!(ids(&result, "candidates"), [7, 6, 5]);
    assert_eq!(result["candidates"][2]["priority_source"]["issue"], 4);
    assert_eq!(result["candidates"][2]["ancestors"], json!([4, 3]));
    assert_eq!(result["candidates"][2]["urgent"], false);
    assert!(
        result["candidates"][2]["next_context"]
            .as_str()
            .unwrap()
            .starts_with("cargo xtask project context 5")
    );
    assert_eq!(result["counts"]["unranked"], 1);
    assert_eq!(api.requests.len(), 1);
    api.paths.get_mut(&open()).unwrap()[0]["labels"] = json!([{"name":"work:paused"}]);
    assert_eq!(ids(&run(&mut api), "candidates"), [7]);
    api.paths.get_mut(&open()).unwrap()[0]["labels"] = json!([]);
    assert_eq!(ids(&run(&mut api), "candidates"), [7, 6, 5]);
}

#[test]
fn ordering_skips_and_limits_do_not_claim_or_rerank_issues() {
    for mut rows in [
        vec![ranked(3), ranked(1), ranked(2)],
        vec![ranked(2), ranked(3), ranked(1)],
    ] {
        rows[0]["labels"]
            .as_array_mut()
            .unwrap()
            .push(json!({"name":"status:in-progress"}));
        let mut api = backlog(rows, &[]);
        let before = api.paths.clone();
        assert_eq!(ids(&run(&mut api), "candidates"), [1, 2, 3]);
        let result = candidates(
            &mut api,
            &Options {
                limit: 1,
                skips: vec!["2:device unavailable".to_owned()],
                timeout: 180,
            },
        )
        .unwrap();
        assert_eq!(ids(&result, "candidates"), [1]);
        assert_eq!(ids(&result, "bypassed"), [2]);
        assert_eq!(result["counts"]["omitted_candidates"], 1);
        assert_eq!(api.paths, before);
        assert!(api.writes.is_empty());
    }
    let mut api = Repo::new();
    for (limit, skips) in [
        (0, vec![]),
        (51, vec![]),
        (1, vec!["2:".into()]),
        (1, vec!["1:x".into(), "1:y".into()]),
    ] {
        let options = Options {
            limit,
            skips,
            timeout: 180,
        };
        assert!(candidates(&mut api, &options).is_err());
    }
    assert!(api.requests.is_empty());
}

#[test]
fn transitive_prerequisites_advance_but_never_override_explicit_demotion_or_pause() {
    let mut api = backlog(
        vec![ranked(9), issue(5), issue(6), ranked(2)],
        &[(9, &[5]), (5, &[6])],
    );
    let result = run(&mut api);
    assert_eq!(ids(&result, "candidates"), [6, 2]);
    assert_eq!(result["candidates"][0]["priority_source"]["issue"], 9);
    assert!(ids(&result, "bypassed").contains(&9));
    for (labels, expected) in [
        (&["priority:later"][..], vec![2, 5]),
        (&["work:paused"], vec![2]),
    ] {
        let mut api = backlog(
            vec![ranked(9), item(5, labels, None, 0), ranked(2)],
            &[(9, &[5])],
        );
        assert_eq!(ids(&run(&mut api), "candidates"), expected);
    }
    let mut api = backlog(
        vec![item(9, &["priority:now", "work:paused"], None, 0), issue(5)],
        &[(9, &[5])],
    );
    assert_eq!(run(&mut api)["result"], "no_candidates");
}

#[test]
fn inconsistent_ancestor_invalidates_children_and_consumers_without_promoting_blockers() {
    for variant in 0..5 {
        let mut api = backlog(
            vec![
                item(4, &["priority:now"], None, 1),
                item(5, &[], Some(4), 0),
                ranked(6),
                issue(7),
            ],
            &[(5, &[7]), (6, &[4])],
        );
        let change = &mut api.paths.get_mut(&blockers(6)).unwrap()[0];
        match variant {
            0 => change["labels"] = json!([{"name":"work:paused"}]),
            1 => change["labels"] = json!([{"name":"priority:now"},{"name":"priority:later"}]),
            2 => change["issue_dependencies_summary"] = Value::Null,
            3 => change["state"] = Value::Null,
            _ => change["state"] = json!("closed"),
        }
        let result = run(&mut api);
        assert_eq!(result["complete"], false);
        assert_eq!(ids(&result, "unknown"), [4, 5, 6]);
        assert!(ids(&result, "candidates").is_empty());
        assert_eq!(result["counts"]["unranked"], 1);
    }
}

#[test]
fn foreign_blockers_are_distinct_and_only_completed_resolves_dependencies() {
    for reason in [
        json!("not_planned"),
        json!("duplicate"),
        Value::Null,
        json!("completed"),
    ] {
        let mut closed = issue(2);
        closed["state"] = json!("closed");
        closed["state_reason"] = reason.clone();
        let result = run(&mut backlog(vec![ranked(1), closed], &[(1, &[2])]));
        assert_eq!(
            ids(&result, "candidates").len(),
            usize::from(reason == "completed")
        );
    }
    let mut api = backlog(vec![ranked(1), issue(2)], &[(1, &[2])]);
    let blocker = &mut api.paths.get_mut(&blockers(1)).unwrap()[0];
    blocker["url"] = json!("https://api.github.com/repos/example/other/issues/2");
    blocker["html_url"] = json!("https://github.com/example/other/issues/2");
    let result = run(&mut api);
    assert_eq!(result["bypassed"][0]["blockers"][0]["local"], false);
    assert!(ids(&result, "candidates").is_empty());
}

#[test]
fn conflicting_closed_dispositions_cancel_all_consumers() {
    let mut closed = issue(4);
    closed["state"] = json!("closed");
    closed["state_reason"] = json!("completed");
    let mut api = backlog(vec![ranked(1), ranked(2), closed], &[(1, &[4]), (2, &[4])]);
    api.paths.get_mut(&blockers(2)).unwrap()[0]["state_reason"] = json!("not_planned");
    let result = run(&mut api);
    assert_eq!(ids(&result, "unknown"), [1, 2, 4]);
    assert_eq!(result["result"], "unconfirmed");
}

#[test]
fn missing_cyclic_conflicting_or_repeated_inputs_are_never_a_complete_queue() {
    let mut wrong = item(2, &["priority:now"], Some(5), 0);
    wrong["parent_issue_url"] = json!("https://api.github.com/repos/example/other/issues/5");
    for mut api in [
        Repo::new(),
        backlog(vec![ranked(2), ranked(2)], &[]),
        backlog(vec![item(2, &["priority:now"], Some(5), 0)], &[]),
        backlog(vec![wrong], &[]),
        backlog(
            vec![
                item(2, &[], Some(3), 0),
                item(3, &["priority:now"], Some(2), 0),
            ],
            &[],
        ),
        backlog(
            vec![item(2, &["priority:now", "priority:next"], None, 0)],
            &[],
        ),
        backlog(
            vec![item(
                2,
                &["priority:now", "status:review", "status:ready"],
                None,
                0,
            )],
            &[],
        ),
        backlog(vec![ranked(2), ranked(3)], &[(2, &[3]), (3, &[2])]),
    ] {
        let result = run(&mut api);
        assert_eq!(result["result"], "unconfirmed");
        assert_eq!(result["candidates"], json!([]));
    }
}

/// One open issue per page, each page linking to the next.
struct Paged {
    pages: u64,
    served: u64,
}
impl Api for Paged {
    fn send(&mut self, r: Request<'_>) -> Result<Reply> {
        assert_eq!(r.method, "GET");
        self.served += 1;
        let n = self.served;
        let mut page = reply(json!([ranked(n)]));
        if n < self.pages {
            let next = format!(
                "<https://api.github.com/{}&page={}>; rel=\"next\"",
                open(),
                n + 1
            );
            page.headers.insert("link".into(), next);
        }
        Ok(page)
    }
}

#[test]
fn a_backlog_longer_than_twenty_pages_is_still_a_complete_ranking() {
    let mut api = Paged {
        pages: 25,
        served: 0,
    };
    let options = Options {
        limit: 5,
        skips: vec![],
        timeout: 180,
    };
    let result = candidates(&mut api, &options).unwrap();
    assert_eq!(result["complete"], true);
    assert_eq!(result["counts"]["open_issues"], 25);
    assert_eq!(api.served, 25);
}

#[test]
fn a_read_past_its_deadline_is_an_incomplete_ranking_that_names_the_flag() {
    use crate::api::Client;
    let mut api = Client::new(true, Some(std::time::Instant::now()));
    let options = Options {
        limit: 5,
        skips: vec![],
        timeout: 1,
    };
    let result = candidates(&mut api, &options).unwrap();
    assert_eq!(result["result"], "unconfirmed");
    assert_eq!(result["complete"], false);
    assert!(result["unknown"].to_string().contains("--timeout"));
    assert_eq!(api.reads, 0);
}

#[test]
fn only_next_and_audit_carry_a_deadline_and_each_takes_it_from_its_flag() {
    use clap::Parser;
    use std::time::Instant;
    let started = Instant::now();
    let parsed = |args: &[&str]| {
        let argv = std::iter::once("project").chain(args.iter().copied());
        crate::Options::try_parse_from(argv).map(|options| {
            crate::deadline(&options.action, started)
                .unwrap()
                .map(|end| (end - started).as_secs())
        })
    };
    assert_eq!(parsed(&["next"]).unwrap(), Some(180));
    assert_eq!(parsed(&["next", "--timeout", "900"]).unwrap(), Some(900));
    assert_eq!(parsed(&["audit"]).unwrap(), Some(180));
    assert_eq!(parsed(&["audit", "--timeout", "240"]).unwrap(), Some(240));
    assert_eq!(parsed(&["context", "1"]).unwrap(), None);
    assert!(parsed(&["next", "--timeout", "0"]).is_err());
    assert!(parsed(&["context", "1", "--timeout", "5"]).is_err());
}
