// SPDX-License-Identifier: GPL-3.0-or-later

//! Publication joins the public inventory to individual archives by complete,
//! canonical SHA-256. Family links affect browsing and coverage counts only.

use crate::{Manifest, Row};
use anyhow::{Context, Result, ensure};
use pinch64_artifacts::{lower_hex, parse_json};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::Path;

pub type Families = BTreeMap<String, String>;

/// A stale selection never supplies a denominator for a replacement export.
pub fn retail_groups(root: &Path, rows: &[Row], dat_sha256: &str) -> Result<Families> {
    let path = root.join("site/catalog/retail.json");
    if !path.try_exists()? {
        return Ok(Families::new());
    }
    let data = parse_json(&fs::read(path)?)?;
    let sha = data["catalog_sha256"]
        .as_str()
        .context("Missing reviewed DAT SHA-256")?;
    if sha != dat_sha256 {
        return Ok(Families::new());
    }
    let archives: HashMap<_, _> = rows.iter().map(|r| (r.id.as_str(), r)).collect();
    let mut ids = HashSet::new();
    let mut previous = None;
    for value in data["filtered_ids"]
        .as_array()
        .context("Missing filtered IDs")?
    {
        let id = value.as_str().context("Invalid filtered ID")?;
        ensure!(
            previous.is_none_or(|old| old < id) && archives.contains_key(id),
            "Review invalid or duplicate archive IDs in retail.json"
        );
        previous = Some(id);
        ids.insert(id);
    }
    for excluded in data["excluded"]
        .as_object()
        .context("Missing retail exclusions")?
        .values()
    {
        for id in excluded.as_array().context("Invalid retail exclusions")? {
            ensure!(
                ids.remove(id.as_str().context("Invalid retail ID")?),
                "Unknown or duplicate excluded archive ID in retail.json"
            );
        }
    }
    let mut families = Families::new();
    for id in ids {
        let row = archives[id];
        ensure!(
            row.status != "baddump",
            "Known bad dump {id} cannot be a retail release"
        );
        families.insert(
            id.to_owned(),
            if row.parent.is_empty() {
                id.to_owned()
            } else {
                row.parent.clone()
            },
        );
    }
    for (id, parent) in &families {
        ensure!(
            families.get(parent) == Some(parent),
            "Retail archive {id} needs a selected root parent {parent}"
        );
    }
    Ok(families)
}

// Verification: https://github.com/boburning/pinch64/issues/39#issuecomment-7819909722.
// Each association pins the system, complete DAT, archive and observation.
// Keep the association outside the parser used for private identification.
struct Reviewed {
    system: &'static str,
    dat: &'static str,
    id: &'static str,
    digest: &'static str,
    observation: &'static str,
}
const REVIEWED: &[Reviewed] = &[Reviewed {
    system: "24",
    dat: "6b5a122af8f0d5f3b1124e0d40dbf35d54c0540c8e345a20ea3d638e07695b81",
    id: "0351",
    digest: "b7a2db013ff1e0628fec4dd87399eb01ede4a3f185be2e7653ff2e072bf42f6c",
    observation: "survey-b7a2db013ff1-aee3efa-8mib",
}];

fn observations(revision: &Value) -> Result<&[Value]> {
    revision["observations"]
        .as_array()
        .map(Vec::as_slice)
        .context("Missing observations in public inventory")
}

fn reviewed(
    manifest: &Manifest,
    rows: &[Row],
    revisions: &[Value],
) -> Result<HashMap<&'static str, &'static str>> {
    let mut result = HashMap::new();
    for known in REVIEWED {
        if manifest.system_id != known.system || manifest.sha256 != known.dat {
            continue;
        }
        let Some(row) = rows.iter().find(|r| r.id == known.id) else {
            continue;
        };
        let mut matches = 0;
        for revision in revisions {
            for observation in observations(revision)? {
                if observation["id"] == known.observation {
                    ensure!(
                        revision["sha256"] == known.digest,
                        "Conflicting reviewed identity for archive {}",
                        row.id
                    );
                    matches += 1;
                }
            }
        }
        if matches == 0 {
            continue;
        } // A partial inventory cannot establish the link.
        ensure!(
            matches == 1
                && row.sha256.is_empty()
                && row.status != "baddump"
                && !rows.iter().any(|other| other.id != row.id
                    && (other.sha1 == row.sha1 || other.sha256 == known.digest)),
            "Conflicting reviewed identity for archive {}",
            row.id
        );
        result.insert(known.id, known.digest);
    }
    Ok(result)
}

#[derive(Debug, Default, Serialize)]
pub struct Totals {
    pub archives: usize,
    pub linked_archives: usize,
    pub no_record: usize,
    pub pending: usize,
    pub known_bad: usize,
    pub verified: usize,
    pub retail_editions: usize,
    pub recorded_retail_editions: usize,
    pub retail_titles: usize,
    pub recorded_retail_titles: usize,
    pub linked_revisions: usize,
    pub unlinked_revisions: usize,
    pub linked_observations: usize,
    pub missing_parents: Vec<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Evidence {
    Linked(String),
    Unrecorded,
    Pending,
    BadDump,
}

impl Evidence {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Linked(_) => "linked",
            Self::Unrecorded => "unrecorded",
            Self::Pending => "pending",
            Self::BadDump => "bad-dump",
        }
    }
    pub fn description(&self) -> &'static str {
        match self {
            Self::Linked(_) => "Recorded observations",
            Self::Unrecorded => "No recorded test for this edition",
            Self::Pending => "Match pending",
            Self::BadDump => "Known bad dump",
        }
    }
    pub fn target(&self) -> &str {
        match self {
            Self::Linked(anchor) => anchor,
            _ => self.code(),
        }
    }
}

pub struct Entry<'a> {
    pub row: &'a Row,
    pub reviewed_sha256: &'static str,
    pub family: String,
    pub evidence: Evidence,
    pub observations: usize,
}

impl Entry<'_> {
    pub fn digest(&self) -> &str {
        if self.reviewed_sha256.is_empty() {
            &self.row.sha256
        } else {
            self.reviewed_sha256
        }
    }
}

pub struct Report<'a> {
    pub totals: Totals,
    pub aliases: BTreeMap<String, Vec<String>>,
    pub entries: Vec<Entry<'a>>,
    /// Ordered exact name/filename lookups. Retain the reviewed DAT order
    /// in the browser's embedded object regardless of Cargo feature unification.
    pub index: Vec<(String, String)>,
}

pub fn report<'a>(
    manifest: &Manifest,
    rows: &'a [Row],
    revisions: &[Value],
    record_id: impl Fn(&Value) -> String,
    families: &Families,
) -> Result<Report<'a>> {
    let reviewed = reviewed(manifest, rows, revisions)?;
    let mut inventory = HashMap::new();
    for revision in revisions {
        let count = observations(revision)?.len();
        if revision["sha256"].is_null() {
            continue;
        }
        let hash = revision["sha256"]
            .as_str()
            .context("Invalid inventory digest")?;
        ensure!(
            hash.len() == 64 && lower_hex(hash),
            "Invalid inventory digest"
        );
        if count > 0 {
            ensure!(
                inventory.insert(hash, (revision, count)).is_none(),
                "Duplicate inventory digest"
            );
        }
    }
    let mut aliases: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut entries = Vec::new();
    let mut index = Vec::new();
    let mut names = HashMap::new();
    let mut titles = HashSet::new();
    let mut tested = HashSet::new();
    let mut totals = Totals {
        archives: rows.len(),
        ..Totals::default()
    };
    let ids: HashSet<_> = rows.iter().map(|r| r.id.as_str()).collect();
    for row in rows {
        let extra = reviewed.get(row.id.as_str()).copied().unwrap_or_default();
        let digest = if extra.is_empty() { &row.sha256 } else { extra };
        let revision = inventory.get(digest);
        let family = families.get(&row.id).map_or("", String::as_str);
        let evidence = if row.status == "baddump" {
            ensure!(
                revision.is_none() && family.is_empty(),
                "Archive {} is a known bad dump. Review conflicting evidence or grouping.",
                row.id
            );
            totals.known_bad += 1;
            Evidence::BadDump
        } else if let Some((revision, count)) = revision {
            totals.linked_archives += 1;
            let matching = aliases.entry(digest.to_owned()).or_default();
            if matching.is_empty() {
                totals.linked_observations += count;
            }
            matching.push(row.name.clone());
            Evidence::Linked(format!("game-{}", record_id(revision)))
        } else if digest.is_empty() {
            totals.pending += 1;
            Evidence::Pending
        } else {
            totals.no_record += 1;
            Evidence::Unrecorded
        };
        for name in [&row.name, &row.filename] {
            let key = name.to_lowercase().replace('’', "'");
            if let Some(old) = names.insert(key.clone(), &row.id) {
                ensure!(
                    old == &row.id,
                    "Ambiguous No-Intro name or filename {name:?}"
                );
            } else {
                index.push((key, evidence.target().into()));
            }
        }
        if !row.parent.is_empty() && !ids.contains(row.parent.as_str()) {
            totals
                .missing_parents
                .push(format!("{} -> {}", row.id, row.parent));
        }
        if !family.is_empty() {
            totals.retail_editions += 1;
            titles.insert(family);
            if revision.is_some() {
                totals.recorded_retail_editions += 1;
                tested.insert(family);
            }
        }
        totals.verified += usize::from(row.status == "verified");
        // Keep the DAT's spelling or refuse it. Never emit a spreadsheet formula.
        for value in [&row.name, &row.filename, &row.categories, &row.serial] {
            ensure!(
                !value.trim_start().starts_with(['=', '+', '-', '@']),
                "Unsafe CSV field in archive {}",
                row.id
            );
        }
        entries.push(Entry {
            row,
            reviewed_sha256: extra,
            family: family.into(),
            evidence,
            observations: revision.map_or(0, |(_, n)| *n),
        });
    }
    totals.retail_titles = titles.len();
    totals.recorded_retail_titles = tested.len();
    totals.linked_revisions = aliases.len();
    totals.unlinked_revisions = revisions.len() - aliases.len();
    Ok(Report {
        totals,
        aliases,
        entries,
        index,
    })
}

impl Report<'_> {
    /// UTF-8 with a BOM, LF records and the original stable column order.
    pub fn csv(&self) -> String {
        let mut text = String::from(
            "\u{feff}no_intro_name,evidence,observations,record,archive_id,parent_id,categories,filename,size,serial,dump_status,crc,md5,sha1,sha256,reviewed_sha256,retail_family_id\n",
        );
        for entry in &self.entries {
            let r = entry.row;
            let count = if entry.observations == 0 {
                String::new()
            } else {
                entry.observations.to_string()
            };
            let link = match &entry.evidence {
                Evidence::Linked(anchor) => {
                    format!("https://boburning.github.io/pinch64/#{anchor}")
                }
                _ => String::new(),
            };
            let fields: [&str; 17] = [
                &r.name,
                entry.evidence.description(),
                &count,
                &link,
                &r.id,
                &r.parent,
                &r.categories,
                &r.filename,
                &r.size,
                &r.serial,
                &r.status,
                &r.crc,
                &r.md5,
                &r.sha1,
                &r.sha256,
                entry.reviewed_sha256,
                &entry.family,
            ];
            for (i, value) in fields.into_iter().enumerate() {
                if i != 0 {
                    text.push(',');
                }
                if value.contains([',', '\r', '\n', '"']) {
                    text.push('"');
                    text.push_str(&value.replace('"', "\"\""));
                    text.push('"');
                } else {
                    text.push_str(value);
                }
            }
            text.push('\n');
        }
        text
    }
}
