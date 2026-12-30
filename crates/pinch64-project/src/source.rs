// SPDX-License-Identifier: GPL-3.0-or-later

//! Only issue events identify requests. A retained label or an old receipt
//! alone cannot establish an intention to change a live Project card.

use crate::api::Api;
use crate::model::{API, history, id, issue, issue_path, list, text, timestamp};
use anyhow::{Context, Result, ensure};
use pinch64_ci::REPO;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt;

const MARKER: &str = "<!-- pinch64:project-status-receipt:v1 -->";

pub fn phase(label: &str) -> Option<&'static str> {
    match label {
        "status:ready" => Some("Ready"),
        "status:in-progress" => Some("In progress"),
        "status:review" => Some("Review"),
        "status:verification" => Some("Verification"),
        _ => None,
    }
}

pub fn known_status(value: &str) -> bool {
    matches!(
        value,
        "Backlog" | "Ready" | "In progress" | "Review" | "Verification" | "Done"
    )
}

#[derive(Debug)]
pub struct VisibilityLag;
impl fmt::Display for VisibilityLag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Live issue state or status labels differ from complete event history. Refresh the observation.")
    }
}
impl std::error::Error for VisibilityLag {}

#[derive(Clone, Debug)]
pub struct Event {
    pub id: u64,
    pub kind: String,
    pub label: Option<String>,
    pub actor: Option<String>,
    pub created_at: String,
}

#[derive(Clone, Debug)]
pub struct Source {
    pub issue: Value,
    pub events: Vec<Event>,
    pub active: BTreeMap<String, usize>,
}

fn active_labels(events: &[Event]) -> BTreeMap<String, usize> {
    let mut active = BTreeMap::new();
    for (i, event) in events.iter().enumerate() {
        if let Some(name) = &event.label {
            if event.kind == "labeled" {
                active.insert(name.clone(), i);
            } else {
                active.remove(name);
            }
        }
    }
    active
}

impl Source {
    pub fn read(api: &mut dyn Api, number: u64) -> Result<Self> {
        let data = issue(api, number)?;
        Self::checked(api, &data, None)
    }

    pub fn checked(api: &mut dyn Api, data: &Value, saved: Option<&Saved>) -> Result<Self> {
        let number = id(&data["number"])?;
        let source = Self::validate(data, history(api, number)?)?;
        if let Some(saved) = saved {
            source.verify(&saved.receipt)?;
        }
        Ok(source)
    }

    pub fn validate(data: &Value, raw: Vec<Value>) -> Result<Self> {
        id(&data["number"])?;
        text(&data["node_id"])?;
        ensure!(
            data.get("pull_request").is_none()
                && matches!(data["state"].as_str(), Some("open" | "closed")),
            "Missing or invalid live issue state"
        );
        let mut labels = BTreeSet::new();
        for row in list(&data["labels"])? {
            let label = text(&row["name"])?;
            if label.starts_with("status:") {
                labels.insert(label);
            }
        }
        let mut events = Vec::new();
        let mut seen = HashSet::new();
        let mut previous = None;
        for row in raw {
            let kind = text(&row["event"])?;
            let label = match kind {
                "labeled" | "unlabeled" => {
                    let name = text(&row["label"]["name"])?;
                    if !name.starts_with("status:") {
                        continue;
                    }
                    Some(name.to_owned())
                }
                "reopened" | "closed" => None,
                _ => continue,
            };
            let event_id = id(&row["id"])?;
            ensure!(seen.insert(event_id), "Repeated issue event identity");
            let when = timestamp(&row["created_at"])?;
            ensure!(
                previous.is_none_or(|earlier| when >= earlier),
                "Issue history is not chronological"
            );
            previous = Some(when);
            events.push(Event {
                id: event_id,
                kind: kind.to_owned(),
                label,
                actor: row["actor"]["login"].as_str().map(str::to_owned),
                created_at: text(&row["created_at"])?.to_owned(),
            });
        }
        let active = active_labels(&events);
        ensure!(
            labels.into_iter().eq(active.keys().map(String::as_str)),
            VisibilityLag
        );
        let source = Self {
            issue: data.clone(),
            events,
            active,
        };
        ensure!(
            source.lifecycle().is_some_and(|e| e.kind == "closed") == source.closed(),
            VisibilityLag
        );
        Ok(source)
    }

    pub fn number(&self) -> u64 {
        self.issue["number"].as_u64().expect("validated issue")
    }
    pub fn closed(&self) -> bool {
        self.issue["state"] == "closed"
    }

    pub fn lifecycle(&self) -> Option<&Event> {
        self.events
            .iter()
            .rev()
            .find(|e| matches!(e.kind.as_str(), "closed" | "reopened"))
    }

    pub fn reopened(&self) -> Option<u64> {
        self.events
            .iter()
            .rev()
            .find(|e| e.kind == "reopened")
            .map(|e| e.id)
    }

    pub fn requested(&self) -> Option<&Event> {
        self.active.values().max().map(|&i| &self.events[i])
    }

    /// Acknowledged events form a prefix. An absent boundary covers no events.
    pub fn through(&self, boundary: Option<u64>) -> Result<usize> {
        let Some(event_id) = boundary else {
            return Ok(0);
        };
        self.events
            .iter()
            .position(|e| e.id == event_id)
            .map(|i| i + 1)
            .context("Receipt event missing from complete issue history")
    }

    pub fn verify(&self, receipt: &Receipt) -> Result<()> {
        let through = self.through(receipt.acknowledged_through)?;
        if let Some(event_id) = receipt.event_id {
            let index = self.through(Some(event_id))?;
            let event = &self.events[index - 1];
            ensure!(
                index <= through && event.kind == receipt.event && event.label == receipt.label,
                "The receipt contradicts its source event history"
            );
        }
        Ok(())
    }

    pub fn extends(&self, old: &Source) -> bool {
        ["node_id", "state", "state_reason"]
            .iter()
            .all(|key| self.issue[*key] == old.issue[*key])
            && self.events.len() >= old.events.len()
            && self
                .events
                .iter()
                .zip(&old.events)
                .all(|(a, b)| a.id == b.id && a.kind == b.kind && a.label == b.label)
    }

    pub fn refresh(&self, api: &mut dyn Api) -> Result<Source> {
        let fresh = Source::read(api, self.number())?;
        ensure!(
            fresh.extends(self) && fresh.events.len() == self.events.len(),
            "The issue changed during this run. No further writes were attempted."
        );
        Ok(fresh)
    }

    /// A pending record can be resumed after a prefix of its stale label
    /// removals. Never interpret later requests as part of this operation.
    pub fn original(&self, receipt: &Receipt) -> Result<Source> {
        self.verify(receipt)?;
        let through = self.through(receipt.acknowledged_through)?;
        let earlier = self.events[..through].to_vec();
        let active = active_labels(&earlier);
        let keep = receipt.keep();
        ensure!(
            self.issue["state"] == receipt.issue_state
                && self.events[through..].iter().all(|e| e.kind == "unlabeled"
                    && e.label
                        .as_deref()
                        .is_some_and(|s| active.contains_key(s) && Some(s) != keep)),
            "A pending request's source changed. Use guarded explicit repair."
        );
        Ok(Self {
            issue: self.issue.clone(),
            events: earlier,
            active,
        })
    }

    pub fn select(
        &self,
        previous: Option<&Saved>,
        trigger: &Value,
    ) -> Result<Option<(&Event, &'static str)>> {
        let through = self.through(previous.and_then(|s| s.receipt.acknowledged_through))?;
        let request = self.requested();
        if self.closed() {
            let closed = self.lifecycle().context("Missing close event")?;
            if let Some(latest) = request
                && self.through(Some(latest.id))? > through
            {
                if latest.label.as_deref().and_then(phase).is_none() {
                    // Closure removes even an unsupported request. Never
                    // acknowledge an unknown label as a valid request.
                    return Ok(Some((closed, "Done")));
                }
                if self.through(Some(latest.id))? > self.through(Some(closed.id))? {
                    return Ok(Some((latest, "Done")));
                }
            }
            return Ok((self.through(Some(closed.id))? > through).then_some((closed, "Done")));
        }
        ensure!(
            self.active.keys().all(|label| phase(label).is_some()),
            "Unknown status request label"
        );
        if let Some(request) = request
            && self.through(Some(request.id))? > through
        {
            if previous.is_none() {
                let actor = text(&trigger["sender"]["login"])?;
                let mut matched = self.events.iter().filter(|e| {
                    e.kind == "labeled"
                        && e.label.as_deref() == trigger["label"]["name"].as_str()
                        && trigger["issue"]["updated_at"] == e.created_at
                        && e.actor.as_deref() == Some(actor)
                });
                ensure!(
                    trigger["action"] == "labeled"
                        && matched.next().is_some_and(|e| e.id == request.id)
                        && matched.next().is_none(),
                    "A retained label lacks acknowledgement. Re-add the intended label or use explicit repair."
                );
            }
            return Ok(Some((
                request,
                phase(request.label.as_deref().unwrap()).unwrap(),
            )));
        }
        Ok(self
            .lifecycle()
            .filter(|e| e.kind == "reopened" && self.events[through..].iter().any(|v| v.id == e.id))
            .map(|event| (event, "Backlog")))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Item {
    pub id: String,
    pub archived: bool,
    pub status: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Receipt {
    pub schema: u8,
    pub repository: String,
    pub issue: u64,
    pub project_owner: String,
    pub project_number: u64,
    pub event_id: Option<u64>,
    pub event: String,
    pub label: Option<String>,
    pub acknowledged_through: Option<u64>,
    pub observed_status: Option<String>,
    pub run_url: String,
    pub recorded_at: String,
    pub state: String,
    pub requested_status: String,
    pub issue_state: String,
    pub expected_item: Option<Item>,
}

impl Receipt {
    pub fn keep(&self) -> Option<&str> {
        if self.issue_state == "open" {
            self.label.as_deref()
        } else {
            None
        }
    }

    fn validate(&self, number: u64) -> Result<()> {
        ensure!(
            self.schema == 1 && self.repository == REPO && self.issue == number && number != 0,
            "Project status receipt does not identify this issue"
        );
        ensure!(
            self.project_owner == "boburning" && self.project_number == 3,
            "Acknowledgement belongs to another Project"
        );
        ensure!(
            matches!(
                self.event.as_str(),
                "labeled" | "closed" | "reopened" | "repair"
            ) && matches!(self.state.as_str(), "pending" | "applied")
                && matches!(self.issue_state.as_str(), "open" | "closed"),
            "Invalid Project request processing state"
        );
        ensure!(
            known_status(&self.requested_status)
                && self.observed_status.as_deref().is_none_or(known_status),
            "Unknown Project Status in receipt"
        );
        if let Some(expected) = &self.expected_item {
            ensure!(
                !expected.id.is_empty() && expected.status.as_deref().is_none_or(known_status),
                "Invalid expected Project card"
            );
        }
        ensure!(
            self.event_id != Some(0)
                && self.acknowledged_through != Some(0)
                && (self.event == "repair" || self.event_id.is_some())
                && (self.event_id.is_none() || self.acknowledged_through.is_some()),
            "Invalid acknowledged event identity"
        );
        ensure!(
            if self.event == "labeled" {
                self.label.as_deref().and_then(phase).is_some()
            } else {
                self.label.is_none()
            },
            "Invalid acknowledged label"
        );
        timestamp(&json!(self.recorded_at))?;
        Ok(())
    }

    pub fn body(&self) -> Result<String> {
        Ok(format!(
            "{MARKER}\n\nRequest processing record. The live Project owns Status.\n\n```json\n{}\n```\n",
            serde_json::to_string_pretty(self)?
        ))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Saved {
    pub receipt: Receipt,
    pub comment_id: u64,
    body: String,
}

impl Saved {
    pub fn parse(comment: &Value, number: u64) -> Result<Option<Saved>> {
        let body = comment["body"]
            .as_str()
            .context("Incomplete issue comment body")?;
        if !body.contains(MARKER) {
            return Ok(None);
        }
        let user = &comment["user"];
        if text(&user["login"])? != "github-actions[bot]" || text(&user["type"])? != "Bot" {
            return Ok(None);
        }
        ensure!(
            body.starts_with(&format!("{MARKER}\n")) && body.matches(MARKER).count() == 1,
            "Ambiguous Project status receipt marker"
        );
        let fenced = Regex::new(r"(?ms)^```json\n(.*?)\n```\s*$")?;
        let mut blocks = fenced.captures_iter(body);
        let data: Value =
            serde_json::from_str(&blocks.next().context("Malformed Project status receipt")?[1])
                .context("Unreadable Project status receipt")?;
        ensure!(
            blocks.next().is_none()
                && [
                    "event_id",
                    "label",
                    "acknowledged_through",
                    "observed_status",
                    "expected_item"
                ]
                .iter()
                .all(|&key| data.get(key).is_some()),
            "Incomplete or ambiguous Project status receipt"
        );
        let receipt: Receipt =
            serde_json::from_value(data).context("Invalid Project status receipt")?;
        receipt.validate(number)?;
        Ok(Some(Self {
            receipt,
            comment_id: id(&comment["id"])?,
            body: body.to_owned(),
        }))
    }

    pub fn read(api: &mut dyn Api, number: u64) -> Result<Option<Saved>> {
        let mut saved = None;
        for comment in api.pages(&format!("{}/comments", issue_path(number)))? {
            if let Some(record) = Self::parse(&comment, number)? {
                ensure!(
                    saved.is_none(),
                    "Multiple bot-owned Project status receipts. Resolve before retrying."
                );
                saved = Some(record);
            }
        }
        Ok(saved)
    }

    pub fn observe(
        api: &mut dyn Api,
        number: u64,
        previous: Option<&Saved>,
    ) -> Result<Option<Saved>> {
        if let Some(old) = previous {
            let comment = api.get(&format!("{API}/issues/comments/{}", old.comment_id))?;
            let fresh = Self::parse(&comment, number)?
                .context("Acknowledgement disappeared or changed ownership")?;
            ensure!(
                fresh.comment_id == old.comment_id,
                "Acknowledgement changed identity"
            );
            Ok(Some(fresh))
        } else {
            Self::read(api, number)
        }
    }

    pub fn store(api: &mut dyn Api, receipt: &Receipt, previous: Option<&Saved>) -> Result<Saved> {
        let number = receipt.issue;
        receipt.validate(number)?;
        ensure!(
            Self::read(api, number)?.as_ref() == previous,
            "The request receipt changed during this run"
        );
        let body = json!({"body":receipt.body()?});
        let comment = if let Some(old) = previous {
            api.write(
                "PATCH",
                &format!("{API}/issues/comments/{}", old.comment_id),
                Some(&body),
            )?
        } else {
            api.write(
                "POST",
                &format!("{}/comments", issue_path(number)),
                Some(&body),
            )?
        };
        let saved = Self::parse(&comment, number)?
            .context("Receipt not confirmed as the GitHub Actions bot")?;
        ensure!(
            saved.receipt == *receipt && previous.is_none_or(|s| s.comment_id == saved.comment_id),
            "Receipt write not confirmed. Inspect before retrying."
        );
        Ok(saved)
    }

    pub fn view(&self) -> Value {
        let mut view = json!(self.receipt);
        view["comment_id"] = json!(self.comment_id);
        view
    }
}
