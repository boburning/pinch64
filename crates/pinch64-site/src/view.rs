// SPDX-License-Identifier: GPL-3.0-or-later

//! Join edition-specific records and derived labels for the player view.
//! Search aliases, observation details and display dates stay out of the
//! source fingerprint. Separate editions never lend each other evidence.

use crate::evidence::supports;
use crate::labels::{LABELS, SEARCH_ALIASES, UNSUMMARIZED, UNTRIED_REASON};
use crate::source::{Fields, fold, record_id, sequence, slug, tested, text};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use time::Date;

pub struct Place<'a> {
    pub note: &'a Value,
    pub revision: &'a Value,
    pub supporting: Vec<&'a Value>,
    pub checks: Vec<&'a Value>,
}

pub struct Entry<'a> {
    pub game: Cow<'a, Value>,
    pub anchor: String,
    pub revisions: Vec<&'a Value>,
    pub places: Vec<Place<'a>>,
    pub last_checked: Option<Date>,
    pub edition_label: Option<String>,
}
impl Entry<'_> {
    pub fn summarized(&self) -> bool {
        matches!(self.game, Cow::Borrowed(_))
    }
    pub fn place_name(&self, place: &Place) -> String {
        let name = place.note.s("name");
        if self.revisions.len() > 1 {
            format!("{name} ({})", place.revision.s("edition"))
        } else {
            name.to_owned()
        }
    }

    pub fn search_text(&self, revision: Option<&Value>) -> String {
        fn alias(title: &str) -> &str {
            SEARCH_ALIASES
                .iter()
                .find(|(name, _)| *name == title)
                .map_or("", |(_, alias)| *alias)
        }
        let title = self.game.s("title");
        let mut terms = vec![title, alias(title)];
        let revision = revision.or_else(|| self.edition_label.as_ref().map(|_| self.revisions[0]));
        if let Some(r) = revision {
            let name = r.s("title");
            terms.extend([
                name,
                alias(name),
                r.s("edition"),
                r.s("revision"),
                r.s("region"),
            ]);
            terms.extend(r.list("catalog_names").iter().filter_map(Value::as_str));
        }
        let mut seen = HashSet::new();
        terms
            .into_iter()
            .filter(|s| !s.is_empty())
            .map(fold)
            .filter(|s| seen.insert(s.clone()))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

pub fn last_date<'a>(checks: impl IntoIterator<Item = &'a Value>) -> Option<Date> {
    checks
        .into_iter()
        .filter_map(|c| tested(c).map(|t| t.date()))
        .max()
}

fn survey(revision: &Value) -> Value {
    let checks = revision.list("observations");
    let summary = if checks.is_empty() || !checks.iter().all(|c| c.s("id").starts_with("survey-")) {
        UNSUMMARIZED
    } else {
        match checks
            .iter()
            .filter(|c| c.s("level") == "Boots" && c.s("outcome") == "passed")
            .count()
        {
            0 => "The automated check was inconclusive about play.",
            n if n == checks.len() => "An automated run reached boot. Play remains unverified.",
            _ => "Mixed automated results. At least one run reached boot. Play remains unverified.",
        }
    };
    let sources = checks.iter().map(|item| item.s("id")).collect::<Vec<_>>();
    json!({"title":revision["title"],"label":"early-test","summary":summary,"sources":sources})
}

pub fn player_entries(inventory: &Value) -> Result<Vec<Entry<'_>>> {
    let mut groups: Vec<Vec<&Value>> = Vec::new();
    let mut indexes = HashMap::new();
    let mut anchors = HashSet::new();
    for rev in inventory.list("revisions") {
        let alias = record_id(rev);
        ensure!(
            anchors.insert(alias.clone()),
            "ambiguous revision link game-{alias}"
        );
        let key = rev["game"].as_str().map_or(alias, str::to_owned);
        let index = *indexes.entry(key).or_insert_with(|| {
            groups.push(Vec::new());
            groups.len() - 1
        });
        groups[index].push(rev);
    }
    let games: HashMap<_, _> = inventory
        .list("games")
        .iter()
        .map(|g| (g.s("id"), g))
        .collect();
    let mut entries = Vec::new();
    let mut survey_counts = HashMap::new();
    for revisions in groups {
        let first = revisions[0];
        let known: HashMap<_, _> = revisions
            .iter()
            .flat_map(|&r| {
                r.list("observations")
                    .iter()
                    .map(move |c| (c.s("id"), (r, c)))
            })
            .collect();
        let entry = if let Some(&game) = games.get(first.s("game")) {
            let places: Vec<_> = game
                .list("platforms")
                .iter()
                .map(|note| {
                    let sources = note.list("sources");
                    let revision = known[sources[0].as_str().unwrap()].0;
                    let checks: Vec<_> = sources
                        .iter()
                        .map(|id| known[id.as_str().unwrap()].1)
                        .collect();
                    let supporting = checks
                        .iter()
                        .copied()
                        .filter(|item| supports(note, item))
                        .collect();
                    Place {
                        note,
                        revision,
                        supporting,
                        checks,
                    }
                })
                .collect();
            let last_checked = last_date(
                places
                    .iter()
                    .filter(|p| p.note["label"] == game["label"])
                    .flat_map(|p| p.supporting.iter().copied()),
            );
            Entry {
                game: Cow::Borrowed(game),
                revisions,
                anchor: format!("game-{}", game.s("id")),
                places,
                last_checked,
                edition_label: None,
            }
        } else {
            let version = first["revision"].as_str().unwrap_or("not recorded");
            let region = first["region"].as_str().unwrap_or("Region not recorded");
            let edition = format!("Revision {version} · {region}");
            *survey_counts
                .entry((first.s("title"), edition.clone()))
                .or_insert(0) += 1;
            let last_checked = last_date(first.list("observations"));
            Entry {
                game: Cow::Owned(survey(first)),
                revisions,
                anchor: format!("game-{}", record_id(first)),
                places: Vec::new(),
                last_checked,
                edition_label: Some(edition),
            }
        };
        entries.push(entry);
    }
    for entry in &mut entries {
        let rev = entry.revisions[0];
        if let Some(edition) = &mut entry.edition_label
            && survey_counts[&(rev.s("title"), edition.clone())] > 1
            && let Some(hash) = rev.s("sha256").get(..8)
        {
            edition.push_str(&format!(" · image {hash}"));
        }
    }
    entries.sort_by_cached_key(|entry| {
        let rank = LABELS
            .iter()
            .position(|label| label.code == entry.game.s("label"))
            .unwrap();
        (
            rank,
            !entry.summarized(),
            Reverse(entry.last_checked),
            fold(entry.game.s("title")),
        )
    });
    Ok(entries)
}

/// Curated absent titles may not collide with a record, catalog filename,
/// regional alias or another absent title.
pub fn untried_entries<'a>(source: &Value, entries: &[Entry<'a>]) -> Result<Vec<Entry<'a>>> {
    ensure!(
        source["version"].as_u64() == Some(1),
        "not-tried list must use version 1"
    );
    let key = |s: &str| fold(s).replace(' ', "");
    let mut recorded = HashSet::new();
    let mut used = HashSet::new();
    for entry in entries {
        recorded.insert(key(entry.game.s("title")));
        used.insert(entry.anchor.clone());
        for revision in &entry.revisions {
            used.insert(format!("game-{}", record_id(revision)));
            recorded.insert(key(revision.s("title")));
            for name in revision.list("catalog_names") {
                recorded.insert(key(text(name, "catalog name")?));
            }
        }
    }
    for (name, alias) in SEARCH_ALIASES {
        if recorded.contains(&key(name)) {
            recorded.insert(key(alias));
        }
    }
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    for item in sequence(&source["titles"], "not-tried titles")? {
        let title = text(&item["title"], "title")?;
        ensure!(
            !recorded.contains(&key(title)),
            "'{title}' has a recorded result and cannot be listed as not tried"
        );
        ensure!(
            seen.insert(key(title)),
            "'{title}' is listed twice as not tried"
        );
        let players = &item["players"];
        ensure!(
            players.is_null() || players.as_u64().is_some_and(|p| p >= 1),
            "players must be a positive integer or null"
        );
        let base = format!("game-{}", slug(title));
        let mut anchor = base.clone();
        let mut suffix = 2;
        while !used.insert(anchor.clone()) {
            anchor = format!("{base}-{suffix}");
            suffix += 1;
        }
        result.push(Entry{game:Cow::Owned(json!({"title":title,"label":"not-tried","summary":UNTRIED_REASON,"kind":"retail","players_max":players})),
            anchor,revisions:Vec::new(),places:Vec::new(),last_checked:None,edition_label:None});
    }
    Ok(result)
}
