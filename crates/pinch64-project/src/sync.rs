// SPDX-License-Identifier: GPL-3.0-or-later

//! Project synchronization writes pending intent before touching the board.
//! An ordinary retry can confirm an observed result but cannot replay it.

use crate::api::Api;
use crate::board::{Board, Card};
use crate::model::{issue_path, now, quote};
use crate::source::{Receipt, Saved, Source, known_status};
use anyhow::{Context, Result, ensure};
use pinch64_ci::REPO;
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub enum Trigger {
    Event(Value),
    Repair { status: String, expected: String },
}

fn cleanup_read(api: &mut dyn Api, previous: &Source) -> Result<Source> {
    let current = Source::read(api, previous.number())?;
    ensure!(
        current.extends(previous),
        "Issue or earlier events changed during status label cleanup"
    );
    Ok(current)
}

fn cleanup(
    api: &mut dyn Api,
    source: &Source,
    receipt: &Receipt,
    fresh: Option<Source>,
) -> Result<(Vec<String>, Source)> {
    let stale: BTreeSet<_> = source
        .active
        .keys()
        .map(String::as_str)
        .filter(|&name| Some(name) != receipt.keep())
        .collect();
    let mut current = match fresh {
        Some(current) => current,
        None if stale.is_empty() => return Ok((vec![], source.clone())),
        None => cleanup_read(api, source)?,
    };
    let check = |snapshot: &Source| -> Result<()> {
        let through = snapshot.through(receipt.acknowledged_through)?;
        ensure!(
            snapshot.events[through..]
                .iter()
                .all(|e| e.kind == "unlabeled"
                    && e.label.as_deref().is_some_and(|name| stale.contains(name))),
            "A newer request or lifecycle event arrived. Stale label cleanup stopped."
        );
        Ok(())
    };
    check(&current)?;
    let mut removed = Vec::new();
    for &name in &stale {
        let Some(&index) = current.active.get(name) else {
            continue;
        };
        ensure!(
            current.events[index].id == source.events[source.active[name]].id,
            "Status label was re-added. Preserve the newer request."
        );
        api.write(
            "DELETE",
            &format!("{}/labels/{}", issue_path(source.number()), quote(name)),
            None,
        )?;
        removed.push(name.to_owned());
        // The read-back of each deletion guards the next operation. Compare
        // against every event seen so far, including earlier removals.
        current = cleanup_read(api, &current)?;
        check(&current)?;
        ensure!(
            removed
                .iter()
                .all(|name| !current.active.contains_key(name)),
            "Status label removal was not confirmed"
        );
    }
    Ok((removed, current))
}

fn complete(
    api: &mut dyn Api,
    previous: Option<&Saved>,
    mut receipt: Receipt,
    card: &Card,
    removed: Vec<String>,
    result: &str,
) -> Result<Value> {
    receipt.state = "applied".into();
    receipt.observed_status = card.item.status.clone();
    receipt.recorded_at = now();
    let saved = Saved::store(api, &receipt, previous)?;
    Ok(json!({
        "repository":REPO,"issue":receipt.issue,"result":result,"request_event_id":receipt.event_id,
        "requested_status":receipt.requested_status,"observed_status":card.item.status,
        "receipt_comment_id":saved.comment_id,"removed_labels":removed,
    }))
}

fn resume(api: &mut dyn Api, source: &Source, pending: &Saved) -> Result<Value> {
    let receipt = &pending.receipt;
    let original = source.original(receipt)?;
    let board = Board::read(api)?;
    let card = board
        .find(api, source)?
        .context("Pending request has no matching card. Use guarded explicit repair.")?;
    let expected = receipt.expected_item.as_ref();
    let archived = expected.is_some_and(|item| item.archived) && receipt.keep().is_none();
    let observed = if archived {
        expected.and_then(|item| item.status.as_ref())
    } else {
        Some(&receipt.requested_status)
    };
    ensure!(
        expected.is_none_or(|item| card.item.id == item.id)
            && card.item.archived == archived
            && card.item.status.as_ref() == observed,
        "Pending request has no matching verified Project result. Use guarded explicit repair."
    );
    let fresh = cleanup_read(api, source)?;
    let (removed, fresh) = cleanup(api, &original, receipt, Some(fresh))?;
    fresh.original(receipt)?;
    board.confirm(api, &card)?;
    complete(
        api,
        Some(pending),
        receipt.clone(),
        &card,
        removed,
        "confirmed_pending",
    )
}

pub fn reconcile(api: &mut dyn Api, n: u64, trigger: &Trigger, run_url: &str) -> Result<Value> {
    let source = Source::read(api, n)?;
    let previous = Saved::read(api, n)?;
    if let Some(saved) = &previous {
        source.verify(&saved.receipt)?;
        if saved.receipt.state == "pending" && matches!(trigger, Trigger::Event(_)) {
            return resume(api, &source, saved);
        }
    }
    let (selected, desired) = match trigger {
        Trigger::Repair { status, expected } => {
            ensure!(
                known_status(status)
                    && (known_status(expected) || matches!(expected.as_str(), "missing" | "unset")),
                "Explicit repair needs a known target and expected current Status"
            );
            ensure!(
                source.closed() == (status == "Done"),
                "Repair cannot reopen or close an issue. Done requires a closed issue."
            );
            (None, status.as_str())
        }
        Trigger::Event(event) => match source.select(previous.as_ref(), event)? {
            Some((e, desired)) => (Some(e), desired),
            None => {
                let (result, removed) = if let Some(saved) = &previous {
                    (
                        "already_acknowledged",
                        cleanup(api, &source, &saved.receipt, None)?.0,
                    )
                } else {
                    ("no_request", Vec::new())
                };
                return Ok(
                    json!({"repository":REPO,"issue":n,"result":result,"request_event_id":null,
                    "requested_status":null,"observed_status":null,"receipt_comment_id":previous.map(|s|s.comment_id),
                    "removed_labels":removed}),
                );
            }
        },
    };
    let board = Board::read(api)?;
    board.option(desired)?;
    let card = board.find(api, &source)?;
    let prior = card.as_ref().map(|c| &c.item);
    if let Trigger::Repair { expected, .. } = trigger {
        let observed = prior.map_or("missing", |item| item.status.as_deref().unwrap_or("unset"));
        ensure!(
            observed == expected,
            "Repair expected {expected:?}, but the Project shows {observed:?}"
        );
        ensure!(
            !prior.is_some_and(|item| item.archived),
            "Repair preserves archived cards. Use a fresh status label on an open issue to restore one."
        );
    }
    let receipt = Receipt {
        schema: 1,
        repository: REPO.into(),
        issue: n,
        project_owner: "boburning".into(),
        project_number: 3,
        event_id: selected.map(|e| e.id),
        event: selected.map_or("repair", |e| e.kind.as_str()).to_owned(),
        label: selected.and_then(|e| e.label.clone()),
        state: "pending".into(),
        requested_status: desired.into(),
        issue_state: if source.closed() { "closed" } else { "open" }.into(),
        expected_item: prior.cloned(),
        acknowledged_through: source.events.last().map(|e| e.id),
        observed_status: prior.and_then(|item| item.status.clone()),
        run_url: run_url.into(),
        recorded_at: now(),
    };
    let restore = receipt.keep().is_some();
    let changes_card = prior.is_none_or(|item| {
        if item.archived {
            restore
        } else {
            item.status.as_deref() != Some(desired)
        }
    });
    let changes_labels = source
        .active
        .keys()
        .any(|label| Some(label.as_str()) != receipt.keep());
    let pending = if changes_card || changes_labels {
        source.refresh(api)?;
        Some(Saved::store(api, &receipt, previous.as_ref())?)
    } else {
        previous
    };
    let card = board.apply(api, &source, card, restore, desired)?;
    let fresh = source.refresh(api)?;
    let (removed, fresh) = cleanup(api, &source, &receipt, Some(fresh))?;
    fresh.original(&receipt)?;
    board.confirm(api, &card)?;
    let result = if card.item.archived {
        "archived"
    } else if selected.is_none() {
        "repaired"
    } else {
        "applied"
    };
    complete(api, pending.as_ref(), receipt, &card, removed, result)
}
