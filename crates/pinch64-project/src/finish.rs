// SPDX-License-Identifier: GPL-3.0-or-later

//! A disposition belongs to one issue body and reopening episode. Preview by
//! default. The evidence comment precedes closure, and each boundary is read
//! back independently so retrying cannot silently target a new episode.

use crate::api::Api;
use crate::delivery::{public_link, verify};
use crate::model::{
    DISPOSITION, comment_id, fields, history, id, issue, issue_path, key, list, record,
    record_body, sha, text, wire,
};
use crate::source::{Saved, Source, VisibilityLag};
use anyhow::{Context, Result, bail, ensure};
use clap::Args;
use pinch64_ci::WEB;
use serde_json::{Value, json};
use std::fmt::Write;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Args)]
pub struct Options {
    #[arg(required_unless_present = "example")]
    pub issue: Option<u64>,
    #[arg(long, required_unless_present = "example")]
    pub receipt_file: Option<PathBuf>,
    /// Record the disposition and close this issue after verifying all evidence.
    #[arg(long)]
    pub apply: bool,
    /// Closure acknowledgement budget in seconds.
    #[arg(long,default_value_t=90,value_parser=clap::value_parser!(u64).range(..=300))]
    pub wait: u64,
    /// Print the ephemeral JSON input shape.
    #[arg(long,conflicts_with_all=["issue","receipt_file","apply"])]
    pub example: bool,
}

pub fn example() -> Value {
    json!({
        "schema":1,"issue":123,"operation":"session-123-finish","session":"distinct-session",
        "body_sha256":"from context","reopened_event_id":null,"kind":"implementation","outcome":"completed",
        "acceptance_confirmed":true,"summary":"Describe the observed outcome and any limits.",
        "criteria":[{"criterion":"The behavior required by the issue","result":"satisfied",
            "evidence":[format!("{WEB}/pull/456")],"explanation":"What was actually observed."}],
        "pull_requests":[{"number":456,"head":"full reviewed head SHA","merge":"confirmed squash SHA",
            "pr_ci_run":123456,"review_url":format!("{WEB}/pull/456#issuecomment-123"),"review_confirmed":true}],
        "main_sha":"optional main SHA that already passed CI, or null. Do not wait for one.",
    })
}

const IDENTITY: &[&str] = &[
    "issue",
    "operation",
    "session",
    "body_sha256",
    "reopened_event_id",
    "kind",
    "outcome",
];

fn validate(packet: &Value, n: u64) -> Result<()> {
    ensure!(
        n > 0
            && packet["schema"] == 1
            && packet["issue"] == n
            && key(text(&packet["operation"])?)
            && key(text(&packet["session"])?)
            && packet["body_sha256"].as_str().is_some_and(|s| s.len() == 64
                && s.bytes()
                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)))
            && packet
                .get("reopened_event_id")
                .is_some_and(|v| v.is_null() || id(v).is_ok())
            && matches!(
                packet["outcome"].as_str(),
                Some("completed" | "not_planned" | "duplicate")
            )
            && matches!(
                packet["kind"].as_str(),
                Some("implementation" | "investigation" | "planning")
            )
            && text(&packet["summary"]).is_ok(),
        "Incomplete disposition. See finish --example."
    );
    let complete = packet["outcome"] == "completed";
    ensure!(
        !complete || packet["acceptance_confirmed"] == true,
        "Explicitly assess current acceptance before completion"
    );
    let criteria = list(&packet["criteria"])?;
    ensure!(
        !criteria.is_empty(),
        "A disposition must name its applicable criteria"
    );
    for criterion in criteria {
        text(&criterion["criterion"])?;
        text(&criterion["explanation"])?;
        ensure!(
            matches!(
                criterion["result"].as_str(),
                Some("satisfied" | "not_applicable" | "unmet")
            ),
            "Each criterion needs an explicit result and explanation"
        );
        ensure!(
            !complete || criterion["result"] != "unmet",
            "Unmet acceptance cannot close as completed"
        );
        let links = list(&criterion["evidence"])?;
        ensure!(
            !links.is_empty(),
            "Each criterion needs evidence or its disposition link"
        );
        for link in links {
            public_link(link)?;
        }
    }
    if packet["outcome"] == "duplicate" {
        ensure!(
            id(&packet["duplicate_of"])? != n,
            "Duplicate closure needs another accessible issue number"
        );
    }
    Ok(())
}

fn current(source: &Source, packet: &Value) -> bool {
    packet["body_sha256"] == sha(source.issue["body"].as_str().unwrap_or_default())
        && packet["reopened_event_id"] == json!(source.reopened())
}

fn recorded(api: &mut dyn Api, n: u64, packet: &Value, packet_hash: &str) -> Result<Option<Value>> {
    let mut matching = None;
    for comment in api.pages(&format!("{}/comments", issue_path(n)))? {
        if !matches!(
            comment["author_association"].as_str(),
            Some("OWNER" | "MEMBER" | "COLLABORATOR")
        ) {
            continue;
        }
        let Some(data) = record(&comment, DISPOSITION)? else {
            continue;
        };
        ensure!(
            data["issue"] == n,
            "Disposition identity differs from its containing issue"
        );
        comment_id(&comment, n)?;
        if data["operation"] == packet["operation"] {
            ensure!(
                data["packet_sha256"] == packet_hash
                    && IDENTITY.iter().all(|&key| data.get(key) == packet.get(key))
                    && matching.replace(comment).is_none(),
                "Conflicting or duplicate completion records. Reconcile before retrying."
            );
        } else {
            ensure!(
                data["reopened_event_id"] != packet["reopened_event_id"],
                "Another disposition exists for this issue episode. Inspect it."
            );
        }
    }
    Ok(matching)
}

fn projection(api: &mut dyn Api, n: u64, packet: &Value, wait: u64) -> Result<Value> {
    let end = Instant::now() + Duration::from_secs(wait);
    let mut receipt = None;
    loop {
        receipt = Saved::observe(api, n, receipt.as_ref())?;
        match Source::read(api, n) {
            Err(error) if error.is::<VisibilityLag>() => {}
            Err(error) => return Err(error),
            Ok(source) => {
                ensure!(
                    current(&source, packet),
                    "Issue scope or reopening changed while confirming closure"
                );
                ensure!(
                    source.closed() && source.issue["state_reason"] == packet["outcome"],
                    "Issue state changed while confirming Project closure"
                );
                if let Some(saved) = &receipt {
                    let data = &saved.receipt;
                    source.verify(data)?;
                    let closed = source.lifecycle().context("Missing close event")?;
                    let covered = source.through(data.acknowledged_through)?
                        >= source.through(Some(closed.id))?;
                    if data.state == "applied"
                        && covered
                        && data.issue_state == "closed"
                        && data.requested_status == "Done"
                    {
                        let archive = data
                            .expected_item
                            .as_ref()
                            .is_some_and(|item| item.archived);
                        ensure!(
                            archive || data.observed_status.as_deref() == Some("Done"),
                            "Closure has an unexpected Project result"
                        );
                        return Ok(
                            json!({"confirmed":true,"receipt_comment_id":saved.comment_id,
                            "observed_status":data.observed_status,"preserved_archive":archive,"recorded_at":data.recorded_at}),
                        );
                    }
                }
            }
        }
        let remaining = end.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(
                json!({"confirmed":false,"next":"Inspect the closure workflow. Rerun this finish without duplicating evidence."}),
            );
        }
        api.wait(remaining.min(Duration::from_secs(10)));
    }
}

fn render(packet: &Value, hash: &str, delivery: &Value) -> Result<String> {
    let mut meta = fields(packet, IDENTITY);
    meta["schema"] = json!(1);
    meta["packet_sha256"] = json!(hash);
    let mut body = format!(
        "## Disposition for {}\n\n{}\n\n### Acceptance and evidence\n\n",
        text(&packet["outcome"])?,
        text(&packet["summary"])?
    );
    for criterion in list(&packet["criteria"])? {
        let links = list(&criterion["evidence"])?
            .iter()
            .map(public_link)
            .collect::<Result<Vec<_>>>()?
            .join(" ");
        writeln!(
            body,
            "- **{} — {}.** {} {links}",
            text(&criterion["criterion"])?,
            text(&criterion["result"])?,
            text(&criterion["explanation"])?
        )?;
    }
    write!(
        body,
        "\n### Delivery evidence\n\n{}\n\nClaim {} released for this completed scope.\nParent and milestone acceptance remain separate.",
        serde_json::to_string_pretty(delivery)?,
        text(&packet["session"])?
    )?;
    Ok(record_body(DISPOSITION, meta, &body))
}

pub fn finish(api: &mut dyn Api, n: u64, packet: &Value, apply: bool, wait: u64) -> Result<Value> {
    validate(packet, n)?;
    let source = Source::read(api, n)?;
    ensure!(
        current(&source, packet),
        "Issue scope or reopening changed. Reassess and refresh the disposition."
    );
    let hash = sha(&wire(packet));
    let prior = recorded(api, n, packet, &hash)?;
    if source.closed() {
        if let Some(comment) = prior
            && source.issue["state_reason"] == packet["outcome"]
        {
            return Ok(
                json!({"result":"already_closed","disposition":comment["html_url"],
                "projection":projection(api,n,packet,wait)?}),
            );
        }
        bail!("Issue was closed outside this finish operation. Inspect its disposition.");
    }
    let delivery = verify(api, packet)?;
    let mut close = json!({"state":"closed","state_reason":packet["outcome"]});
    if packet["outcome"] == "duplicate" {
        let target = issue(api, id(&packet["duplicate_of"])?)?;
        close["duplicate_issue_id"] = json!(id(&target["id"])?);
    }
    let body = render(packet, &hash, &delivery)?;
    if !apply {
        return Ok(json!({"result":"preview","close":close,"comment":body,
            "next":"Assess the criteria and rerun this same input with --apply."}));
    }
    let fresh = Source::read(api, n)?;
    ensure!(
        !fresh.closed() && current(&fresh, packet),
        "Issue changed before disposition. No closure attempted."
    );
    let path = issue_path(n);
    let comment = if let Some(old) = prior {
        old
    } else {
        api.write(
            "POST",
            &format!("{path}/comments"),
            Some(&json!({"body":body})),
        )?
    };
    let observed = recorded(api, n, packet, &hash)?.context("Disposition write unconfirmed")?;
    let live = Source::read(api, n)?;
    ensure!(
        observed["id"] == comment["id"] && !live.closed() && current(&live, packet),
        "Disposition conflicts or scope changed. Issue left open."
    );
    api.write("PATCH", &path, Some(&close))?;
    // Closure can become visible before its event. Reject a reopening at
    // once, then allow projection to wait for the missing close event.
    let closed = issue(api, n)?;
    let events = history(api, n)?;
    let reopened = events
        .iter()
        .rev()
        .find(|e| e["event"] == "reopened")
        .map(|e| id(&e["id"]))
        .transpose()?;
    ensure!(
        closed["state"] == "closed"
            && closed["state_reason"] == packet["outcome"]
            && sha(closed["body"].as_str().unwrap_or_default()) == packet["body_sha256"]
            && json!(reopened) == packet["reopened_event_id"],
        "Closure unconfirmed. Inspect the issue before retrying."
    );
    Ok(
        json!({"result":"closed","disposition":comment["html_url"],"reason":packet["outcome"],
        "projection":projection(api,n,packet,wait)?}),
    )
}

pub fn run(api: &mut dyn Api, args: &Options) -> Result<Value> {
    let path = args
        .receipt_file
        .as_deref()
        .context("Missing --receipt-file")?;
    let packet = serde_json::from_slice(&fs::read(path).context("Could not read finish input")?)?;
    finish(
        api,
        args.issue.context("Missing issue")?,
        &packet,
        args.apply,
        args.wait,
    )
}
