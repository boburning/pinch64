// SPDX-License-Identifier: GPL-3.0-or-later

//! Explicit, cooperative issue updates. An ambiguous attempt is an
//! observation to reconcile, never permission to issue another mutation.

use crate::api::Api;
use crate::model::{
    API, CHECKPOINT, comment_id, comment_view, id, issue, issue_path, key, quote, record,
    record_body, same_body, sha, text, timestamp,
};
use crate::source::{Saved, Source, phase};
use anyhow::{Context, Result, ensure};
use clap::Args;
use pinch64_ci::WEB;
use serde_json::{Value, json};
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Args)]
pub struct Checkpoint {
    pub issue: u64,
    #[arg(long)]
    pub session: String,
    #[arg(long)]
    pub body_file: PathBuf,
    #[arg(long,default_value="active",value_parser=["active","paused","released"])]
    pub state: String,
    #[arg(long)]
    pub next_check: Option<String>,
    #[arg(long, requires = "expected_comment_sha")]
    pub comment_id: Option<u64>,
    #[arg(long, requires = "comment_id")]
    pub expected_comment_sha: Option<String>,
}

#[derive(Args)]
pub struct RequestStatus {
    pub issue: u64,
    #[arg(value_parser=["ready","in-progress","review","verification"])]
    pub phase: String,
    #[arg(long,default_value_t=90,value_parser=clap::value_parser!(u64).range(..=300))]
    pub wait: u64,
}

fn matching(api: &mut dyn Api, n: u64, session: &str) -> Result<Option<Value>> {
    let mut found = None;
    for comment in api.pages(&format!("{}/comments", issue_path(n)))? {
        if let Some(data) = record(&comment, CHECKPOINT)?
            && data["session"] == session
        {
            ensure!(
                data["issue"] == n,
                "Checkpoint identity differs from its containing issue"
            );
            comment_id(&comment, n)?;
            ensure!(
                found.replace(comment).is_none(),
                "Multiple checkpoints identify this session. Inspect before retrying."
            );
        }
    }
    Ok(found)
}

pub fn checkpoint(api: &mut dyn Api, args: &Checkpoint) -> Result<Value> {
    let n = args.issue;
    // Existing v1 checkpoints were posted in universal-newline text
    // mode. Normalize the local input only, never the stored edit guard.
    let body = fs::read_to_string(&args.body_file)
        .context("Could not read checkpoint body")?
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    ensure!(
        key(&args.session) && !body.trim().is_empty(),
        "Supply a distinct session and meaningful checkpoint"
    );
    ensure!(
        args.state != "paused" || args.next_check.is_some(),
        "A paused claim needs an explicit next check"
    );
    if let Some(next) = &args.next_check {
        timestamp(&json!(next))?;
    }
    let issue = issue(api, n)?;
    ensure!(
        issue["state"] == "open" || args.state == "released",
        "Cannot reserve work on a closed issue"
    );
    let data = json!({"schema":1,"issue":n,"session":args.session,"state":args.state,"next_check":args.next_check});
    let rendered = record_body(CHECKPOINT, data, &body);
    let existing = matching(api, n, &args.session)?;
    let payload = json!({"body":rendered});
    let updated = if let Some(comment) = args.comment_id {
        ensure!(
            existing.as_ref().is_some_and(|row| row["id"] == comment),
            "Checkpoint identity changed. Reread before editing."
        );
        let path = format!("{API}/issues/comments/{comment}");
        let previous = api.get(&path)?;
        let old = record(&previous, CHECKPOINT)?.context("Checkpoint marker disappeared")?;
        ensure!(
            comment_id(&previous, n)? == comment
                && old["session"] == args.session
                && old["issue"] == n
                && args.expected_comment_sha.as_deref() == Some(&sha(text(&previous["body"])?)),
            "Checkpoint changed or belongs to another claim. Reread before editing."
        );
        if same_body(&previous["body"], &rendered) {
            return Ok(json!({"result":"unchanged","comment":comment_view(&previous)}));
        }
        api.write("PATCH", &path, Some(&payload))?
    } else if let Some(existing) = existing {
        ensure!(
            same_body(&existing["body"], &rendered),
            "This session already has a checkpoint. Use its ID and expected body for an edit."
        );
        return Ok(json!({"result":"unchanged","comment":comment_view(&existing)}));
    } else {
        api.write(
            "POST",
            &format!("{}/comments", issue_path(n)),
            Some(&payload),
        )?
    };
    let changed = id(&updated["id"])?;
    let observed = api.get(&format!("{API}/issues/comments/{changed}"))?;
    let matching = matching(api, n, &args.session)?.context("Checkpoint write is unconfirmed")?;
    ensure!(
        comment_id(&observed, n)? == changed
            && same_body(&observed["body"], &rendered)
            && matching["id"] == changed
            && same_body(&matching["body"], &rendered),
        "Checkpoint write is unconfirmed. Inspect concurrent edits."
    );
    Ok(
        json!({"result":"recorded","comment":comment_view(&observed),
        "ownership":"Cooperative claim. Inspect overlapping scope before implementing."}),
    )
}

fn pending(api: &mut dyn Api, issue: &Value, saved: &Saved) -> Value {
    let receipt = &saved.receipt;
    let mut action = if Source::checked(api, issue, Some(saved))
        .and_then(|source| source.original(receipt))
        .is_err()
    {
        String::from(
            "The source changed or is incomplete. Inspect the issue and card before any repair.",
        )
    } else {
        String::from("Inspect the original run, issue and card. A mismatch needs guarded recovery.")
    };
    if issue["state"] == "closed" {
        action.insert_str(0, "The issue is closed. ");
    }
    if receipt.event == "repair" {
        action.push_str(" Do not replay the manual repair.");
    }
    action.push_str(" Do not re-label the issue.");
    json!({"result":"unconfirmed","event_id":receipt.event_id,"receipt":saved.view(),"next":action})
}

fn identity(saved: &Saved) -> (Option<u64>, Option<u64>, String) {
    let receipt = &saved.receipt;
    (
        receipt.event_id,
        receipt.acknowledged_through,
        receipt.state.clone(),
    )
}

pub fn request_status(api: &mut dyn Api, args: &RequestStatus) -> Result<Value> {
    let n = args.issue;
    let item = issue(api, n)?;
    let mut saved = Saved::read(api, n)?;
    if let Some(old) = &saved
        && old.receipt.state == "pending"
    {
        return Ok(pending(api, &item, old));
    }
    ensure!(
        item["state"] == "open",
        "Status requests require an open issue"
    );
    let label = format!("status:{}", args.phase);
    let requested = phase(&label).context("Unsupported phase")?;
    let before = Source::checked(api, &item, saved.as_ref())?;
    let labels = format!("{}/labels", issue_path(n));
    if before.active.contains_key(&label) {
        api.write("DELETE", &format!("{labels}/{}", quote(&label)), None)?;
        // A retained label needs a fresh event. Do not post it if anything
        // besides this removal is visible in the new source or receipt.
        let current = issue(api, n)?;
        let observed = Saved::read(api, n)?;
        if let Some(old) = &observed
            && old.receipt.state == "pending"
        {
            return Ok(pending(api, &current, old));
        }
        let after = Source::checked(api, &current, observed.as_ref())?;
        let mut expected = before.active.clone();
        expected.remove(&label);
        ensure!(
            observed == saved
                && after.extends(&before)
                && after.events.len() == before.events.len() + 1
                && after.active == expected,
            "Status request changed during label removal. Inspect before retrying."
        );
    }
    api.write("POST", &labels, Some(&json!({"labels":[label]})))?;
    let current = Source::read(api, n)?;
    let fresh = current
        .requested()
        .context("No fresh request was observed")?;
    ensure!(
        !current.closed()
            && fresh.label.as_ref() == Some(&label)
            && !before.events.iter().any(|e| e.id == fresh.id),
        "No unique fresh request observed. Inspect overlapping requests."
    );
    let request_id = fresh.id;
    let end = Instant::now() + Duration::from_secs(args.wait);
    loop {
        let previous = saved.as_ref().map(identity);
        saved = Saved::observe(api, n, saved.as_ref())?;
        if let Some(observed) = &saved {
            let receipt = &observed.receipt;
            if receipt.state == "applied" && receipt.event_id == Some(request_id) {
                ensure!(
                    receipt.label.as_ref() == Some(&label)
                        && receipt.observed_status.as_deref() == Some(requested)
                        && receipt.requested_status == requested
                        && receipt.issue_state == "open",
                    "Request acknowledgement contradicts the requested phase"
                );
                let live = Source::read(api, n)?;
                live.verify(receipt)?;
                ensure!(
                    !live.closed() && live.requested().is_some_and(|e| e.id == request_id),
                    "Request was superseded after acknowledgement"
                );
                return Ok(
                    json!({"result":"acknowledged","event_id":request_id,"receipt":observed.view(),
                    "limits":"Confirmed at receipt time. Later board changes remain possible."}),
                );
            }
            if receipt.event_id != Some(request_id) && Some(identity(observed)) != previous {
                let live = Source::read(api, n)?;
                ensure!(
                    !live.closed() && live.requested().is_some_and(|e| e.id == request_id),
                    "A newer operation superseded this request"
                );
            }
        }
        let remaining = end.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            if let Some(observed) = saved
                && observed.receipt.state == "pending"
                && observed.receipt.event_id == Some(request_id)
            {
                return Ok(
                    json!({"result":"unconfirmed","event_id":request_id,"receipt":observed.view(),
                    "next":"Inspect the original run, issue and card. Do not re-label the issue."}),
                );
            }
            return Ok(json!({"result":"unconfirmed","event_id":request_id,
                "next":format!("Inspect {WEB}/actions/workflows/project-status.yml before retrying.")}));
        }
        api.wait(remaining.min(Duration::from_secs(10)));
    }
}
