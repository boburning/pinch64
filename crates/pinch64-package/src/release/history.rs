// SPDX-License-Identifier: GPL-3.0-or-later
//! Reuse requires the peeled tag, an unambiguous publisher record and every asset
//! digest in the exact order covered by that release's SHA256SUMS.

use super::{SUMS, digest, inventory, is_digest, preview};
use crate::{appimage::PUBLISHED, inputs::field};
use anyhow::{Context, Result, ensure};
use pinch64_ci::{GitHub, REPO, WEB, capture_until, valid_sha};
use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    process::Command,
    sync::LazyLock,
    time::{Duration, Instant},
};

pub(super) type Tags = BTreeMap<String, String>;

#[derive(Debug, Clone, Serialize)]
pub(super) struct Publication {
    pub tag: String,
    pub source: String,
    pub url: String,
    pub publisher: Option<String>,
    pub assets: BTreeMap<String, String>,
}

pub(super) fn remote_tags(listing: &str) -> Result<Tags> {
    let mut tags = Tags::new();
    for line in listing.lines().filter(|s| !s.trim().is_empty()) {
        let fields: Vec<_> = line.split_whitespace().collect();
        let [sha, reference] = fields.as_slice() else {
            anyhow::bail!("expected a Git reference");
        };
        let Some(name) = reference.strip_prefix("refs/tags/") else {
            continue;
        };
        ensure!(valid_sha(sha), "expected a full tag revision");
        if let Some(peeled) = name.strip_suffix("^{}") {
            tags.insert(peeled.into(), sha.to_string());
        } else {
            tags.entry(name.into()).or_insert_with(|| sha.to_string());
        }
    }
    Ok(tags)
}

pub(super) fn tags(deadline: Option<Instant>) -> Result<Tags> {
    let (ok, out) = capture_until(
        Command::new("git")
            .args(["ls-remote", "--tags", WEB, "v*"])
            .env("GIT_TERMINAL_PROMPT", "0"),
        deadline,
        Duration::from_secs(30),
        Some(&crate::interrupt::STOP),
    )?;
    ensure!(ok, "could not read release tags");
    remote_tags(&out)
}

pub(super) fn pages(endpoint: &str, deadline: Option<Instant>) -> Result<Vec<Value>> {
    let (ok, out) = capture_until(
        Command::new("gh")
            .args([
                "api",
                "--hostname",
                "github.com",
                "--paginate",
                "--jq",
                "@json",
            ])
            .arg(format!("repos/{REPO}/{endpoint}"))
            .env("GH_PROMPT_DISABLED", "1"),
        deadline,
        Duration::from_secs(120),
        Some(&crate::interrupt::STOP),
    )?;
    ensure!(ok, "could not read GitHub {endpoint}");
    let pages = out
        .lines()
        .filter(|s| !s.is_empty())
        .map(serde_json::from_str)
        .collect::<Result<Vec<_>, _>>()?;
    ensure!(!pages.is_empty(), "empty GitHub response for {endpoint}");
    Ok(pages)
}

pub(super) fn inventory_for(tag: &str, source: &str, body: &str) -> Option<Vec<String>> {
    // Never infer source from target_commitish or from a commit in the change log.
    static RECORD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?m)^(Preview build of Pinch64 at |- Commit: |- Preview .+ passed .* at commit |- Built from )\[([0-9a-f]{12})\]\(https://github\.com/boburning/pinch64/commit/([0-9a-f]{40})\)(.*)$"
    ).unwrap()
    });
    let mut found = RECORD.captures_iter(body);
    let record = found.next()?;
    if found.next().is_some() || &record[3] != source || record[2] != source[..12] {
        return None;
    }
    let kind = &record[1];
    let suffix = &record[4];
    let short = &record[2];
    if kind.starts_with("Preview build") {
        // The first Qt packages included their own Qt and ICU sources.
        return Some(vec![
            format!("pinch64-qt-{short}-x86_64-unknown-linux-gnu.tar.gz"),
            format!("pinch64-qt-{short}-x86_64-pc-windows-msvc.zip"),
            format!("pinch64_libretro-{short}-linux-x86_64.zip"),
            format!("pinch64_libretro-{short}-windows-x86_64.zip"),
            format!("pinch64-{short}-source.tar.gz"),
            format!("pinch64_libretro-{short}-linux-x86_64-symbols.zip"),
            format!("pinch64_libretro-{short}-windows-x86_64-symbols.zip"),
            "qtbase-everywhere-src-6.12.1.tar.xz".into(),
            "qtdeclarative-everywhere-src-6.12.1.tar.xz".into(),
            "qtsvg-everywhere-src-6.12.1.tar.xz".into(),
            "qttranslations-everywhere-src-6.12.1.tar.xz".into(),
            "icu4c-73_2-src.tgz".into(),
        ]);
    }
    if !suffix.starts_with('.') {
        return None;
    }
    let mut names = inventory(tag).ok()?;
    names.pop(); // checksum file itself
    if kind == "- Commit: " {
        if !suffix.starts_with(&format!(". Release tag: \x60{tag}\x60.")) {
            return None;
        }
        names.drain(5..=6);
    } else if kind.starts_with("- Preview") {
        if !kind.starts_with(&format!("- Preview \x60{tag}\x60 passed ")) {
            return None;
        }
        names.splice(6..=6, PUBLISHED.map(str::to_owned));
    }
    Some(names)
}

fn publication(tag: &str, source: &str, item: &Value) -> Option<Publication> {
    static PUBLISHER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?m)^Publisher: (https://github\.com/boburning/pinch64/actions/runs/[0-9]+/attempts/[0-9]+)\s*$"
    ).unwrap()
    });
    let body = item["body"].as_str()?;
    let names = inventory_for(tag, source, body)?;
    let mut valid = BTreeMap::new();
    for a in item["assets"].as_array()? {
        let Some(hash) = a["digest"].as_str().and_then(|s| s.strip_prefix("sha256:")) else {
            continue;
        };
        if a["state"] == "uploaded"
            && a["size"].as_u64()? > 0
            && is_digest(hash)
            && valid.insert(a["name"].as_str()?, hash).is_some()
        {
            return None;
        }
    }
    let mut sums = String::new();
    let mut assets = BTreeMap::new();
    for name in names {
        let hash = valid.get(name.as_str())?;
        sums.push_str(&format!("{hash}  {name}\n"));
        assets.insert(name, format!("sha256:{hash}"));
    }
    if digest(sums) != *valid.get(SUMS)? {
        return None;
    }
    let mut publishers = PUBLISHER.captures_iter(body);
    let publisher = publishers.next().map(|c| c[1].to_owned());
    if publishers.next().is_some() {
        return None;
    }
    Some(Publication {
        tag: tag.into(),
        source: source.into(),
        url: item["html_url"].as_str()?.into(),
        publisher,
        assets,
    })
}

pub(super) fn published(pages: &[Value], tags: &mut Tags) -> Result<Vec<Publication>> {
    let mut releases = BTreeMap::new();
    ensure!(!pages.is_empty(), "missing release history");
    for page in pages {
        for item in page.as_array().context("invalid releases page")? {
            let tag = field(item, "tag_name")?;
            // Drafts and orphan tags reserve a number, but cannot be reused.
            let source = tags.entry(tag.into()).or_default();
            if let Some(order) = preview(tag)
                && valid_sha(source)
                && item["draft"] == false
                && item["prerelease"] == true
                && item["published_at"].as_str().is_some_and(|s| !s.is_empty())
                && let Some(row) = publication(tag, source, item)
            {
                releases.insert((order, tag), row);
            }
        }
    }
    Ok(releases.into_values().rev().collect())
}

pub(super) fn all(deadline: Option<Instant>) -> Result<Vec<Publication>> {
    published(
        &pages("releases?per_page=100", deadline)?,
        &mut tags(deadline)?,
    )
}

/// A positive proof in either direction is valid even in a shallow checkout.
/// Membership of main must be read live.
pub(super) fn contains(api: &mut GitHub, source: &str, minimum: &str) -> Result<bool> {
    if source == minimum {
        return Ok(true);
    }
    ensure!(
        (source == "main" || valid_sha(source)) && valid_sha(minimum),
        "expected a full candidate revision"
    );
    if source != "main" {
        for (older, newer) in [(minimum, source), (source, minimum)] {
            let (ok, _) = capture_until(
                Command::new("git").args([
                    "--no-replace-objects",
                    "merge-base",
                    "--is-ancestor",
                    older,
                    newer,
                ]),
                api.deadline,
                Duration::from_secs(10),
                api.interrupted.as_deref(),
            )?;
            if ok {
                return Ok(older == minimum);
            }
        }
    }
    let data = api.get(&format!("compare/{minimum}...{source}?per_page=1"))?;
    match data["status"].as_str() {
        Some("behind" | "diverged") => Ok(false),
        Some("ahead" | "identical") if data["merge_base_commit"]["sha"] == minimum => Ok(true),
        _ => anyhow::bail!("cannot establish preview ancestry"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const REV: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const OTHER: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const PUBLISHER: &str = "https://github.com/boburning/pinch64/actions/runs/52/attempts/1";

    // Independent of inventory() and of the archive writer. Preserve the
    // public spelling and, crucially, the checksum order of both formats.
    fn item(number: u32, legacy: bool) -> Value {
        let version = format!("1.2.0-preview.{number}");
        let link = format!("[aaaaaaaaaaaa](https://github.com/boburning/pinch64/commit/{REV})");
        let mut names = vec![
            format!("Pinch64-{version}-Windows-x64.zip"),
            format!("Pinch64-{version}-Linux-x64.tar.gz"),
            format!("Pinch64-RetroArch-core-{version}-Windows-x64.zip"),
            format!("Pinch64-RetroArch-core-{version}-Linux-x64.zip"),
            format!("Pinch64-{version}-source.tar.gz"),
        ];
        let body = if legacy {
            format!("- Commit: {link}. Release tag: `v{version}`.")
        } else {
            names.push(format!("Pinch64-{version}-Linux-x64.AppImage"));
            names.push(format!("Pinch64-{version}-AppImage-runtime-source.tar.gz"));
            format!("Built from a fresh checkout\n- Built from {link}.\n\nPublisher: {PUBLISHER}\n")
        };
        names.push(format!("Pinch64-{version}-debug-symbols.zip"));
        let hash = "f".repeat(64);
        let sums: String = names
            .iter()
            .map(|name| format!("{hash}  {name}\n"))
            .collect();
        let mut assets: Vec<_> = names
            .iter()
            .map(|name| {
                json!({
                    "name": name, "size": 10, "state":"uploaded", "digest": format!("sha256:{hash}")
                })
            })
            .collect();
        assets.push(json!({"name":"SHA256SUMS", "state":"uploaded", "size":sums.len(), "digest":format!("sha256:{}",digest(sums))}));
        json!({"tag_name":format!("v{version}"),"target_commitish":"main","draft":false,
          "prerelease":true,"published_at":"2026-12-01T00:00:00Z","body":body,"assets":assets,"html_url":"https://example.invalid/preview"})
    }

    #[test]
    fn discover_complete_previews_across_pages_in_numeric_order() -> Result<()> {
        let mut rows: Vec<_> = (9..=18).map(|n| item(n, n == 9)).collect();
        rows[2]["draft"] = json!(true);
        rows[3]["prerelease"] = json!(false);
        rows[4]["published_at"] = Value::Null;
        rows[5]["assets"] = json!([]);
        rows[6]["assets"].as_array_mut().unwrap().remove(6);
        rows[7]["assets"][0]["state"] = json!("starter");
        rows[8]["assets"][0]["digest"] = json!(format!("sha256:{}", "a".repeat(64)));
        rows[9]["tag_name"] = json!("qt-sources-1");
        let mut tags: Tags = rows
            .iter()
            .map(|r| (r["tag_name"].as_str().unwrap().into(), REV.into()))
            .collect();
        let pages = [json!(&rows[..1]), json!(&rows[1..])];
        let records = published(&pages, &mut tags)?;
        assert_eq!(
            records.iter().map(|r| r.tag.as_str()).collect::<Vec<_>>(),
            ["v1.2.0-preview.10", "v1.2.0-preview.9"]
        );
        assert_eq!(records[0].publisher.as_deref(), Some(PUBLISHER));
        assert!(records[1].publisher.is_none());
        assert_eq!(records[1].assets.len(), 6);
        let expected: Vec<_> = rows[1]["assets"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["name"].as_str().unwrap())
            .collect();
        assert_eq!(inventory(&records[0].tag)?, expected);
        let mut wrong = Tags::from([(records[0].tag.clone(), OTHER.into())]);
        assert!(published(&pages, &mut wrong)?.is_empty());
        Ok(())
    }

    #[test]
    fn a_second_source_record_or_changed_checksum_disqualifies_a_release() {
        let tag = "v1.2.0-preview.10";
        let mut row = item(10, false);
        assert!(publication(tag, REV, &row).is_some());
        row["body"] = json!(format!(
            "{}\n- Built from [bbbbbbbbbbbb](https://github.com/boburning/pinch64/commit/{OTHER}).",
            row["body"].as_str().unwrap()
        ));
        assert!(publication(tag, REV, &row).is_none());
        let mut row = item(10, false);
        row["assets"][8]["digest"] = json!(format!("sha256:{}", "0".repeat(64)));
        assert!(publication(tag, REV, &row).is_none());
    }
}
