// SPDX-License-Identifier: GPL-3.0-or-later

//! Bounded, read-only reconciliation. Search discovers a sample, never a
//! certificate of completeness. Read each issue freshly before reporting it.

use crate::api::Api;
use crate::context::recent;
use crate::model::{
    API, CHECKPOINT, DISPOSITION, id, issue, list, now, quote, record, text, timestamp,
};
use crate::snapshot;
use crate::source::{Saved, Source};
use anyhow::{Context, Result, ensure};
use clap::Args;
use pinch64_ci::REPO;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::time::Instant;
use time::format_description::well_known::Rfc3339;

#[derive(Args)]
pub struct Options {
    #[arg(long, default_value_t = 200)]
    pub limit: usize,
    /// Read budget in seconds. The default fits the hosted job's five minutes.
    #[arg(long, default_value_t = 180, value_parser = clap::value_parser!(u64).range(1..))]
    pub timeout: u64,
    #[arg(long)]
    pub summary: bool,
}

#[derive(Serialize)]
struct Discovery {
    query: String,
    numbers: Vec<u64>,
    total_count: Option<u64>,
    complete: bool,
    limits: BTreeSet<String>,
}

fn search(api: &mut dyn Api, qualifier: &str, limit: usize, cutoff: &str) -> Result<Discovery> {
    let query = format!("repo:{REPO} is:issue {qualifier} created:<={cutoff}");
    let mut result = Discovery {
        query,
        numbers: vec![],
        total_count: None,
        complete: false,
        limits: BTreeSet::new(),
    };
    let size = limit.min(100);
    for page in 1..=limit.div_ceil(size) {
        let path = format!(
            "search/issues?q={}&sort=created&order=desc&per_page={size}&page={page}",
            quote(&result.query)
        );
        let data = match api.get(&path) {
            Ok(data) => data,
            Err(error) => {
                result
                    .limits
                    .insert(format!("Search page {page} unavailable. {error}"));
                break;
            }
        };
        let total = data["total_count"]
            .as_u64()
            .context("Incomplete issue search response")?;
        let rows = list(&data["items"])?;
        if *result.total_count.get_or_insert(total) != total {
            result
                .limits
                .insert("Search membership changed during pagination".into());
        }
        if data["incomplete_results"] != false {
            result
                .limits
                .insert("GitHub reported incomplete search results".into());
        }
        let expected = (size as u64).min(total.saturating_sub(((page - 1) * size) as u64));
        if rows.len() as u64 != expected {
            result
                .limits
                .insert("Search page did not match its reported count".into());
        }
        for row in rows {
            let number = id(&row["number"])?;
            ensure!(
                row.get("pull_request").is_none()
                    && row["repository_url"] == format!("https://api.github.com/{API}"),
                "Search returned an unexpected issue identity"
            );
            if result.numbers.contains(&number) {
                result
                    .limits
                    .insert("Search repeated an issue during pagination".into());
            } else if result.numbers.len() < limit {
                result.numbers.push(number);
            }
        }
        if (page * size) as u64 >= total || rows.is_empty() {
            break;
        }
    }
    if result
        .total_count
        .is_some_and(|total| total > result.numbers.len() as u64)
    {
        result
            .limits
            .insert("Search discovery is bounded. Additional issues were omitted.".into());
    }
    result.complete = result.limits.is_empty();
    Ok(result)
}

#[derive(Serialize)]
struct Report {
    observed_at: String,
    mode: &'static str,
    findings: Vec<Value>,
    unknown: Vec<Value>,
    discovery: Vec<Discovery>,
    checked_issues: u64,
    changes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    snapshot_read_started_at: Option<String>,
    coverage: &'static str,
    limits: &'static str,
}

impl Report {
    fn inspect(
        &mut self,
        api: &mut dyn Api,
        issue: &Value,
        snapshot: Option<&Value>,
    ) -> Result<()> {
        let n = id(&issue["number"])?;
        if let Some(snapshot) = snapshot {
            let card = &snapshot["issues"][n.to_string()];
            if card.is_object() && (issue["state"] == "closed") != (card["status"] == "Done") {
                self.findings
                    .push(json!({"issue":n,"kind":"closure_projection",
                    "snapshot_status":card["status"],"state":issue["state"],
                    "action":"Inspect freshness and repair only confirmed state."}));
            }
        }
        let (comments, omitted) = recent(api, issue, 20)?;
        let mut claims = BTreeMap::new();
        let mut released = HashSet::new();
        let mut receipt = None;
        for comment in &comments {
            if let Some(claim) = record(comment, CHECKPOINT)?
                && claim["issue"] == n
            {
                let name = text(&claim["session"])?.to_owned();
                ensure!(
                    claims.insert(name, claim).is_none(),
                    "Multiple claims for the same session"
                );
            }
            if let Some(done) = record(comment, DISPOSITION)?
                && done["issue"] == n
                && matches!(
                    comment["author_association"].as_str(),
                    Some("OWNER" | "MEMBER" | "COLLABORATOR")
                )
            {
                released.insert(text(&done["session"])?.to_owned());
            }
            if let Some(saved) = Saved::parse(comment, n)? {
                ensure!(
                    receipt.replace(saved).is_none(),
                    "Multiple bot-owned Project status receipts"
                );
            }
        }
        for (session, claim) in claims {
            if !released.contains(&session)
                && text(&claim["state"])? != "released"
                && !claim["next_check"].is_null()
                && timestamp(&claim["next_check"])? < timestamp(&json!(self.observed_at))?
            {
                self.findings.push(json!({"issue":n,"kind":"overdue_checkpoint","session":session,
                    "action":"Check activity and coordinate. An overdue claim does not authorize takeover."}));
            }
        }
        if list(&issue["labels"])?.iter().any(|x| {
            x["name"]
                .as_str()
                .or(x.as_str())
                .is_some_and(|name| name.starts_with("status:"))
        }) {
            let source = Source::checked(api, issue, receipt.as_ref())?;
            if let Some(request) = source.requested()
                && !receipt.is_some_and(|s| {
                    s.receipt.state == "applied" && s.receipt.event_id == Some(request.id)
                })
            {
                self.findings.push(
                    json!({"issue":n,"kind":"request_unconfirmed","event_id":request.id,
                    "action":"Read the exact acknowledgement. Do not replay a retained label."}),
                );
            }
            if let Some(snapshot) = snapshot
                && snapshot::observation(snapshot, &source)?["predates_known_change"] == true
            {
                self.findings
                    .push(json!({"issue":n,"kind":"snapshot_predates_request"}));
            }
        }
        if issue["state"] == "closed" && issue["state_reason"] == "completed" && released.is_empty()
        {
            self.unknown.push(json!({"issue":n,"field":"acceptance","reason":"No disposition in selected comments. Inspect legacy evidence."}));
        }
        if omitted > 0 {
            self.unknown.push(json!({"issue":n,"field":"older_claims","reason":format!("{omitted} older comments omitted.")}));
        }
        Ok(())
    }
}

/// The issue limit, the 20 newest comments and the deadline bound one run.
/// The weekly job has no reader to rerun it and changes nothing, so whatever
/// a bound leaves out is reported as unknown with partial coverage, never
/// as a failure and never as consistency.
pub fn inspect(api: &mut dyn Api, limit: usize, deadline: Instant) -> Result<Value> {
    ensure!(
        (1..=1000).contains(&limit),
        "Audit limit must be between 1 and 1000"
    );
    let mut output = Report {
        observed_at: now(),
        mode: "report-only",
        findings: vec![],
        unknown: vec![],
        discovery: vec![],
        checked_issues: 0,
        changes: 0,
        snapshot_read_started_at: None,
        coverage: "selected observations read",
        limits: "Search covers open issues and closed issues updated in the last seven days. The index can lag. Fresh reads and recent structured records do not certify legacy claims, review quality, semantic acceptance or direct board edits. No parent, claim, issue, label or Project changed.",
    };
    let snapshot = match snapshot::read(api) {
        Ok(data) => {
            output.snapshot_read_started_at = Some(text(&data["read_started_at"])?.to_owned());
            Some(data)
        }
        Err(error) => {
            output
                .unknown
                .push(json!({"field":"snapshot","reason":error.to_string()}));
            None
        }
    };
    let cutoff = output.observed_at.replace("+00:00", "Z");
    let since = (timestamp(&json!(cutoff))? - time::Duration::days(7)).format(&Rfc3339)?;
    let mut numbers = Vec::new();
    let mut seen = HashSet::new();
    for query in ["is:open", &format!("is:closed updated:>={since}")] {
        match search(api, query, limit, &cutoff) {
            Ok(found) => {
                numbers.extend(found.numbers.iter().copied().filter(|n| seen.insert(*n)));
                if !found.complete {
                    output
                        .unknown
                        .push(json!({"field":query,"reason":found.limits}));
                }
                output.discovery.push(found);
            }
            Err(error) => output
                .unknown
                .push(json!({"field":query,"reason":error.to_string()})),
        }
    }
    if numbers.len() > limit {
        output.unknown.push(json!({"field":"issues","reason":"Combined issue limit reached","not_read":numbers.split_off(limit)}));
    }
    for (offset, &n) in numbers.iter().enumerate() {
        if Instant::now() >= deadline {
            output.unknown.push(json!({"field":"issues","reason":"Audit time budget reached","not_read":&numbers[offset..]}));
            break;
        }
        let item = match issue(api, n) {
            Ok(item) => item,
            Err(error) => {
                output
                    .unknown
                    .push(json!({"issue":n,"field":"issue","reason":error.to_string()}));
                continue;
            }
        };
        output.checked_issues += 1;
        if let Err(error) = output.inspect(api, &item, snapshot.as_ref()) {
            output
                .unknown
                .push(json!({"issue":n,"field":"work_records","reason":error.to_string()}));
        }
    }
    if !output.unknown.is_empty() {
        output.coverage = "partial";
    }
    Ok(serde_json::to_value(output)?)
}
