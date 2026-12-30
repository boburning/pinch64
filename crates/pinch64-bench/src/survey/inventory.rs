// SPDX-License-Identifier: GPL-3.0-or-later

//! Merge by canonical image digest and observation ID. Do all conflict
//! checks before writing. Preserve opaque, hand-curated fields verbatim
//! without enabling serde_json's preserve_order across the workspace.

use super::{Catalog, Observation, Revision, encoded};
use anyhow::{Context, Result, ensure};
use indexmap::IndexMap;
use pinch64_artifacts::{lower_hex, parse_json, read_input};
use serde::Serialize;
use serde_json::{Value, value::RawValue};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Write,
    path::Path,
    process::ExitCode,
};

const LIMIT: usize = 64 * 1024 * 1024;

#[derive(Default)]
struct Additions {
    observations: HashMap<usize, Vec<Observation>>,
    entries: Vec<Revision>,
    added: usize,
    unsettled: usize,
}

impl Additions {
    fn plan(
        inventory: &Value,
        fragment: &Value,
        bad: &HashSet<&str>,
        evidence: &[String],
    ) -> Result<Self> {
        ensure!(
            inventory["version"] == 1 && fragment["version"] == 1,
            "both files must be version 1 inventories"
        );
        let hashes = fragment
            .get("survey_sha1")
            .map(|data| {
                data.as_object()
                    .context("invalid survey SHA-1 data. Inventory unchanged.")
            })
            .transpose()?;
        let original = inventory["revisions"]
            .as_array()
            .context("missing inventory revisions")?;
        let mut by_digest = HashMap::new();
        let mut known = HashMap::new();
        for (index, revision) in original.iter().enumerate() {
            let digest = revision["sha256"].as_str().map(str::to_owned);
            if let Some(id) = &digest {
                ensure!(
                    by_digest.insert(id.clone(), index).is_none(),
                    "ambiguous inventory digest"
                );
            }
            for record in revision["observations"]
                .as_array()
                .context("missing inventory observations")?
            {
                let id = record["id"]
                    .as_str()
                    .context("missing inventory ID")?
                    .to_owned();
                ensure!(
                    known.insert(id, (digest.clone(), record.clone())).is_none(),
                    "ambiguous inventory ID"
                );
            }
        }
        let mut changes = Self::default();
        let incoming = fragment["revisions"]
            .as_array()
            .context("missing survey records")?;
        for row in incoming {
            let mut revision: Revision =
                serde_json::from_value(row.clone()).context("invalid survey revision")?;
            let digest = &revision.sha256;
            ensure!(
                digest.len() == 64 && lower_hex(digest),
                "invalid survey image digest"
            );
            let sha1 = hashes
                .map(|values| {
                    values
                        .get(digest)
                        .and_then(Value::as_str)
                        .filter(|s| s.len() == 40 && lower_hex(s))
                        .context("incomplete survey SHA-1 data. Inventory unchanged.")
                })
                .transpose()?;
            ensure!(
                !bad.contains(digest.as_str()) && !sha1.is_some_and(|s| bad.contains(s)),
                "known bad dump in survey records. Inventory unchanged."
            );
            let mut fresh = vec![];
            for mut record in std::mem::take(&mut revision.observations) {
                if !record.outcome.settled() {
                    changes.unsettled += 1;
                    continue;
                }
                if record.evidence.is_empty() {
                    record.evidence = evidence.to_vec();
                }
                let entry = (Some(digest.clone()), serde_json::to_value(&record)?);
                if let Some(previous) = known.get(&record.id) {
                    ensure!(
                        *previous == entry,
                        "conflicting observation ID. Inventory unchanged."
                    );
                    continue;
                }
                known.insert(record.id.clone(), entry);
                fresh.push(record);
            }
            if fresh.is_empty() {
                continue;
            }
            changes.added += fresh.len();
            match by_digest.get(digest).copied() {
                Some(index) if index < original.len() => {
                    changes.observations.entry(index).or_default().extend(fresh)
                }
                Some(index) => changes.entries[index - original.len()]
                    .observations
                    .extend(fresh),
                None => {
                    by_digest.insert(digest.clone(), original.len() + changes.entries.len());
                    revision.observations = fresh;
                    changes.entries.push(revision);
                }
            }
        }
        Ok(changes)
    }
}

pub(super) fn merge(
    catalog: &Catalog,
    inventory: &Path,
    records: &Path,
    evidence: &[String],
) -> Result<ExitCode> {
    ensure!(
        evidence.iter().all(|url| url
            .strip_prefix("https://")
            .is_some_and(|rest| !rest.is_empty()
                && !rest.starts_with('/')
                && !rest.chars().any(char::is_whitespace))),
        "evidence must be https URLs"
    );
    ensure!(!inventory.is_symlink(), "refusing to replace a symlink");
    let original = read_input(inventory, LIMIT)?;
    let fragment = parse_json(&read_input(records, LIMIT)?)?;
    let changes = Additions::plan(
        &parse_json(&original)?,
        &fragment,
        &catalog.bad_digests(),
        evidence,
    )?;
    let added = changes.added;
    let entries = changes.entries.len();
    let unsettled = changes.unsettled;
    if added != 0 {
        let updated = apply(&original, changes)?;
        let parent = inventory.parent().context("invalid inventory path")?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        temp.write_all(&updated)?;
        temp.flush()?;
        temp.as_file()
            .set_permissions(fs::metadata(inventory)?.permissions())?;
        ensure!(
            !inventory.is_symlink() && read_input(inventory, LIMIT)? == original,
            "inventory changed during merge"
        );
        temp.persist(inventory)
            .context("could not publish the inventory")?;
    }
    println!(
        "added {added} observations and {entries} revision entries; left out {unsettled} unsettled"
    );
    Ok(ExitCode::SUCCESS)
}

type Object = IndexMap<String, Box<RawValue>>;
type Edited<T> = IndexMap<String, Part<T>>;

#[derive(Serialize)]
#[serde(untagged)]
enum Part<T> {
    Original(Box<RawValue>),
    Added(T),
}

#[derive(Serialize)]
#[serde(untagged)]
enum Row {
    Original(Box<RawValue>),
    Edited(Edited<Vec<Part<Observation>>>),
    Added(Revision),
}

fn replace_array<T>(object: Object, key: &str, items: Vec<T>) -> Edited<Vec<T>> {
    let mut fields: Edited<_> = object
        .into_iter()
        .map(|(key, v)| (key, Part::Original(v)))
        .collect();
    fields.insert(key.to_owned(), Part::Added(items));
    fields
}

/// Reopen only the arrays we append to. Unknown fields, existing
/// observations and the order of authored keys survive a real edit.
fn apply(original: &[u8], mut changes: Additions) -> Result<Vec<u8>> {
    let inventory: Object = serde_json::from_slice(original)?;
    let revisions: Vec<Box<RawValue>> = serde_json::from_str(inventory["revisions"].get())?;
    let mut rows = vec![];
    for (index, raw) in revisions.into_iter().enumerate() {
        if let Some(fresh) = changes.observations.remove(&index) {
            let fields: Object = serde_json::from_str(raw.get())?;
            let old: Vec<Box<RawValue>> = serde_json::from_str(fields["observations"].get())?;
            let records = old
                .into_iter()
                .map(Part::Original)
                .chain(fresh.into_iter().map(Part::Added))
                .collect();
            rows.push(Row::Edited(replace_array(fields, "observations", records)));
        } else {
            rows.push(Row::Original(raw));
        }
    }
    rows.extend(changes.entries.into_iter().map(Row::Added));
    encoded(&replace_array(inventory, "revisions", rows))
}

#[cfg(test)]
mod tests;
