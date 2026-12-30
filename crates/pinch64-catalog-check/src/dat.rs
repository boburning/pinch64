// SPDX-License-Identifier: GPL-3.0-or-later

use anyhow::{Context, Result, ensure};
use pinch64_artifacts::{digest, parse_json};
use pinch64_catalog::publication::{Entry, Families, Report, report, retail_groups};
use pinch64_catalog::{Manifest, Row, load_catalog, parse_dat};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::Path;

fn display(v: &Value) -> &str {
    v.as_str().unwrap_or("None")
}

fn compare(a: &Entry<'_>, b: &Entry<'_>) -> Vec<&'static str> {
    let mut fields = Vec::new();
    macro_rules! compare {
        ($($key:ident),*) => {$(if a.row.$key!=b.row.$key{fields.push(stringify!($key));})*};
    }
    compare!(
        name, parent, filename, size, serial, status, categories, crc, md5, sha1
    );
    if a.digest() != b.digest() {
        fields.push("sha256");
    }
    if a.reviewed_sha256 != b.reviewed_sha256 {
        fields.push("reviewed");
    }
    fields
}

fn changes(before: &Report<'_>, after: &Report<'_>, revisions: &[Value]) -> Vec<String> {
    let old: BTreeMap<_, _> = before.entries.iter().map(|e| (&e.row.id, e)).collect();
    let new: BTreeMap<_, _> = after.entries.iter().map(|e| (&e.row.id, e)).collect();
    let observed: HashSet<&str> = revisions
        .iter()
        .filter(|r| r["observations"].as_array().is_some_and(|v| !v.is_empty()))
        .filter_map(|r| r["sha256"].as_str())
        .collect();
    let mut result = Vec::new();
    for id in old.keys().chain(new.keys()).collect::<BTreeSet<_>>() {
        let (prior, now) = (old.get(id), new.get(id));
        let action = match (prior, now) {
            (None, _) => "added".into(),
            (_, None) => "removed".into(),
            (Some(a), Some(b)) => {
                let fields = compare(a, b);
                if fields.is_empty() {
                    continue;
                }
                fields.join(", ")
            }
        };
        let linked = |entry: Option<&&Entry<'_>>| {
            entry
                .map(|e| e.digest())
                .filter(|s| observed.contains(s))
                .unwrap_or("none")
                .to_owned()
        };
        result.push(format!(
            "{id} [{action}] {} -> {} | linked revision {} -> {}",
            prior.map_or("", |e| &e.row.name),
            now.map_or("", |e| &e.row.name),
            linked(prior),
            linked(now)
        ));
    }
    result
}

pub fn inspect(root: &Path, candidate: Option<&Path>, unlinked: bool) -> Result<()> {
    let (manifest, rows) = load_catalog(root)?;
    let inventory = parse_json(&fs::read(root.join("docs/compatibility.json"))?)?;
    let revisions = inventory["revisions"]
        .as_array()
        .context("Missing compatibility revisions")?;
    let identify = |revision: &Value| display(&revision["sha256"]).to_owned();
    let preview = if let Some(candidate) = candidate {
        let bytes = fs::read(candidate)?;
        let (version, updated) = parse_dat(&bytes)?;
        let sha = digest(&bytes);
        println!(
            "{} -> {version} ({} -> {} archives)",
            manifest.version,
            rows.len(),
            updated.len()
        );
        println!("Candidate SHA-256 {sha}");
        (sha != manifest.sha256).then_some(updated)
    } else {
        None
    };
    let result = if let Some(updated) = &preview {
        let prior = report(&manifest, &rows, revisions, identify, &Families::new())?;
        let current = report(
            &Manifest::default(),
            updated,
            revisions,
            identify,
            &Families::new(),
        )?;
        for line in changes(&prior, &current, revisions) {
            println!("{line}");
        }
        println!("Changed DAT. Review retail groups and associations before publishing.");
        current
    } else {
        let groups = retail_groups(root, &rows, &manifest.sha256)?;
        report(&manifest, &rows, revisions, identify, &groups)?
    };
    let mut totals = json!(result.totals);
    totals.sort_all_objects();
    println!("{totals}");
    if unlinked {
        for revision in revisions {
            let hash = revision["sha256"].as_str().unwrap_or("unknown");
            if !result.aliases.contains_key(hash) {
                println!(
                    "{hash} {} {} {}",
                    display(&revision["title"]),
                    display(&revision["region"]),
                    display(&revision["revision"])
                );
            }
        }
    }
    Ok(())
}

fn filtered_ids(source: &[Row], filtered: &[Row]) -> Result<Vec<String>> {
    let known: HashMap<_, _> = source.iter().map(|row| (&row.id, &row.sha1)).collect();
    ensure!(
        filtered.iter().all(|r| known.get(&r.id) == Some(&&r.sha1)),
        "The two exports disagree"
    );
    let mut ids: Vec<_> = filtered.iter().map(|r| r.id.clone()).collect();
    ids.sort();
    Ok(ids)
}

pub fn retail(root: &Path, filtered: &Path) -> Result<()> {
    let (manifest, rows) = load_catalog(root)?;
    let bytes = fs::read(filtered)?;
    let (version, filtered) = parse_dat(&bytes)?;
    ensure!(
        version == manifest.version,
        "The two export versions disagree"
    );
    let ids = filtered_ids(&rows, &filtered)?;
    println!("catalog_sha256 {}", manifest.sha256);
    println!("filtered_sha256 {}", digest(&bytes));
    // The parser guarantees decimal IDs. Match retail.json's existing layout.
    let lines: Vec<_> = ids
        .chunks(12)
        .map(|chunk| format!("    \"{}\"", chunk.join("\", \"")))
        .collect();
    println!("{}", lines.join(",\n"));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str) -> Row {
        Row {
            id: id.to_owned(),
            name: format!("Title {id}"),
            filename: format!("File {id}"),
            sha1: "f".repeat(40),
            ..Row::default()
        }
    }

    #[test]
    fn compare_names_replacement_hashes_additions_and_removals() {
        let mut old = row("8");
        old.sha256 = "a".repeat(64);
        let mut new = old.clone();
        new.name = "New".into();
        new.sha256 = "b".repeat(64);
        let before = [old, row("2")];
        let after = [new, row("3")];
        let versions = [json!({"sha256":"a".repeat(64),"observations":[{"id":"obs"}]})];
        let make = |_: &serde_json::Value| String::from("record");
        let a = report(
            &Manifest::default(),
            &before,
            &versions,
            make,
            &Families::new(),
        )
        .unwrap();
        let b = report(
            &Manifest::default(),
            &after,
            &versions,
            make,
            &Families::new(),
        )
        .unwrap();
        let changed = changes(&a, &b, &versions);
        assert!(changed[0].contains("2 [removed]"));
        assert!(changed[1].contains("3 [added]"));
        assert_eq!(
            changed[2],
            format!(
                "8 [name, sha256] Title 8 -> New | linked revision {} -> none",
                "a".repeat(64)
            )
        );
    }

    #[test]
    fn retail_requires_existing_archive_and_sha1() {
        let source = [row("0002"), row("0001")];
        assert_eq!(filtered_ids(&source, &source).unwrap(), ["0001", "0002"]);
        assert!(filtered_ids(&source, &[row("0003")]).is_err());
        let mut changed = row("0002");
        changed.sha1 = "a".repeat(40);
        assert!(filtered_ids(&source, &[changed]).is_err());
    }
}
