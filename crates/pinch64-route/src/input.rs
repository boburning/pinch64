// SPDX-License-Identifier: GPL-3.0-or-later

//! Check exactly the evidence needed for a comparison. An action-only
//! comparison can read an old route without a timeline. Measuring in play
//! additionally needs a completed run with field and scanout records.

use crate::{request, scanout, timing, unsigned};
use anyhow::{Context, Result, anyhow, ensure};
use pinch64_artifacts::is_sha;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::ops::Range;

#[derive(Clone, Copy)]
pub struct Match {
    pub first: usize,
    pub last: usize,
    pub ticks: u64,
    pub distance: u32,
}

pub struct Action<'a> {
    pub name: &'a str,
    pub kind: &'a str,
    pub status: &'a str,
    pub armed: Option<usize>,
    pub hit: Option<Match>,
}

pub struct Route<'a> {
    pub program: &'a str,
    pub digest: &'a str,
    pub grid: &'a str,
    pub status: &'a str,
    pub actions: Vec<Action<'a>>,
    pub setup: Value,
    pub timing: Option<&'a Value>,
}

pub fn program(report: &Value) -> Result<&str> {
    ensure!(
        report["format"] == "pinch64-cartridge-run" && report["version"].as_u64() == Some(2),
        "not a version 2 cartridge run report"
    );
    ensure!(is_sha(&report["cartridge_sha256"]), "no cartridge SHA-256");
    ensure!(
        report.get("wider_view").is_none_or(|v| v == true),
        "invalid wider_view marker"
    );
    Ok(report["cartridge_sha256"].as_str().unwrap())
}

fn action(item: &Value) -> Result<Action<'_>> {
    ensure!(item.is_object(), "not an object");
    let name = item["name"].as_str().unwrap_or_default();
    ensure!(
        (1..=32).contains(&name.len())
            && name
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'_')),
        "invalid name"
    );
    let kind = item["kind"].as_str().unwrap_or_default();
    let status = item["status"].as_str().unwrap_or_default();
    ensure!(matches!(kind, "mark" | "wait"), "unknown kind");
    ensure!(
        matches!(status, "matched" | "pending" | "not_armed")
            || matches!((kind, status), ("mark", "missed") | ("wait", "timed_out")),
        "unknown status for its kind"
    );
    let armed = match item.get("armed_request").context("no armed_request")? {
        Value::Null => None,
        v => Some(request(v, "armed_request")?),
    };
    ensure!(
        armed.is_none() == (status == "not_armed"),
        "armed_request disagrees with the status"
    );
    let present = ["request", "ticks", "distance", "last_request"]
        .iter()
        .filter(|&&k| item.get(k).is_some())
        .count();
    let hit = if status == "matched" {
        ensure!(
            present == 4,
            "matched without request, ticks, distance and last_request"
        );
        let first = request(&item["request"], "request")?;
        let ticks = unsigned(&item["ticks"], u64::MAX, "ticks")?;
        let distance = unsigned(&item["distance"], u32::MAX.into(), "distance")? as u32;
        ensure!(Some(first) >= armed, "matched before it was armed");
        let last = request(&item["last_request"], "last_request")?;
        ensure!(last >= first, "last_request is before request");
        Some(Match {
            first,
            last,
            ticks,
            distance,
        })
    } else {
        ensure!(
            present == 0,
            "request, ticks, distance or last_request without a match"
        );
        None
    };
    Ok(Action {
        name,
        kind,
        status,
        armed,
        hit,
    })
}

fn grid_side(raw: &str) -> bool {
    !raw.starts_with('0')
        && raw.bytes().all(|b| b.is_ascii_digit())
        && matches!(raw.parse::<u8>(), Ok(1..=64))
}

pub fn route(report: &Value) -> Result<Route<'_>> {
    let program = program(report)?;
    let raw = &report["route"];
    ensure!(raw.is_object(), "no route: not the report of a --route run");
    ensure!(is_sha(&raw["sha256"]), "no route SHA-256");
    let digest = raw["sha256"].as_str().unwrap();
    let input = &report["input"];
    ensure!(
        input["source"] == "route" && input["route_sha256"] == digest,
        "the input is not the reported route"
    );
    let grid = raw["grid"].as_str().unwrap_or_default();
    ensure!(
        grid.split_once('x')
            .is_some_and(|(a, b)| grid_side(a) && grid_side(b)),
        "invalid route grid"
    );
    let status = raw["status"].as_str().unwrap_or_default();
    ensure!(
        matches!(
            status,
            "completed"
                | "wait_timed_out"
                | "mark_missed"
                | "budget_exhausted"
                | "halted"
                | "interrupted"
        ),
        "unknown route status"
    );
    let actions = raw["actions"]
        .as_array()
        .context("no route actions")?
        .iter()
        .enumerate()
        .map(|(index, v)| action(v).map_err(|e| anyhow!("action {}: {e}", index + 1)))
        .collect::<Result<Vec<_>>>()?;
    let mut seen = HashSet::new();
    ensure!(
        actions.iter().all(|a| seen.insert(a.name)),
        "an action name is listed twice"
    );
    let timing = timing::history(report)?;
    let matches = actions.iter().filter_map(|a| a.hit);
    if timing.is_some() {
        let rows = report["fields"].as_array().unwrap();
        ensure!(
            matches
                .into_iter()
                .all(|hit| hit.last < rows.len() && rows[hit.first]["ticks"] == hit.ticks),
            "matched action disagrees with the timing history"
        );
    } else {
        // No reset history exists for these older records.
        let mut seen: Vec<_> = matches.map(|m| (m.first, m.ticks)).collect();
        seen.sort_unstable();
        ensure!(
            seen.windows(2)
                .all(|w| w[0].1 <= w[1].1 && (w[0].0 != w[1].0 || w[0].1 == w[1].1)),
            "the ticks of the matched actions do not follow their requests"
        );
    }
    check_run(status, &actions)?;
    Ok(Route {
        program,
        digest,
        grid,
        status,
        actions,
        setup: setup(report),
        timing,
    })
}

/// A wait advances to a new segment only after its final matching request.
fn check_run(status: &str, actions: &[Action]) -> Result<()> {
    let mut start = 0;
    let mut over = false;
    for (index, a) in actions.iter().enumerate() {
        if over {
            ensure!(
                a.status == "not_armed",
                "action {}: armed after a wait that did not match",
                index + 1
            );
            continue;
        }
        ensure!(
            a.armed.is_none_or(|armed| armed as u64 >= start),
            "action {}: armed before the wait before it was over",
            index + 1
        );
        if a.kind == "wait" {
            if let Some(hit) = a.hit {
                start = hit.last as u64 + 1;
            } else {
                over = true;
            }
        }
    }
    let any = |status: &str| actions.iter().any(|a| a.status == status);
    let agree = match status {
        "completed" | "mark_missed" => {
            !over && !any("pending") && any("missed") == (status == "mark_missed")
        }
        "halted" => true,
        _ => any("timed_out") == (status == "wait_timed_out"),
    };
    ensure!(agree, "the route status disagrees with its actions");
    Ok(())
}

pub fn action_pairs(a: &Route, b: &Route, same_actions: bool) -> Result<()> {
    ensure!(
        a.digest == b.digest || same_actions,
        "the reports name different route files"
    );
    ensure!(
        a.program == b.program,
        "the reports name different cartridge images"
    );
    ensure!(a.grid == b.grid, "the reports name different grids");
    ensure!(
        a.actions
            .iter()
            .map(|v| v.name)
            .eq(b.actions.iter().map(|v| v.name)),
        "the reports list different action names, or in a different order"
    );
    ensure!(
        a.actions
            .iter()
            .zip(&b.actions)
            .all(|(a, b)| a.kind == b.kind),
        "an action has a different kind in each report"
    );
    Ok(())
}

pub fn timeline(report: &Value) -> Result<&[Value]> {
    let budget = request(&report["requested_fields"], "field budget")?;
    let rows = report["fields"]
        .as_array()
        .filter(|list| !list.is_empty() && list.len() <= budget)
        .context("invalid field count")?;
    let mut previous = None;
    for (index, row) in rows.iter().enumerate() {
        ensure!(
            row["index"].as_u64() == Some(index as u64 + 1)
                && matches!(row["outcome"].as_str(), Some("field" | "no_field")),
            "missing or invalid request"
        );
        let ticks = unsigned(&row["ticks"], u64::MAX, "guest ticks")?;
        ensure!(
            previous.is_none_or(|before| ticks > before),
            "guest ticks must advance"
        );
        previous = Some(ticks);
    }
    Ok(rows)
}

fn check_match(rows: &[Value], hit: Match) -> Result<()> {
    ensure!(
        hit.last < rows.len() && rows[hit.first]["ticks"] == hit.ticks,
        "a match disagrees with the recorded requests"
    );
    Ok(())
}

pub struct Measurement<'a, const N: usize> {
    pub route: Route<'a>,
    pub rows: &'a [Value],
    pub first: [usize; N],
}

pub fn measurement<'a, const N: usize>(
    report: &'a Value,
    names: [&str; N],
) -> Result<Measurement<'a, N>> {
    let route = route(report)?;
    ensure!(
        route.status == "completed" && report.get("halt") == Some(&Value::Null),
        "need a completed route without a halt"
    );
    let rows = timeline(report)?;
    let mut first = [0; N];
    for (target, name) in first.iter_mut().zip(names) {
        let (action, hit) = route
            .actions
            .iter()
            .find(|a| a.name == name)
            .and_then(|a| Some((a, a.hit?)))
            .context("each named action must have matched")?;
        ensure!(
            action.armed != Some(hit.first),
            "an endpoint matched at arming"
        );
        check_match(rows, hit)?;
        for row in &rows[hit.first..=hit.last] {
            scanout(row)?;
        }
        *target = hit.first;
    }
    Ok(Measurement { route, rows, first })
}

pub fn launch_valid(report: &Value) -> bool {
    report["renderer"].as_str().is_some_and(|s| !s.is_empty())
        && report["expansion_pak"].is_boolean()
        && report
            .get("render_scale")
            .is_none_or(|s| matches!(s.as_u64(), Some(1 | 2)))
        && report.get("buffered_eeprom").is_none_or(Value::is_boolean)
}

pub fn play_window<'a>(
    report: &'a Value,
    align: &str,
    skip: u32,
    fields: u32,
) -> Result<(Route<'a>, Range<usize>)> {
    ensure!(fields > 0, "need at least one field");
    let Measurement {
        route,
        rows,
        first: [anchor],
    } = measurement(report, [align])?;
    ensure!(launch_valid(report), "invalid launch settings");
    let start = anchor as u64 + 1 + u64::from(skip);
    let stop = start + u64::from(fields);
    ensure!(
        stop <= rows.len() as u64,
        "not enough requests after alignment"
    );
    for hit in route.actions.iter().filter_map(|a| a.hit) {
        check_match(rows, hit)?;
        scanout(&rows[hit.first])?;
        scanout(&rows[hit.last])?;
    }
    ensure!(
        rows[anchor + 1..stop as usize]
            .iter()
            .all(|row| row["outcome"] == "field"),
        "missing field between alignment and the end of the span"
    );
    Ok((route, start as usize..stop as usize))
}

/// Keep a stable reporting order independent of map implementation. Values
/// are compared only. The public side of a comparison exposes their count.
pub const SETTINGS: [&str; 17] = [
    "expansion_pak",
    "buffered_eeprom",
    "render_scale",
    "vi_gamma_dither",
    "wider_view",
    "renderer",
    "cheats",
    "patches",
    "save",
    "paks",
    "disk_drive",
    "disk",
    "mouse",
    "sd_card",
    "voice_unit",
    "snap_station",
    "is_viewer",
];

pub fn setup(report: &Value) -> Value {
    fn parts(value: &Value, keys: &[&str]) -> Value {
        if !value.is_object() {
            return value.clone();
        }
        Value::Object(
            keys.iter()
                .map(|&k| (k.to_owned(), value[k].clone()))
                .collect(),
        )
    }
    let mut settings = json!({});
    for key in SETTINGS {
        let value = &report[key];
        settings[key] = match key {
            "buffered_eeprom" if report.get(key).is_none() => json!(false),
            "render_scale" if report.get(key).is_none() => json!(1),
            "vi_gamma_dither" => json!(value != false),
            "cheats" => parts(value, &["sha256"]),
            "save" => parts(value, &["kind", "bytes", "initial_sha256"]),
            "paks" if value.is_array() => Value::Array(
                value
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| {
                        parts(
                            v,
                            &["kind", "initial_sha256", "rom_sha256", "initial_ram_sha256"],
                        )
                    })
                    .collect(),
            ),
            "disk" => parts(value, &["inserted"]),
            "sd_card" | "voice_unit" | "snap_station" | "is_viewer" => {
                json!(report.get(key).is_some())
            }
            _ => value.clone(),
        };
    }
    settings
}
