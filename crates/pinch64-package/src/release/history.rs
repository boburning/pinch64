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
