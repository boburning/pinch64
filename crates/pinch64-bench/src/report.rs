// SPDX-License-Identifier: GPL-3.0-or-later

//! Shared checks for headless v2 evidence. Individual commands select their
//! own observations and choose whether a marker may end a run early.

use anyhow::{Result, anyhow, ensure};
use pinch64_artifacts::parse_json;
use serde_json::Value;

pub(crate) fn read(bytes: &[u8]) -> Result<Value> {
    let mut report = parse_json(bytes)?;
    ensure!(
        report["format"] == "pinch64-cartridge-run" && report["version"] == 2,
        "expected a version 2 cartridge run report"
    );
    let object = report.as_object_mut().unwrap();
    // A comparison can span different host and executable versions.
    object.remove("pinch64_version");
    object.remove("host");
    Ok(report)
}

#[derive(Clone, Copy)]
pub(crate) struct Progress {
    pub fields: usize,
    pub requests: usize,
    pub ticks: u64,
    pub halted: bool,
}

pub(crate) fn progress(report: &Value, requested: u32) -> Result<Progress> {
    const BOUNDARY: &str = "cartridge run did not reach its requested boundary";
    let rows = report["fields"]
        .as_array()
        .ok_or_else(|| anyhow!(BOUNDARY))?;
    let halted = !report["halt"].is_null();
    let marker = report["is_viewer"]["output_found"] == true;
    ensure!(
        report["requested_fields"] == requested
            && (1..=requested as usize).contains(&rows.len())
            && (marker || (rows.len() == requested as usize && !halted)),
        BOUNDARY
    );
    let mut fields = 0;
    let mut ticks = 0;
    for (n, row) in rows.iter().enumerate() {
        let index = n + 1;
        ensure!(
            row["index"] == index,
            "missing or invalid field record {index}"
        );
        let valid = if halted && index == rows.len() {
            row["outcome"] == "halted"
        } else {
            matches!(row["outcome"].as_str(), Some("field" | "no_field"))
        };
        ticks = row["ticks"]
            .as_u64()
            .filter(|next| valid && *next >= ticks)
            .ok_or_else(|| anyhow!("invalid outcome or guest clock at field request {index}"))?;
        fields += usize::from(row["outcome"] == "field");
    }
    ensure!(ticks != 0, "cartridge run made no guest-time progress");
    Ok(Progress {
        fields,
        requests: rows.len(),
        ticks,
        halted,
    })
}

/// Permit older v2 reports with only a last reply. A count greater than one
/// must also locate the first reply inside the same guest-tick interval.
pub(crate) fn check_poll(poll: &Value, start: u64, end: u64) -> Result<()> {
    let tick = |reply: &Value| -> Result<u64> {
        ensure!(
            reply["bytes"]
                .as_array()
                .is_some_and(|bytes| bytes.len() <= 4
                    && bytes
                        .iter()
                        .all(|byte| matches!(byte.as_u64(), Some(0..=255)))),
            "invalid controller reply or guest tick"
        );
        reply["guest_ticks"]
            .as_u64()
            .filter(|tick| (start..=end).contains(tick))
            .ok_or_else(|| anyhow!("invalid controller reply or guest tick"))
    };
    let last = tick(poll)?;
    if poll.get("count").is_none() && poll.get("first").is_none() {
        return Ok(());
    }
    let count = poll["count"].as_u64().unwrap_or(0);
    ensure!(
        count > 0
            && poll.get("first").is_some() == (count > 1)
            && (count == 1 || tick(&poll["first"])? <= last),
        "invalid controller poll count or ordering"
    );
    Ok(())
}

pub(crate) fn audio_frames(row: &Value) -> Result<u64> {
    let (frames, incomplete) = crate::route_audio::capture(row)?;
    ensure!(!incomplete, "incomplete per-request audio");
    Ok(frames)
}

/// Boot, audio and save evidence required by sweeps and poll replays.
pub(crate) fn check_summary(
    report: &Value,
    image: &str,
    expansion: bool,
    renderer: Option<&str>,
    requests: usize,
) -> Result<()> {
    use pinch64_artifacts::is_sha;
    let audio = &report["audio"];
    ensure!(
        report["cartridge_sha256"] == image
            && report["expansion_pak"] == expansion
            && report.get("wider_view").is_none()
            && report.get("halt") == Some(&Value::Null)
            && report.get("renderer") == Some(&serde_json::json!(renderer))
            && report.get("eeprom_activity").is_some()
            && report.get("save").is_some()
            && audio["incomplete"] == false
            && audio["frames"].is_u64()
            && report["fields"]
                .as_array()
                .is_some_and(|rows| rows.len() == requests),
        "incomplete or unexpected cartridge observations"
    );
    ensure!(
        is_sha(&report["input_sha256"])
            && is_sha(&report["state_digest"])
            && is_sha(&audio["pcm_sha256"]),
        "missing or invalid digest"
    );
    let save = &report["save"];
    if !save.is_null() {
        ensure!(
            matches!(save["kind"].as_str(), Some("eeprom" | "flashram" | "sram"))
                && matches!(save["bytes"].as_u64(), Some(1..))
                && save["busy"].is_boolean()
                && is_sha(&save["initial_sha256"])
                && is_sha(&save["final_sha256"])
                && save["changed"] == (save["initial_sha256"] != save["final_sha256"]),
            "invalid cartridge save evidence"
        );
    }
    let eeprom = &report["eeprom_activity"];
    if save["kind"] == "eeprom" {
        ensure!(
            ["writes_accepted", "writes_busy", "reads_busy"]
                .iter()
                .all(|name| eeprom[*name].is_u64()),
            "invalid EEPROM activity"
        );
    } else {
        ensure!(eeprom.is_null(), "unexpected EEPROM activity");
    }
    Ok(())
}
