// SPDX-License-Identifier: GPL-3.0-or-later

//! Render the observations underneath each verdict, preserving source IDs,
//! untested fields, citations and cross-links to conflicting results.

use crate::html::{escape, link, plural};
use crate::source::{Fields, REPO, Tested, record_id, tested};
use crate::view::Entry;
use serde_json::Value;
use std::cmp::Reverse;
use std::collections::HashMap;
use time::Date;

pub fn display(value: &Value) -> String {
    match value {
        Value::Null => "Not recorded".into(),
        Value::String(s) => escape(s),
        _ => escape(&value.to_string()),
    }
}

pub fn day(date: Date) -> String {
    format!(
        "{} {} {:04}",
        date.day(),
        &date.month().to_string()[..3],
        date.year()
    )
}

fn level(item: &Value) -> &str {
    item["level"].as_str().unwrap_or("No level established")
}

pub fn evidence_links<'a>(entry: &'a Entry) -> HashMap<&'a str, String> {
    let mut places = HashMap::new();
    for place in &entry.places {
        for check in &place.checks {
            places.insert(check.s("id"), entry.place_name(place));
        }
    }
    let mut labels = Vec::new();
    let mut counts = HashMap::new();
    for revision in &entry.revisions {
        for item in revision.list("observations") {
            let id = item.s("id");
            let scope = if id.starts_with("survey-") {
                "Automated survey"
            } else {
                places.get(id).map_or("", String::as_str)
            };
            let level = if item.s("level") == "Boots" {
                "Reached boot"
            } else {
                level(item)
            };
            let detail = tested(item).map_or_else(
                || format!("Scenario {}", item.s("outcome")),
                |date| day(date.date()),
            );
            let label = [scope, level, &detail]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
            *counts.entry(label.clone()).or_insert(0) += 1;
            labels.push((id, label));
        }
    }
    labels
        .into_iter()
        .map(|(id, label)| {
            let name = escape(&format!("{label} · {id}"));
            let shown = if counts[&label] > 1 {
                name.clone()
            } else {
                escape(&label)
            };
            (
                id,
                format!(r##"<a href="#observation-{id}" aria-label="{name}">{shown}</a>"##),
            )
        })
        .collect()
}

fn field(name: &str, value: String) -> String {
    format!("<div><dt>{name}</dt><dd>{value}</dd></div>")
}

fn observation(item: &Value) -> String {
    let id = item.s("id");
    let level = escape(level(item));
    let reached = if item["level"].is_null() {
        level.clone()
    } else {
        format!("Recorded level · {level}")
    };
    let outcome = escape(item.s("outcome"));
    let build = item["build"].as_str().map_or_else(
        || "Not recorded".to_owned(),
        |sha| link(&format!("{REPO}/commit/{sha}"), sha, ""),
    );
    let mut fields = field("Tested build", build);
    for (key, name) in [
        ("host", "Host"),
        ("adapter", "Interface"),
        ("cpu", "CPU"),
        ("rdram_mib", "RDRAM (MiB)"),
        ("setup", "Setup"),
        ("origin", "Origin"),
    ] {
        fields.push_str(&field(name, display(&item[key])));
    }
    let date = item["tested_at"].as_str().map_or_else(
        || "Not recorded".to_owned(),
        |date| {
            let date = escape(date);
            format!(r#"<time datetime="{date}">{date}</time>"#)
        },
    );
    fields.push_str(&field("Test date", date));
    let evidence: String = item
        .list("evidence")
        .iter()
        .enumerate()
        .map(|(index, url)| {
            format!(
                "<li>{}</li>",
                link(
                    url.as_str().unwrap(),
                    &format!("Evidence {}", index + 1),
                    ""
                )
            )
        })
        .collect();
    let evidence = if evidence.is_empty() {
        r#"<p class="evidence">No public evidence linked.</p>"#.to_owned()
    } else {
        format!(r#"<ul class="evidence">{evidence}</ul>"#)
    };
    let compared = item["compared_with"]
        .as_str()
        .map(|other| {
            let other = link(&format!("#observation-{other}"), other, "");
            format!(r#"<p class="compared-with">Compared with {other}.</p>"#)
        })
        .unwrap_or_default();
    let scenario = display(&item["scenario"]);
    let result = display(&item["result"]);
    let limits = display(&item["limits"]);
    let permalink = link(
        &format!("#observation-{id}"),
        "Link to this observation",
        "",
    );
    format!(
        "<details class=\"observation\" id=\"observation-{id}\" data-level=\"{level}\" \
        data-outcome=\"{outcome}\"><summary><span class=\"observation-heading\">\
        <span class=\"observation-title\">{scenario}</span>\
        <span class=\"observation-id\">{id}</span></span><span class=\"observation-status\">\
        <span class=\"level\">{reached}</span>\
        <span class=\"outcome\" data-outcome=\"{outcome}\">Scenario \
        {outcome}</span></span></summary><div class=\"observation-body\">\
        <p class=\"record-result\"><strong>Observed result.</strong> {result}</p>\
        <p class=\"record-limits\"><strong>Limits.</strong> {limits}</p>\
        <dl class=\"record-fields\">{fields}</dl>{compared}{evidence}\
        <p class=\"observation-permalink\">{permalink}</p></div></details>"
    )
}

pub fn revision(rev: &Value, show_edition: bool, modified: bool) -> String {
    let source = rev.s("image");
    let source = if source.starts_with("https:") {
        link(source, "Public source", "")
    } else {
        display(&rev["image"])
    };
    let mut meta = field(
        if modified {
            "Project source"
        } else {
            "Image source"
        },
        source,
    );
    meta.push_str(&field(
        if modified {
            "Output SHA-256"
        } else {
            "SHA-256"
        },
        format!("<code>{}</code>", display(&rev["sha256"])),
    ));
    meta.push_str(&field("Save hardware", display(&rev["save_board"])));
    for name in rev.list("catalog_names") {
        meta.push_str(&field("No-Intro", display(name)));
    }
    let title = escape(rev.s("title"));
    let heading = if show_edition {
        escape(rev.s("edition"))
    } else {
        title.clone()
    };
    let alias = if show_edition {
        format!(r#" id="game-{}""#, record_id(rev))
    } else {
        String::new()
    };
    let version = display(&rev["revision"]);
    let region = display(&rev["region"]);
    let checks = rev.list("observations");
    let count = plural(
        checks.len(),
        "recorded observation",
        "recorded observations",
    );
    let observations: String = checks.iter().map(observation).collect();
    format!(
        "<section class=\"record-revision\"{alias}><h5>{heading}</h5>\
        <p class=\"game-meta\">{title} · Revision {version} · {region} · {count}</p>\
        <dl class=\"record-fields game-identity\">{meta}</dl>\
        <div class=\"observations\">{observations}</div></section>"
    )
}

/// Only note an outcome change for a related check of this same edition.
/// The reader judges whether the objectives match.
fn history_check(item: &Value, revision: &Value) -> String {
    let outcome = item.s("outcome");
    let title = match outcome {
        "passed" => "Worked".into(),
        "failed" => "Failed".into(),
        s => {
            let mut chars = s.chars();
            format!("{}{}", chars.next().unwrap().to_uppercase(), chars.as_str())
        }
    };
    let mut change = String::new();
    if let Some(other) = revision
        .list("observations")
        .iter()
        .find(|o| o["id"] == item["compared_with"])
        && matches!(
            (outcome, other.s("outcome")),
            ("passed", "failed") | ("failed", "passed")
        )
    {
        let previous = other.s("id");
        let (tone, prior) = if outcome == "passed" {
            ("good", "failed")
        } else {
            ("warn", "worked")
        };
        change = format!(
            "<span class=\"history-change\" data-tone=\"{tone}\">Compared with \
            <a href=\"#observation-{previous}\">{previous}</a>, which {prior}.</span>"
        );
    }
    let recorded = escape(outcome);
    let title = escape(&title);
    let level = escape(level(item));
    let scenario = display(&item["scenario"]);
    let id = item.s("id");
    format!(
        "<li><span class=\"history-outcome\" data-outcome=\"{recorded}\">{title}</span>\
        <span class=\"history-level\">&nbsp;· {level}</span>\
        <a href=\"#observation-{id}\">{scenario} <span class=\"record-id\">{id}</span></a>{change}</li>"
    )
}

pub fn history(entry: &Entry) -> String {
    let mut undated = 0;
    let mut dated = Vec::new();
    for revision in &entry.revisions {
        for item in revision.list("observations") {
            if let Some(when) = tested(item) {
                let clock = match when {
                    Tested::Day(_) => None,
                    Tested::Time(stamp) => Some(stamp),
                };
                dated.push((when.date(), clock, item, revision));
            } else {
                undated += 1;
            }
        }
    }
    if dated.is_empty() {
        return String::new();
    }
    // The most recently added observation wins a tie.
    dated.reverse();
    dated.sort_by_key(|(date, clock, _, _)| Reverse((*date, *clock)));
    let mut lines = String::new();
    for group in dated.chunk_by(|a, b| a.0 == b.0) {
        let date = group[0].0;
        let checks: String = group
            .iter()
            .map(|(_, _, item, rev)| history_check(item, rev))
            .collect();
        lines.push_str(&format!(
            r#"<li><time datetime="{date}">{}</time><ul class="history-checks">{checks}</ul></li>"#,
            day(date)
        ));
    }
    let note = if undated == 0 {
        String::new()
    } else {
        format!(
            r#"<p class="history-note">{} no recorded date.</p>"#,
            plural(undated, "check has", "checks have")
        )
    };
    format!(
        r#"<div class="game-part game-history"><h4>History</h4><ol class="history-list">{lines}</ol>{note}</div>"#
    )
}
