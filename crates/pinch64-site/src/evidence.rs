// SPDX-License-Identifier: GPL-3.0-or-later

//! A verdict is derived from the checks of one platform and one edition.
//! Validate the complete observation graph before joining any labels into
//! the reviewed inventory. Never count a survey as a player qualification.

use crate::labels::{ending, kind, modified, preparation, saving};
use crate::source::{Fields, Tested, commit, fold, https_url, member, sequence, tested, text};
use anyhow::{Context, Result, bail, ensure};
use pinch64_artifacts::is_sha;
use regex::Regex;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

type Known<'a> = HashMap<&'a str, &'a Value>;

fn candidate(item: &Value) -> bool {
    matches!(item.s("level"), "Playable" | "Verified through completion")
        && item.s("outcome") == "passed"
}

fn nullable(item: &Value, key: &str) -> Result<()> {
    let val = member(item, key)?;
    if !val.is_null() {
        text(val, key)?;
    }
    Ok(())
}

fn observations(revisions: &[Value]) -> Result<()> {
    let identifier = Regex::new(r"^[A-Za-z0-9][A-Za-z0-9_.-]*$")?;
    let mut ids = HashSet::new();
    let mut digests = HashSet::new();
    let mut comparisons = Vec::new();
    for revision in revisions {
        text(&revision["title"], "revision.title")?;
        for key in ["revision", "region", "image", "save_board"] {
            nullable(revision, key)?;
        }
        let sha = member(revision, "sha256")?;
        if !sha.is_null() {
            ensure!(is_sha(sha), "revision.sha256 must be a SHA-256 or null");
            ensure!(
                digests.insert(revision.s("sha256")),
                "Repeated SHA-256. Group observations of the same image together"
            );
        }
        if revision.s("image").starts_with("https:") {
            https_url(&revision["image"], "revision.image")?;
        }
        for item in sequence(&revision["observations"], "observations")? {
            let id = text(&item["id"], "observation.id")?;
            ensure!(
                identifier.is_match(id) && ids.insert(id),
                "invalid or duplicate observation ID: {id}"
            );
            for key in [
                "origin", "host", "adapter", "cpu", "setup", "scenario", "result", "limits",
                "level",
            ] {
                nullable(item, key).context(id.to_owned())?;
            }
            let build = member(item, "build")?;
            ensure!(
                build.is_null() || commit(item.s("build")),
                "{id}.build must be an exact commit SHA or null"
            );
            ensure!(
                item["level"].is_null()
                    || matches!(
                        item.s("level"),
                        "Boots"
                            | "Title/menu"
                            | "Gameplay demonstrated"
                            | "Playable"
                            | "Verified through completion"
                    ),
                "{id}.level must be a recognized evidence level or null"
            );
            text(&item["outcome"], "outcome")?;
            if candidate(item) {
                ensure!(
                    !id.starts_with("survey-"),
                    "{id} cannot supply player qualification from a survey"
                );
                ensure!(
                    item.has("platform"),
                    "{id} needs a platform for player qualification"
                );
            }
            let memory = member(item, "rdram_mib")?;
            ensure!(
                memory.is_null() || memory.as_u64().is_some_and(|n| n > 0),
                "{id}.rdram_mib must be a positive integer or null"
            );
            for url in sequence(&item["evidence"], "evidence")? {
                https_url(url, "evidence")?;
            }
            if !item["compared_with"].is_null() {
                comparisons.push((id, text(&item["compared_with"], "compared_with")?));
            }
            if !item["tested_at"].is_null() {
                Tested::parse(text(&item["tested_at"], "tested_at")?)
                    .with_context(|| format!("{id}.tested_at"))?;
            }
            if item.has("platform") {
                text(&item["platform"], "platform")?;
            }
            ensure!(
                !item.has("default_settings") || item["default_settings"].is_boolean(),
                "{id}.default_settings must be true or false"
            );
        }
    }
    for (id, other) in comparisons {
        ensure!(
            id != other && ids.contains(other),
            "{id}.compared_with must name a different existing observation"
        );
    }
    Ok(())
}

fn sources<'a>(record: &'a Value, known: &Known) -> Result<Vec<&'a str>> {
    let items = sequence(&record["sources"], "sources")?;
    ensure!(
        !items.is_empty(),
        "sources must name at least one observation"
    );
    items
        .iter()
        .map(|item| {
            let id = text(item, "source ID")?;
            ensure!(
                known.contains_key(id),
                "{id} is not an observation of this game"
            );
            Ok(id)
        })
        .collect()
}
fn cites(record: &Value, id: &str) -> bool {
    record.list("sources").iter().any(|v| v == id)
}

fn qualifying(item: &Value, name: &str) -> Result<Option<&'static str>> {
    if !candidate(item)
        || item.s("platform") != name
        || item.s("build").is_empty()
        || item.s("host").is_empty()
        || item.list("evidence").is_empty()
        || item.s("adapter").is_empty()
        || item.s("adapter").to_ascii_lowercase().contains("headless")
    {
        return Ok(None);
    }
    if item.s("level") == "Verified through completion" {
        return Ok(Some("played-to-end"));
    }
    let default = item["default_settings"]
        .as_bool()
        .with_context(|| format!("{} must say whether it used default_settings", item.s("id")))?;
    Ok(Some(if default {
        "playable"
    } else {
        "playable-with-setting"
    }))
}

/// Only a check that supports this verdict may supply its date or build.
pub fn supports(note: &Value, item: &Value) -> bool {
    match note.s("label") {
        "early-test" => true,
        "known-problem" => item.s("outcome") == "failed",
        code => qualifying(item, note.s("name")).expect("validated qualification") == Some(code),
    }
}

fn best(labels: &HashSet<&'static str>) -> &'static str {
    [
        "playable",
        "playable-with-setting",
        "played-to-end",
        "known-problem",
    ]
    .into_iter()
    .find(|label| labels.contains(label))
    .unwrap_or("early-test")
}

/// A later workaround cannot clear a failure on default settings. Compare
/// the whole claim and inspect uncited failures of the same scenario too.
fn rechecks<'a>(
    game: &Value,
    note: &Value,
    good: &[&Value],
    edition: impl Iterator<Item = &'a Value>,
) -> Result<()> {
    let name = note.s("name");
    for failure in edition {
        let key = failure.s("id");
        if key.starts_with("survey-")
            || !matches!(failure.s("outcome"), "failed" | "timed out" | "timeout")
        {
            continue;
        }
        let cited = cites(note, key);
        for item in good {
            let id = item.s("id");
            let linked = failure.s("compared_with") == id || item.s("compared_with") == key;
            let same = (cited || failure.s("platform") == name)
                && !failure.s("scenario").is_empty()
                && failure["scenario"] == item["scenario"];
            if !linked && !same {
                continue;
            }
            if let Some(when) = tested(failure)
                && good.iter().any(|newer| {
                    tested(newer).is_some_and(|new| when.before(new))
                        && [
                            "scenario",
                            "level",
                            "default_settings",
                            "setup",
                            "adapter",
                            "rdram_mib",
                            "cpu",
                            "host",
                        ]
                        .iter()
                        .all(|&field| newer[field] == item[field])
                })
            {
                continue;
            }
            if cited
                && game.list("before_you_start").iter().any(|n| {
                    matches!(n.s("kind"), "setting" | "caution") && cites(n, key) && cites(n, id)
                })
            {
                continue;
            }
            bail!(
                "{key} conflicts with {id} on {name}. Review the problem or cite both checks in a setting or caution."
            );
        }
    }
    Ok(())
}

fn platform_label<'a>(
    game: &Value,
    note: &Value,
    known: &Known,
    edition: impl Iterator<Item = &'a Value>,
) -> Result<&'static str> {
    let (name, game_id) = (note.s("name"), game.s("id"));
    let mut labels = HashSet::new();
    let mut good = Vec::new();
    let mut failures = Vec::new();
    for key in note.list("sources") {
        let id = key.as_str().unwrap();
        let item = known[id];
        if item.s("outcome") == "failed" {
            failures.push(item);
        }
        let Some(code) = qualifying(item, name)? else {
            continue;
        };
        labels.insert(code);
        good.push(item);
        ensure!(
            cites(game, id),
            "{game_id} must cite {id} in its summary sources"
        );
        if code == "played-to-end" {
            ensure!(
                game["ending"].s("state") == "reached" && cites(&game["ending"], id),
                "{game_id} must cite {id} for a reached ending"
            );
            continue;
        }
        ensure!(
            cites(&game["players"], id),
            "{game_id} must cite {id} for players"
        );
        let state = game["saving"].s("state");
        let saved = matches!(state, "works" | "not-applicable")
            || (code == "playable-with-setting" && state == "with-setting");
        ensure!(
            cites(&game["saving"], id) && saved,
            "{game_id} must cite {id} for a working save, or for nothing to save"
        );
        if code == "playable-with-setting" {
            ensure!(
                game.list("before_you_start")
                    .iter()
                    .any(|p| p.s("kind") == "setting" && cites(p, id)),
                "{game_id} must cite {id} for the setting under before_you_start"
            );
        }
    }
    if note.has("problem") {
        ensure!(
            !failures.is_empty(),
            "{game_id} marks a problem on {name} without citing a failed observation"
        );
        for item in &good {
            ensure!(
                tested(item).is_some(),
                "{game_id} marks a problem on {name}, so {} needs tested_at",
                item.s("id")
            );
        }
        ensure!(
            good.is_empty()
                || failures
                    .iter()
                    .any(|item| tested(item).is_some_and(|when| good
                        .iter()
                        .all(|check| !when.before(tested(check).unwrap())))),
            "{game_id} marks a problem on {name} older than its newest qualifying record, judge it again"
        );
        return Ok("known-problem");
    }
    if !good.is_empty() {
        rechecks(game, note, &good, edition)?;
    }
    Ok(best(&labels))
}

fn validate_answers(game: &Value, known: &Known, revisions: &[Value]) -> Result<()> {
    let kind = game.s("kind");
    for key in ["title", "summary", "answer"] {
        text(&game[key], key)?;
    }
    ensure!(
        !game.has("label"),
        "game.label is derived from the records, remove it"
    );
    sources(game, known)?;
    ensure!(
        game.has("players") || kind == "test program",
        "players is required for a game"
    );
    if let Some(players) = game.get("players") {
        let minimum = u64::from(!modified(kind) || known.values().any(|item| candidate(item)));
        let checked = players["checked"]
            .as_u64()
            .filter(|n| *n >= minimum)
            .with_context(|| format!("players.checked must be an integer of at least {minimum}"))?;
        ensure!(
            players["max"].is_null()
                || players["max"].as_u64().is_some_and(|n| n >= checked.max(1)),
            "players.max must be null or a positive integer at least as large as the checked count"
        );
        text(&players["note"], "players.note")?;
        ensure!(
            sources(players, known)?
                .iter()
                .all(|id| !id.starts_with("survey-")),
            "players cannot use a survey as evidence"
        );
    }
    for key in ["saving", "ending"] {
        let answer = &game[key];
        let state = answer.s("state");
        ensure!(
            if key == "saving" {
                saving(state).is_some()
            } else {
                ending(state).is_some()
            },
            "invalid {key}.state"
        );
        text(&answer["note"], "note")?;
        let ids = sources(answer, known)?;
        if matches!(state, "works" | "with-setting" | "reached") {
            ensure!(
                ids.iter()
                    .any(|&id| !id.starts_with("survey-") && known[id].s("outcome") == "passed"),
                "{key} claims {state} without a passed observation"
            );
        }
    }
    if let Some(items) = game.get("before_you_start") {
        for item in sequence(items, "before_you_start")? {
            ensure!(
                preparation(item.s("kind")).is_some(),
                "unrecognized preparation kind"
            );
            text(&item["title"], "preparation.title")?;
            text(&item["body"], "preparation.body")?;
            sources(item, known)?;
        }
    }
    match game["saving"].s("state") {
        "with-setting" => ensure!(
            game.list("before_you_start")
                .iter()
                .any(|p| p.s("kind") == "setting"),
            "saving needs the setting under before_you_start"
        ),
        "not-applicable" => ensure!(
            !revisions
                .iter()
                .any(|r| r["game"] == game["id"] && !r["save_board"].is_null()),
            "game has an edition with a save_board, so saving can't be not-applicable"
        ),
        _ => {}
    }
    Ok(())
}

fn validate_game(
    game: &mut Value,
    known: &Known,
    revision_of: &HashMap<&str, usize>,
    revisions: &[Value],
) -> Result<()> {
    ensure!(!known.is_empty(), "game has no revision entry");
    validate_answers(game, known, revisions)?;
    let platforms = sequence(&game["platforms"], "platforms")?;
    ensure!(
        !platforms.is_empty(),
        "platforms must name where it was tried"
    );
    let mut scopes = HashSet::new();
    // Resolve legacy citations first. Otherwise platform order would change
    // whether an unscoped conflicting check is considered for this edition.
    let mut platform_of: HashMap<_, _> = known
        .iter()
        .filter_map(|(&id, item)| item["platform"].as_str().map(|name| (id, name)))
        .collect();
    for note in platforms {
        let name = text(&note["name"], "platform.name")?;
        ensure!(
            !note.has("label"),
            "platform label is derived from the records, remove it"
        );
        ensure!(
            !note.has("problem") || note["problem"] == true,
            "platform problem must be true when present"
        );
        text(&note["note"], "platform.note")?;
        let keys = sources(note, known)?;
        let index = revision_of[keys[0]];
        ensure!(
            scopes.insert((name, index)),
            "lists platform '{name}' twice for the same edition"
        );
        for id in keys {
            ensure!(
                revision_of[id] == index,
                "must split '{name}' notes by edition"
            );
            ensure!(
                !id.starts_with("survey-") && *platform_of.entry(id).or_insert(name) == name,
                "cannot use {id} as evidence for platform '{name}'"
            );
        }
    }
    let mut labels = Vec::new();
    let mut verified_ending = false;
    for note in platforms {
        let name = note.s("name");
        let index = revision_of[note["sources"][0].as_str().unwrap()];
        let edition = revisions[index].list("observations").iter().filter(|item| {
            platform_of
                .get(item.s("id"))
                .is_none_or(|&place| place == name)
        });
        labels.push(platform_label(game, note, known, edition)?);
        for source in note.list("sources") {
            let id = source.as_str().unwrap();
            if cites(&game["ending"], id) && qualifying(known[id], name)? == Some("played-to-end") {
                verified_ending = true;
            }
        }
    }
    ensure!(
        game["ending"].s("state") != "reached" || verified_ending,
        "game needs verified completion evidence for its ending"
    );
    for (&id, item) in known {
        let place = item.s("platform");
        if !place.is_empty() && qualifying(item, place)?.is_some() {
            ensure!(
                platforms
                    .iter()
                    .any(|p| p.s("name") == place && cites(p, id)),
                "must list {id} under platform '{place}'"
            );
        }
    }
    game["label"] = best(&labels.iter().copied().collect()).into();
    for (note, label) in game["platforms"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .zip(labels)
    {
        note["label"] = label.into();
    }
    Ok(())
}

fn validate_games(games: &mut [Value], revisions: &[Value]) -> Result<()> {
    let pattern = Regex::new("^[a-z0-9]+(?:-[a-z0-9]+)*$")?;
    let mut by_id = HashMap::new();
    for (index, game) in games.iter().enumerate() {
        let id = text(&game["id"], "game.id")?;
        ensure!(
            pattern.is_match(id) && !id.starts_with("record-") && by_id.insert(id, index).is_none(),
            "invalid, reserved or duplicate game ID: {id}"
        );
        ensure!(
            kind(game.s("kind")).is_some(),
            "game {id}.kind is not recognized"
        );
    }
    let mut owned = vec![Known::new(); games.len()];
    let mut revision_of = HashMap::new();
    let mut modified_editions = HashSet::new();
    for (index, rev) in revisions.iter().enumerate() {
        if !rev.has("game") {
            ensure!(
                !rev.has("edition") && !rev.has("edition_note"),
                "edition and edition_note require a game"
            );
            continue;
        }
        let id = text(&rev["game"], "revision.game")?;
        let game = *by_id
            .get(id)
            .with_context(|| format!("revision names unknown game '{id}'"))?;
        let edition = text(&rev["edition"], "revision.edition")?;
        let modified = modified(games[game].s("kind"));
        if modified {
            ensure!(
                !rev["sha256"].is_null(),
                "revision needs the modified output SHA-256"
            );
            text(&rev["revision"], "revision.revision")?;
            https_url(&rev["image"], "revision.image")?;
            ensure!(
                modified_editions.insert((id, fold(edition))),
                "revision needs a distinct edition name for {id}"
            );
            let checks = rev.list("observations");
            ensure!(
                !checks.is_empty() && checks.iter().all(|c| !c.s("id").starts_with("survey-")),
                "revision needs manual observations for modified software"
            );
        }
        if modified || rev.has("edition_note") {
            text(&rev["edition_note"], "revision.edition_note")?;
        }
        for item in rev.list("observations") {
            owned[game].insert(item.s("id"), item);
            revision_of.insert(item.s("id"), index);
        }
    }
    for (game, known) in games.iter_mut().zip(owned) {
        validate_game(game, &known, &revision_of, revisions)
            .with_context(|| format!("game {}", game.s("id")))?;
    }
    Ok(())
}

pub fn validate_inventory(value: &mut Value) -> Result<()> {
    ensure!(
        value["version"].as_u64() == Some(1),
        "compatibility inventory must use version 1"
    );
    let revisions = sequence(&value["revisions"], "revisions")?;
    observations(revisions)?;
    // Commit derived labels only after the entire inventory qualifies.
    let mut games = match value.get("games") {
        Some(raw) => sequence(raw, "games")?.to_vec(),
        None => Vec::new(),
    };
    validate_games(&mut games, revisions)?;
    if value.has("games") {
        value["games"] = Value::Array(games);
    }
    Ok(())
}
