// SPDX-License-Identifier: GPL-3.0-or-later

//! Render the shared evidence joins. A missing record, pending identity
//! and bad dump have distinct presentations in HTML, search and the CSV.

use crate::html::{count, escape};
use crate::source::{Fields, fold};
use pinch64_catalog::publication::{Entry, Evidence, Totals};
use serde::{Serialize, Serializer, ser::SerializeMap};
use serde_json::Value;
use std::collections::HashMap;

/// Keep the original name/filename insertion order independent of whether
/// another member of the workspace needs serde_json's preserve_order.
pub struct Lookup<'a>(pub &'a [(String, String)]);
impl Serialize for Lookup<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (name, value) in self.0 {
            map.serialize_entry(name, value)?;
        }
        map.end()
    }
}

pub fn summary(version: &str, t: &Totals) -> String {
    format!(
        "No-Intro {} lists {} entries including demos, BIOS and aftermarket releases. \
        Exact matches to our observations cover {} entries. \
        {} have no matching record, {} await confirmation and {} are known bad dumps. \
        A match can include a failed test.",
        escape(version),
        count(t.archives),
        count(t.linked_archives),
        count(t.no_record),
        count(t.pending),
        count(t.known_bad)
    )
}

pub fn coverage(t: &Totals, projects: &[&Value]) -> String {
    let mut output = r#"<dl class="coverage-counts">"#.to_owned();
    for (label, recorded, total) in [
        (
            "Retail families with tests",
            t.recorded_retail_titles,
            t.retail_titles,
        ),
        (
            "Retail editions with tests",
            t.recorded_retail_editions,
            t.retail_editions,
        ),
        ("All archives with tests", t.linked_archives, t.archives),
    ] {
        if total > 0 {
            output.push_str(&format!(
                "<div><dt>{label}</dt><dd>{} <span>of {}</span></dd></div>",
                count(recorded),
                count(total)
            ));
        }
    }
    output.push_str("</dl>");
    output.push_str(if t.retail_titles > 0 {
        "<p>A family counts once when any selected edition has a test. \
        Each result applies only to the tested edition. Tests include failed attempts.</p>"
    } else {
        "<p>Retail grouping awaits review for this export. Tests include failed attempts.</p>"
    });
    if !projects.is_empty() {
        output.push_str(&format!("<details class=\"catalog-projects\"><summary>Community projects with tests ({})</summary>",projects.len()));
        for (kind, label) in [
            ("homebrew", "Homebrew"),
            ("hack", "ROM hacks"),
            ("translation", "Translations"),
            ("randomizer", "Randomizers"),
        ] {
            let mut games = projects
                .iter()
                .filter(|g| g.s("kind") == kind)
                .collect::<Vec<_>>();
            if games.is_empty() {
                continue;
            }
            games.sort_by_cached_key(|game| fold(game.s("title")));
            let links = games
                .iter()
                .map(|g| {
                    format!(
                        r#"<a href="index.html#game-{}">{}</a>"#,
                        g.s("id"),
                        escape(g.s("title"))
                    )
                })
                .collect::<Vec<_>>()
                .join(" · ");
            output.push_str(&format!(
                "<p><strong>{label} ({})</strong> {links}</p>",
                games.len()
            ));
        }
        output.push_str("</details>");
    }
    output
}

pub fn rows(entries: &[Entry]) -> String {
    let mut sizes = HashMap::new();
    for entry in entries {
        if !entry.family.is_empty() {
            *sizes.entry(&entry.family).or_insert(0) += 1;
        }
    }
    entries.iter().map(|entry|{
        let row=entry.row;
        let quality=match row.status.as_str() {"verified"=>"Verified","baddump"=>"Bad dump",_=>"Unmarked"};
        let label=match &entry.evidence {
            Evidence::Linked(anchor)=>format!(r#"<a href="index.html#{}">View tests</a>"#,escape(anchor)),
            Evidence::Pending=>"Match pending".into(),
            Evidence::Unrecorded=>"No record".into(),
            Evidence::BadDump=>"Diagnostic only".into()
        };
        let family=&entry.family;
        let name=escape(&row.name);
        let group=if let Some(n)=sizes.get(family).filter(|&&n|n>1) {
            format!("<button type=\"button\" data-family=\"{family}\" hidden aria-label=\"Show all editions \
                related to {name}\">{n} editions</button>")
        } else {String::new()};
        let scope=if family.is_empty() {"Other"}else{"Retail"};
        let id=&row.id;
        let result=entry.evidence.code();
        let file=escape(&row.filename);
        format!("<li id=\"archive-{id}\" data-family=\"{family}\" data-result=\"{result}\" \
            data-file=\"{file}\"><div><strong>{name}</strong>\
            <span class=\"archive-id\">#{id} · {scope}</span>{group}</div>\
            <span class=\"dump-quality\">{quality}</span><span class=\"record-link\">{label}</span></li>")
    }).collect::<Vec<_>>().join("\n")
}
