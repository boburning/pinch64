// SPDX-License-Identifier: GPL-3.0-or-later

//! Bind two committed snapshots to the selected prefixes of one rendered
//! route. Only the later snapshot should reach the progress mark on two
//! otherwise identical cold Exact boots.

mod boot;

use crate::{input, timing};
use anyhow::{Context, Result, ensure};
use pinch64_artifacts::{digest, is_sha};
use serde_json::{Value, json};

// CONTROLLER_PAK_BYTES in pinch64-core/src/m1/si/controller_pak.rs.
const PAK_BYTES: usize = 32768;

fn consistent(record: &Value) -> bool {
    is_sha(&record["initial_sha256"])
        && is_sha(&record["final_sha256"])
        && record["changed"].as_bool() == Some(record["initial_sha256"] != record["final_sha256"])
}

fn board(report: &Value) -> Result<&Value> {
    let save = &report["save"];
    // Exact boards in pinch64-core/src/{cartridge,flash}.rs.
    let valid = matches!(
        (save["kind"].as_str(), save["bytes"].as_u64()),
        (Some("eeprom"), Some(512 | 2048))
            | (Some("sram"), Some(32768 | 98304 | 131072))
            | (Some("flashram"), Some(131072))
    );
    ensure!(
        valid
            && consistent(save)
            && save["busy"].is_boolean()
            && report["save_written"].is_boolean(),
        "invalid cartridge save record"
    );
    Ok(save)
}

fn carried(report: &Value, pak: Option<u8>) -> Result<&Value> {
    let Some(port) = pak else {
        return board(report);
    };
    let record = report["paks"]
        .as_array()
        .filter(|p| p.len() == 4)
        .map(|p| &p[usize::from(port - 1)])
        .filter(|r| r["kind"] == "controller")
        .context("need a Controller Pak in the chosen port")?;
    ensure!(
        consistent(record) && record.get("written").is_none_or(Value::is_boolean),
        "invalid Controller Pak record"
    );
    Ok(record)
}

/// Every launch setting is shared except the bytes of exactly one medium.
fn setup(report: &Value, pak: Option<u8>) -> Result<Value> {
    let program = input::program(report)?;
    let excluded = [
        "state",
        "roundtrip",
        "pak_changes",
        "disk_changes",
        "memory_objective",
        "verify_trace",
        "movie",
        "movie_out",
        "is_viewer",
        "sd_card",
        "disk_drive",
        "disk",
        "snap_station",
    ];
    ensure!(
        input::launch_valid(report)
            && report.get("halt") == Some(&Value::Null)
            && excluded.iter().all(|key| report.get(*key).is_none()),
        "need an uninterrupted rendered boot compatible with the resolved script"
    );
    let mut settings = input::setup(report);
    if let Some(voice) = report.get("voice_unit") {
        ensure!(
            voice["said"].as_array().is_some_and(Vec::is_empty)
                && matches!(voice["port"].as_u64(), Some(2..=4)),
            "invalid voice unit or extra input"
        );
        settings["voice_unit"] = voice["port"].clone();
    }
    let record = carried(report, pak)?;
    if let Some(port) = pak {
        settings["paks"][usize::from(port - 1)] = json!("carried");
        // A cartridge save is now other storage. Its initial bytes matter.
        if !report["save"].is_null() {
            board(report)?;
        }
    } else {
        settings["save"] = json!([record["kind"], record["bytes"]]);
    }
    settings["program"] = json!(program);
    Ok(settings)
}

/// The prefix can end before the play run switched to fast timing.
fn through_request(mut history: Value, request: usize) -> Value {
    history["effective"]
        .as_array_mut()
        .unwrap()
        .retain(|event| event["request"].as_u64().unwrap() <= request as u64);
    history
}

fn engine(report: &Value, through: Option<usize>) -> Result<Value> {
    ensure!(
        report.get("execution").is_none_or(Value::is_object)
            && report
                .get("rsp_blocks")
                .is_none_or(|r| r["enabled"].is_boolean()),
        "invalid execution record"
    );
    let timing = match (timing::history(report)?, through) {
        (None, _) => json!([report["timing_contract"], report["engine"]]),
        (Some(history), None) => history.clone(),
        (Some(history), Some(request)) => through_request(history.clone(), request),
    };
    Ok(json!([
        timing,
        report["execution"]["engine"],
        report["rsp_blocks"]["enabled"],
        report["host"],
        report["pinch64_version"],
        report["renderer_profile"]
    ]))
}

fn replay(
    play: &Value,
    settings: &Value,
    report: Value,
    script: &Value,
    request: usize,
    pak: Option<u8>,
) -> Result<String> {
    let launch = setup(&report, pak)?;
    let record = carried(&report, pak)?;
    let original = carried(play, pak)?;
    ensure!(
        launch == *settings
            && engine(&report, None)? == engine(play, Some(request))?
            && record["initial_sha256"] == original["initial_sha256"],
        "replay launch differs from the route"
    );
    ensure!(
        report["input"]["source"] == "script"
            && report["input"]["script_sha256"] == *script
            && report.get("route").is_none(),
        "replay did not use the resolved script"
    );
    let rows = input::timeline(&report)?;
    ensure!(
        rows.len() == request + 1 && report["requested_fields"] == rows.len(),
        "replay must end on the selected request"
    );
    let played = play["fields"].as_array().unwrap();
    ensure!(
        rows == &played[..=request],
        "replay observations differ from the route"
    );
    let differs = if pak.is_some() {
        // Export adds `written`. A Pak has no programming time.
        ensure!(
            record["written"] == true,
            "need a written Controller Pak at each boundary"
        );
        record["final_sha256"] != original["final_sha256"]
    } else {
        ensure!(
            report["save_written"] == true && record["busy"] == false,
            "need a completed save export at each boundary"
        );
        record != original
    };
    if rows.len() == played.len() {
        ensure!(
            !differs
                && is_sha(&play["state_digest"])
                && report["state_digest"] == play["state_digest"],
            "full replay disagrees with the final save or state"
        );
    }
    Ok(record["final_sha256"].as_str().unwrap().to_owned())
}

struct Snapshots {
    settings: Value,
    initial: String,
    before: String,
    earned: String,
    timing: Option<Value>,
}

fn snapshots(
    next: &mut impl FnMut() -> Result<Value>,
    start: &str,
    end: &str,
    pak: Option<u8>,
) -> Result<Snapshots> {
    let play = next()?;
    let settings = setup(&play, pak)?;
    let input::Measurement {
        route,
        rows,
        first: [first, last],
    } = input::measurement(&play, [start, end])?;
    ensure!(first < last, "the start must match before the end");
    let script = &play["route"]["script_out"];
    ensure!(
        script["written"] == true && script["requests"] == rows.len() && is_sha(&script["sha256"]),
        "need the route's complete resolved script"
    );
    let initial = carried(&play, pak)?["initial_sha256"]
        .as_str()
        .unwrap()
        .to_owned();
    let before = replay(&play, &settings, next()?, &script["sha256"], first, pak)?;
    let earned = replay(&play, &settings, next()?, &script["sha256"], last, pak)?;
    let timing = route
        .timing
        .map(|history| through_request(history.clone(), last));
    Ok(Snapshots {
        settings,
        initial,
        before,
        earned,
        timing,
    })
}

/// Load play, before, after, control, reload in order. Keep at most play
/// and one replay, then just the two cold boots, live at any given time.
pub fn compare(
    reports: impl IntoIterator<Item = Result<Value>>,
    start: &str,
    end: &str,
    resume: &str,
    pak: Option<u8>,
) -> Result<Value> {
    ensure!(
        pak.is_none_or(|p| (1..=4).contains(&p)),
        "the Controller Pak port is 1 to 4"
    );
    let mut reports = reports.into_iter();
    let mut next = || reports.next().context("need five reports")?;
    let Snapshots {
        settings,
        initial,
        before,
        earned,
        timing,
    } = snapshots(&mut next, start, end, pak)?;
    let control = next()?;
    let reload = next()?;
    ensure!(reports.next().is_none(), "need five reports");
    let old = boot::read(&control, &settings, &before, resume, pak)?;
    let new = boot::read(&reload, &settings, &earned, resume, pak)?;
    input::action_pairs(&old.route, &new.route, false)?;
    ensure!(
        engine(&control, None)? == engine(&reload, None)?
            && old.pictures.len() == new.pictures.len()
            && old.armed == new.armed
            && control["input_sha256"] == reload["input_sha256"],
        "cold boots differ in engine, span, arming or controller input"
    );

    // A player's new card is zeroed. Neither zero nor FF has the ID block
    // a Controller Pak note needs (valid_id in pak_space.rs).
    let size = if pak.is_some() {
        PAK_BYTES
    } else {
        settings["save"][1].as_u64().unwrap() as usize
    };
    let erased =
        earned == digest(&vec![0xff; size]) || pak.is_some() && earned == digest(&[0; PAK_BYTES]);
    let mut failures = Vec::new();
    if before == earned {
        failures.push("unchanged");
    }
    if initial == earned {
        failures.push("same_as_boot");
    }
    if erased {
        failures.push("erased");
    }
    if old.hit.is_some() {
        failures.push("control_matched");
    }
    if new.hit.is_none() {
        failures.push("reload_missed");
    }
    if failures.is_empty() {
        boot::check_hold(&old, &new)?;
    }
    let verdict = if failures.is_empty() { "pass" } else { "fail" };
    Ok(json!({"format":"pinch64-route-save","version":1,
        "timing":timing::compare(timing.as_ref(),new.route.timing),"verdict":verdict,"failures":failures}))
}
