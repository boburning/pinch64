// SPDX-License-Identifier: GPL-3.0-or-later

//! Issue context keeps relationships, live comments and partial observations
//! separate. A missing optional read never becomes evidence of absence.

use crate::api::Api;
use crate::model::{
    API, comment_id, comment_view, fields, id, issue, issue_path, list, now, sha, text,
};
use crate::snapshot;
use crate::source::Source;
use anyhow::{Context, Result, ensure};
use clap::Args;
use pinch64_ci::{WEB, records, valid_sha};
use regex::Regex;
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashSet};

#[derive(Args, Default)]
pub struct Options {
    pub issue: u64,
    /// Add a selected comment, replacing automatic body-pointer expansion.
    #[arg(
        long = "comment",
        value_name = "ID",
        conflicts_with = "recent_comments"
    )]
    pub comments: Vec<u64>,
    /// Replace automatic PR discovery with explicit selections.
    #[arg(long = "pr", value_name = "NUMBER")]
    pub prs: Vec<u64>,
    /// Triage only. Do not read CI for closed PRs.
    #[arg(long)]
    pub defer_closed_ci: bool,
    /// Triage only. Do not expand comment pointers from the issue body.
    #[arg(long)]
    pub recent_comments: bool,
}

/// Automatic discovery spends one read for each comment pointer and two for
/// each PR. These bounds keep one call's cost small. History records no basis
/// for 20 itself (#2552). Past a bound the read goes on and reports what it
/// left out. An explicit `--comment` or `--pr` selection is read in full.
const POINTER_READS: usize = 20;
const PR_READS: usize = 20;

/// Only request the final page or two. Verify the live count and every
/// identity before discarding older comments from the observation.
pub fn recent(api: &mut dyn Api, issue: &Value, limit: usize) -> Result<(Vec<Value>, u64)> {
    let number = id(&issue["number"])?;
    let count = issue["comments"]
        .as_u64()
        .context("Invalid comment count")?;
    ensure!((1..=100).contains(&limit), "Invalid comment limit");
    let omitted = count.saturating_sub(limit as u64);
    let mut rows = Vec::new();
    let mut identifiers = HashSet::new();
    for index in omitted / 100..count.div_ceil(100) {
        let path = format!(
            "{}/comments?per_page=100&page={}",
            issue_path(number),
            index + 1
        );
        let data = api.get(&path)?;
        let page = list(&data)?;
        ensure!(
            page.len() as u64 == (count - index * 100).min(100),
            "Comments changed or a page is incomplete. Refresh task context."
        );
        for item in page {
            ensure!(
                identifiers.insert(comment_id(item, number)?),
                "Comments changed during pagination. Refresh task context."
            );
            rows.push(item.clone());
        }
    }
    Ok((rows.split_off(rows.len().saturating_sub(limit)), omitted))
}

fn related(issue: &Value) -> Result<Value> {
    id(&issue["number"])?;
    Ok(fields(
        issue,
        &["number", "html_url", "title", "state", "state_reason"],
    ))
}

fn captures(regex: &Regex, input: &Value) -> Result<BTreeSet<u64>> {
    regex
        .captures_iter(input.as_str().unwrap_or_default())
        .map(|c| {
            let n = c[1].parse::<u64>()?;
            ensure!(n > 0, "Expected positive comment and PR numbers");
            Ok(n)
        })
        .collect()
}

fn unknown(result: &mut Value, field: &str, reason: &str) {
    result["unknown"]
        .as_array_mut()
        .unwrap()
        .push(json!({"field":field,"reason":reason}));
}

fn optional(result: &mut Value, field: &str, observation: Result<Value>) {
    match observation {
        Ok(value) => result[field] = value,
        Err(error) => unknown(result, field, &error.to_string()),
    }
}

fn pr_context(api: &mut dyn Api, number: u64, defer: bool) -> Result<Value> {
    let pr = api.get(&format!("{API}/pulls/{number}"))?;
    ensure!(
        number > 0
            && pr["number"] == number
            && matches!(pr["state"].as_str(), Some("open" | "closed")),
        "Incomplete or mismatched task PR observation"
    );
    let head = text(&pr["head"]["sha"])?;
    ensure!(valid_sha(head), "Invalid PR head");
    let mut result = fields(&pr, &["number", "html_url", "state", "draft", "merged"]);
    result["head"] = json!(head);
    result["merge"] = if pr["merged"] == true {
        pr["merge_commit_sha"].clone()
    } else {
        Value::Null
    };
    if defer && pr["state"] == "closed" {
        result["ci_deferred"] = json!(true);
    } else {
        let runs = api.get(&format!(
            "{API}/actions/runs?event=pull_request&head_sha={head}&per_page=100"
        ))?;
        result["ci"] = Value::Array(
            records(&runs, "workflow_runs", "task PR CI")?
                .iter()
                .filter(|row| row["head_sha"] == head)
                .map(|row| fields(row, &["html_url", "path", "status", "conclusion"]))
                .collect(),
        );
    }
    Ok(result)
}

pub fn inspect(api: &mut dyn Api, args: &Options) -> Result<Value> {
    ensure!(
        !args.recent_comments || args.comments.is_empty(),
        "--recent-comments and --comment select different evidence"
    );
    let number = args.issue;
    let issue = issue(api, number)?;
    let pointers = if args.comments.is_empty() {
        captures(
            &Regex::new(&format!(
                r"{}/issues/{number}#issuecomment-([0-9]+)",
                regex::escape(WEB)
            ))?,
            &issue["body"],
        )?
    } else {
        args.comments.iter().copied().collect()
    };
    ensure!(!pointers.contains(&0), "Expected positive comment IDs");
    let mut output = json!({
        "issue":fields(&issue,&["number","html_url","title","body","state","state_reason","updated_at"]),
        "body_sha256":sha(issue["body"].as_str().unwrap_or_default()),
        "guides":[format!("{WEB}/blob/main/docs/DEVELOPMENT.md#claim-and-hand-off-a-slice"),
            format!("{WEB}/blob/main/docs/DEVELOPMENT.md#finish-the-claimed-outcome")],
        "unknown":[],"observed_at":now(),
    });
    let path = issue_path(number);
    let parent = api
        .get(&format!("{path}/parent"))
        .and_then(|data| related(&data));
    optional(&mut output, "parent", parent);
    for relation in [
        "sub_issues",
        "dependencies/blocked_by",
        "dependencies/blocking",
    ] {
        let observations = api.pages(&format!("{path}/{relation}")).and_then(|rows| {
            rows.iter()
                .map(related)
                .collect::<Result<_>>()
                .map(Value::Array)
        });
        optional(&mut output, relation, observations);
    }
    match Source::checked(api, &issue, None) {
        Ok(source) => {
            output["reopened_event_id"] = json!(source.reopened());
            let phase = snapshot::read(api).and_then(|data| snapshot::observation(&data, &source));
            optional(&mut output, "project", phase);
        }
        Err(error) => {
            unknown(&mut output, "history", &error.to_string());
            unknown(
                &mut output,
                "project",
                "Cannot assess snapshot freshness without history.",
            );
        }
    }
    let (mut comments, omitted) = recent(api, &issue, 10)?;
    let ids: BTreeSet<_> = comments
        .iter()
        .map(|c| id(&c["id"]))
        .collect::<Result<_>>()?;
    let outside: Vec<u64> = pointers.difference(&ids).copied().collect();
    let budget = if args.recent_comments {
        0
    } else if args.comments.is_empty() {
        POINTER_READS
    } else {
        outside.len()
    };
    // Comment IDs grow with time, so the tail holds the newest pointers.
    let (unread, selected) = outside.split_at(outside.len().saturating_sub(budget));
    for &identifier in selected {
        let comment = api.get(&format!("{API}/issues/comments/{identifier}"))?;
        ensure!(
            comment_id(&comment, number)? == identifier,
            "Comment pointer does not match the requested comment"
        );
        comments.push(comment);
    }
    if args.comments.is_empty() {
        output["unread_comment_pointers"] = json!(unread.len());
    }
    if !unread.is_empty() {
        output["unread_comment_pointer_ids"] = json!(unread);
    }
    if args.recent_comments {
        output["comment_discovery"] = json!(
            "Recent comments only. Inspect omitted claims and decisions with --comment ID before relying on them."
        );
        if !unread.is_empty() {
            unknown(
                &mut output,
                "comment_pointers",
                "Unexpanded body links may contain relevant evidence or PRs.",
            );
        }
    } else if !unread.is_empty() {
        // Claims and decisions can sit behind an unread pointer. Say so in
        // every place a reader looks, never as a complete context.
        let notice = format!(
            "Incomplete. Recent comments and the newest {POINTER_READS} of {} body pointers outside them. Read the rest with --comment ID before relying on claims, decisions or PR links.",
            outside.len()
        );
        // Standard error survives a pipe that keeps only one field.
        eprintln!("{notice}");
        output["comment_discovery"] = json!(notice);
        unknown(
            &mut output,
            "comment_pointers",
            &format!(
                "{} body pointers were not read. Earlier claims, decisions and PR links can be missing.",
                unread.len()
            ),
        );
    } else if !args.comments.is_empty() {
        output["comment_discovery"] = json!("Recent comments and explicit selections only.");
    }
    let remaining = issue["comments"]
        .as_u64()
        .unwrap()
        .checked_sub(comments.len() as u64)
        .context("Comments changed during expansion. Refresh task context.")?;
    output["comments"] = Value::Array(comments.iter().map(comment_view).collect());
    output["older_comments_before_expansion"] = json!(omitted);
    output["older_comments_omitted"] = json!(remaining);
    if omitted > 0 {
        unknown(
            &mut output,
            "historical_ownership",
            "Read current pointers. Older unlinked claims may exist.",
        );
    }
    let mut candidates: BTreeSet<_> = args.prs.iter().copied().collect();
    let mut skipped = Vec::new();
    if candidates.is_empty() {
        let link = Regex::new(&format!(r"{}/pull/([0-9]+)\b", regex::escape(WEB)))?;
        for row in std::iter::once(&issue).chain(&comments) {
            candidates.extend(captures(&link, &row["body"])?);
        }
        let reference = Regex::new(&format!(
            r"(?:^|[^\w/])(?:#{number}(?:\D|$)|{}/issues/{number}\b)",
            regex::escape(WEB)
        ))?;
        let mut open = BTreeSet::new();
        for pr in api.pages(&format!("{API}/pulls?state=open"))? {
            if reference.is_match(pr["body"].as_str().unwrap_or_default()) {
                open.insert(id(&pr["number"])?);
            }
        }
        output["pr_discovery"] = json!(
            "Open PR references plus selected comment/body links. Other history may be missing."
        );
        // An open PR that cites the issue bears on ownership, so it is read
        // before a plain link. Within each group the newest number wins.
        let mut ordered: Vec<u64> = candidates.difference(&open).copied().collect();
        ordered.extend(&open);
        if ordered.len() > PR_READS {
            skipped = ordered.drain(..ordered.len() - PR_READS).collect();
            skipped.sort_unstable();
            let notice = format!(
                "Incomplete. Read {PR_READS} of {} discovered PRs: open PRs that cite this issue first, then the newest links. Read the rest with --pr NUMBER before relying on ownership.",
                PR_READS + skipped.len()
            );
            eprintln!("{notice}");
            output["pr_discovery"] = json!(notice);
            unknown(
                &mut output,
                "pull_requests",
                &format!(
                    "{} discovered PRs were not read. Claims and open work can be missing.",
                    skipped.len()
                ),
            );
            output["pull_requests_not_read"] = json!(skipped);
        }
        candidates = ordered.into_iter().collect();
    } else {
        output["pr_discovery"] = json!("Explicitly selected PRs only.");
    }
    ensure!(
        !candidates.contains(&0) && !skipped.contains(&0),
        "Expected positive PR numbers"
    );
    output["pull_requests"] = Value::Array(
        candidates
            .into_iter()
            .map(|n| pr_context(api, n, args.defer_closed_ci))
            .collect::<Result<_>>()?,
    );
    Ok(output)
}
