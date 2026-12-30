// SPDX-License-Identifier: GPL-3.0-or-later

//! Assemble the public artifact entirely offline. The Pages workflow owns
//! release discovery, branch selection and publication.

#![forbid(unsafe_code)]

mod catalog;
mod downloads;
mod evidence;
mod games;
mod html;
mod labels;
mod output;
mod records;
mod source;
mod view;

use anyhow::{Result, ensure};
use clap::Parser;
use html::{escape, link, plural, template};
use pinch64_artifacts::digest;
use pinch64_catalog::{load_catalog, publication};
use serde_json::{Value, json};
use source::{Fields, REPO, commit, read_json, record_id, timestamp};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use time::{OffsetDateTime, format_description::well_known::Rfc3339, macros::format_description};

#[derive(Parser)]
#[command(
    bin_name = "cargo xtask site",
    about = "Generate Pinch64's public site offline from reviewed inputs"
)]
struct Options {
    /// JSON release array fetched from the repository's releases API.
    #[arg(long)]
    releases: PathBuf,
    /// Read consecutive JSON arrays produced by `gh api --paginate`.
    #[arg(long)]
    paginated: bool,
    /// Exact lowercase commit SHA of the reviewed sources.
    #[arg(long)]
    source_revision: String,
    /// Generated output directory. Inside this checkout use target/public-site.
    #[arg(long)]
    output: PathBuf,
    /// Explicit ISO timestamp with timezone for reproducible generation.
    #[arg(long)]
    generated_at: Option<String>,
}

fn encoded(mut value: Value) -> Result<Vec<u8>> {
    value.sort_all_objects();
    let mut result = serde_json::to_vec_pretty(&value)?;
    result.push(b'\n');
    Ok(result)
}

fn refresh(sha: &str, generated: &str) -> Result<String> {
    let time = timestamp(generated)?.format(format_description!(
        "[year]-[month]-[day] [hour]:[minute] UTC"
    ))?;
    let commit = link(&format!("{REPO}/commit/{sha}"), &sha[..12], "");
    Ok(format!(
        "<p>Page generated <time datetime=\"{}\">{time}</time> from {commit}.</p>\
        <p>Tested builds remain attached to individual observations. A page refresh does not \
        retest a game. <a href=\"site.json\">Publication details</a></p>",
        escape(generated)
    ))
}

fn build_site(root: &Path, options: &Options) -> Result<Value> {
    let sha = &options.source_revision;
    ensure!(
        commit(sha),
        "source revision must be an exact 40-character lowercase commit SHA"
    );
    let generated = match &options.generated_at {
        Some(v) => v.clone(),
        None => OffsetDateTime::now_utc()
            .replace_nanosecond(0)?
            .format(&Rfc3339)?,
    };
    let refresh = refresh(sha, &generated)?;
    let site = root.join("site");
    let mut inventory = read_json(&root.join("docs/compatibility.json"))?;
    evidence::validate_inventory(&mut inventory)?;
    let (manifest, rows) = load_catalog(root)?;
    let families = publication::retail_groups(root, &rows, &manifest.sha256)?;
    let report = publication::report(
        &manifest,
        &rows,
        inventory.list("revisions"),
        record_id,
        &families,
    )?;

    // Bind exactly the validated evidence and derived labels, before joining
    // DAT aliases for search and rendering.
    let fingerprint = digest(&encoded(inventory.clone())?);
    for rev in inventory["revisions"].as_array_mut().unwrap() {
        rev["catalog_names"] = report
            .aliases
            .get(rev.s("sha256"))
            .map_or_else(|| json!([]), |names| json!(names));
    }
    let entries = view::player_entries(&inventory)?;
    let absent = view::untried_entries(&read_json(&site.join("not-tried.json"))?, &entries)?;
    let snapshot = if options.paginated {
        downloads::release_pages(&fs::read(&options.releases)?)?
    } else {
        read_json(&options.releases)?
    };
    let releases = downloads::public_releases(&snapshot)?;
    let (action, downloads) = downloads::render_downloads(&releases);
    let projects = inventory
        .list("games")
        .iter()
        .filter(|g| g.s("kind") == "homebrew" || labels::modified(g.s("kind")))
        .collect::<Vec<_>>();
    let mut kinds = BTreeMap::new();
    for game in &projects {
        *kinds.entry(game.s("kind")).or_insert(0) += 1;
    }

    let version = &manifest.version;
    let load = |name: &str| fs::read_to_string(site.join(name)).map(|s| s.replace("\r\n", "\n"));
    let index = template(
        &load("index.html")?,
        &[
            ("@@DOWNLOAD_ACTION@@", action),
            ("@@DOWNLOADS@@", &downloads),
            (
                "@@COMPATIBILITY_SUMMARY@@",
                &games::render_summary(&entries, absent.len()),
            ),
            (
                "@@COMPATIBILITY@@",
                &games::render_compatibility(&entries, &absent),
            ),
            (
                "@@ENTRY_COUNT@@",
                &plural(entries.len() + absent.len(), "entry", "entries"),
            ),
            (
                "@@EDITIONS@@",
                &escape(&serde_json::to_string(&catalog::Lookup(&report.index))?),
            ),
            ("@@CATALOG@@", &catalog::summary(version, &report.totals)),
            ("@@REFRESH@@", &refresh),
            ("@@SOURCE_REVISION@@", sha),
        ],
    )?;
    let coverage = template(
        &load("catalog.html")?,
        &[
            ("@@SOURCE_REVISION@@", sha),
            ("@@REFRESH@@", &refresh),
            ("@@VERSION@@", &escape(version)),
            (
                "@@COVERAGE@@",
                &catalog::coverage(&report.totals, &projects),
            ),
            ("@@ROWS@@", &catalog::rows(&report.entries)),
        ],
    )?;
    let mut catalog = json!(report.totals);
    catalog["projects"] = json!(kinds);
    catalog["version"] = json!(version);
    catalog["sha256"] = json!(manifest.sha256);
    let revisions = inventory.list("revisions");
    let metadata = json!({
        "producer":output::PRODUCER,
        "generated_at":generated,
        "source_revision":sha,
        "compatibility_source":format!("{REPO}/blob/{sha}/docs/compatibility.json"),
        "compatibility_sha256":fingerprint,
        "catalog":catalog,
        "release_snapshot_sha256":digest(&encoded(json!(releases))?),
        "release_tags":releases.iter().map(|r|r.tag).collect::<Vec<_>>(),
        "revision_entries":revisions.len(),
        "observations":revisions.iter().map(|rev|rev.list("observations").len()).sum::<usize>(),
        "player_entries":entries.len(),
        "not_tried_titles":absent.len(),
        "evidence_scope":"Publication time is not a test date. Each observation identifies its own tested build and scenario."
    });
    output::publish(
        root,
        &options.output,
        [
            ("index.html", index.into_bytes()),
            ("style.css", fs::read(site.join("style.css"))?),
            ("app.js", fs::read(site.join("app.js"))?),
            ("site.json", encoded(metadata.clone())?),
            ("n64.csv", report.csv().into_bytes()),
            ("catalog.html", coverage.into_bytes()),
            ("catalog.js", fs::read(site.join("catalog.js"))?),
            (".nojekyll", Vec::new()),
        ],
    )?;
    Ok(metadata)
}

fn main() -> ExitCode {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    match build_site(&root, &Options::parse()) {
        Ok(mut metadata) => {
            metadata.sort_all_objects();
            println!(
                "Built public site: {} revision entries, {} observations.",
                metadata["revision_entries"], metadata["observations"]
            );
            println!("No-Intro {}", metadata["catalog"]);
            for pair in metadata["catalog"].list("missing_parents") {
                eprintln!(
                    "Warning: archive refers to a parent outside this export ({})",
                    pair.as_str().unwrap()
                );
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("Could not build public site: {error:#}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests;
