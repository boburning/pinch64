// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use pinch64_artifacts::timing::profile_name;

pub(super) const SLINT: &str = "pinch64-slint-player";
const QT: &str = "pinch64-qt-player";
pub(super) const EEPROM: &str = "writes_accepted writes_busy reads_busy";

pub(super) type Counts = BTreeMap<&'static str, u64>;

pub(super) fn required<'a>(section: &'a Value, name: &str) -> Result<&'a Value> {
    section.get(name).with_context(|| format!("missing {name}"))
}

pub(super) fn counter(section: &Value, name: &str) -> Result<u64> {
    required(section, name)?
        .as_u64()
        .filter(|&n| i64::try_from(n).is_ok())
        .with_context(|| format!("invalid counter {name}"))
}

pub(super) fn counters(section: &Value, names: &'static str) -> Result<Counts> {
    names
        .split_ascii_whitespace()
        .map(|key| Ok((key, counter(section, key)?)))
        .collect()
}

fn text<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .with_context(|| format!("missing {key}"))
}

fn timing(session: &Value) -> Result<Value> {
    let Some(timing) = session.get("timing") else {
        // Older reports can only compare with other unversioned reports.
        return Ok(Value::Null);
    };
    ensure!(
        timing
            .as_object()
            .is_some_and(|m| m.len() == 3 && m.contains_key("last_restore")),
        "invalid timing observation"
    );
    fn check<'a>(profile: &'a Value, seen: &mut BTreeMap<&'a str, &'a Value>) -> Result<&'a str> {
        let name = profile_name(profile)?;
        ensure!(
            *seen.entry(name).or_insert(profile) == profile,
            "inconsistent timing profile versions"
        );
        Ok(name)
    }
    let mut seen = BTreeMap::new();
    let requested = check(&timing["requested"], &mut seen)?;
    let running = check(&timing["running"], &mut seen)?;
    let restored = &timing["last_restore"];
    let reason = text(session, "timing_reason")?;
    ensure!(
        session["timing_contract"] == running
            // Older players gave `room` as the reason of every room.
            && matches!(reason, "room" | "developer" | "default" | "not_switched")
            && (reason == "not_switched") == (requested != running)
            && (reason != "room" || (running == "exact" && restored.is_null())),
        "inconsistent timing observation"
    );
    if !restored.is_null() {
        ensure!(
            restored.as_object().is_some_and(|m| m.len() == 2),
            "invalid timing of last restore"
        );
        check(&restored["profile"], &mut seen)?;
        ensure!(
            restored["matches_request"].as_bool()
                == Some(restored["profile"] == timing["requested"]),
            "inconsistent timing of last restore"
        );
    }
    Ok(timing.clone())
}

fn slint(identity: &mut Value, session: &Value, backend: &Value) -> Result<()> {
    let renderer = text(backend, "slint_renderer")?;
    let graphics = text(backend, "slint_graphics")?;
    ensure!(
        matches!(text(backend, "window_system")?, "win32" | "x11" | "wayland")
            && backend["slint_backend"] == "winit"
            && matches!(
                (renderer, graphics),
                ("software", "software") | ("femtovg-wgpu", "vulkan" | "dx12" | "metal" | "gl")
            ),
        "unavailable or inconsistent Slint presentation backend"
    );
    let device = &backend["guest_vulkan"];
    ensure!(
        backend["configured_guest_renderer"] == "parallel-rdp-vulkan"
            && (counter(device, "api_version")? >> 22) & 0x7f != 0
            && matches!(text(device, "rdram")?, "imported" | "mirrored"),
        "missing guest Vulkan observation"
    );
    ensure!(
        matches!(text(session, "cpu_engine")?, "native" | "reference"),
        "unexpected CPU engine"
    );
    ensure!(
        matches!(text(session, "rsp_engine")?, "native" | "reference"),
        "missing RSP engine evidence"
    );
    let quality = &session["picture_quality"];
    ensure!(
        quality["mode"] == "fixed" && matches!(quality["scale"].as_u64(), Some(1 | 2)),
        "invalid picture scale"
    );
    identity["engine"] = session
        .get("timing_contract")
        .cloned()
        .unwrap_or(json!("exact"));
    identity["timing"] = timing(session)?;
    // Reports without the field gave a room as the reason for its engine. One
    // whose engine was forced doesn't say that it was a room.
    let room = match session.get("room") {
        Some(room) => room.as_bool().context("invalid room")?,
        None => session["timing_reason"] == "room",
    };
    identity["room"] = json!(room);
    identity["cpu_engine"] = session["cpu_engine"].clone();
    identity["rsp_engine"] = session["rsp_engine"].clone();
    identity["render_scale"] = quality["scale"].clone();
    // Reports from before the setting have none.
    let wider = session.get("wider_view").unwrap_or(&Value::Null);
    ensure!(
        wider.is_null() || wider.is_boolean(),
        "invalid wider view evidence"
    );
    identity["wider_view"] = json!(wider == true);
    Ok(())
}

fn identity(report: &Value) -> Result<Value> {
    let scope = text(report, "scope")?;
    ensure!(
        matches!(scope, QT | SLINT) && report["schema"].as_u64() == Some(1),
        "expected a Slint or Qt player schema 1 report"
    );
    let session = &report["session"];
    let build = &report["build"];
    let backend = &report["backend"];
    ensure!(
        report["outcome"] == "observed"
            && report["failure_category"] == "none"
            && matches!(text(session, "phase")?, "Playing" | "Paused")
            && session["save_blocked"] == false
            && session.get("save_failures").is_none()
            && session["temporary_state"] == "Idle",
        "expected an uninterrupted session without errors"
    );
    ensure!(
        is_sha(&build["executable_sha256"]),
        "invalid executable_sha256"
    );
    let (version, graphics) = if scope == SLINT {
        ("slint_version", "slint_graphics")
    } else {
        ("qt_runtime", "qt_graphics")
    };
    let toolkit = text(build, version)?;
    let device = required(backend, "guest_vulkan")?;
    text(backend, "window_system")?;
    text(backend, "configured_guest_renderer")?;
    text(backend, graphics)?;
    text(device, "device_type")?;
    text(device, "rdram")?;
    counters(
        device,
        "vendor_id device_id driver_id driver_version api_version",
    )?;
    let mut matched = json!({
        "scope":scope,"architecture":text(build,"architecture")?,"toolkit_version":toolkit,
        "backend":backend,"phase":session["phase"],"save_board":session["save_board"]
    });
    for key in ["controller_modes", "requested_paks", "active_paks"] {
        ensure!(
            session[key].as_array().is_some_and(|ports| ports.len() == 4
                && ports
                    .iter()
                    .all(|p| p.as_str().is_some_and(|name| !name.is_empty()))),
            "invalid {key}"
        );
        matched[key] = session[key].clone();
    }
    let requested = required(session, "requested_memory_mib")?;
    ensure!(
        session["expansion_conflict"].is_boolean()
            && matches!(session["active_memory_mib"].as_u64(), Some(4 | 8))
            && (requested.is_null() || matches!(requested.as_u64(), Some(4 | 8))),
        "invalid memory settings"
    );
    for key in [
        "requested_memory_mib",
        "active_memory_mib",
        "expansion_conflict",
    ] {
        matched[key] = session[key].clone();
    }
    ensure!(
        session["cartridge_save"].as_bool() == Some(session.get("save_board").is_some()),
        "inconsistent save board"
    );
    if let Some(board) = session.get("save_board") {
        ensure!(
            matches!(text(board, "device")?, "eeprom" | "sram" | "flashram")
                && matches!(
                    text(board, "source")?,
                    "header_hint" | "homebrew" | "manual"
                ),
            "invalid save board"
        );
        counter(board, "bytes")?;
        if board["device"] == "eeprom" {
            counters(&session["eeprom_activity"], EEPROM)?;
        }
    }
    if scope == SLINT {
        ensure!(toolkit != "unavailable", "missing Slint version");
        slint(&mut matched, session, backend)?;
    }
    Ok(matched)
}

fn audio(session: &Value, slint: bool) -> Result<Counts> {
    let producer = required(session, "audio_producer")?;
    let callback = required(session, "audio_callback")?;
    let mut audio = counters(
        producer,
        "batches unavailable_batches dry_restarts startup_silence_frames
        recovery_silence_frames dropped_frames peak_queued_frames",
    )?;
    if producer.get("repeated_frames").is_some() {
        audio.insert("repeated_frames", counter(producer, "repeated_frames")?);
    }
    audio.extend(counters(
        callback,
        "short_pulls low_after_pull missing_frames failed_writes
        failed_write_frames low_at_step_start",
    )?);
    audio.insert("callback_requests", counter(callback, "requests")?);
    if slint || callback.get("trimmed_frames").is_some() {
        audio.insert("trimmed_frames", counter(callback, "trimmed_frames")?);
    }
    ensure!(
        consistent_demand(&audio, audio["peak_queued_frames"]),
        "inconsistent audio demand"
    );
    Ok(audio)
}

pub(super) fn consistent_demand(audio: &Counts, peak: u64) -> bool {
    let short = audio["short_pulls"];
    short <= audio["low_after_pull"]
        && audio["low_after_pull"] <= audio["callback_requests"]
        && short <= audio["missing_frames"]
        && (short > 0) == (audio["missing_frames"] > 0)
        && audio["recovery_silence_frames"] <= short.saturating_mul(peak)
}

pub(super) struct Observation {
    pub identity: Value,
    pub pacing: Counts,
    pub audio: Counts,
}

impl Observation {
    pub fn read(report: &Value) -> Result<Self> {
        let identity = identity(report)?;
        let session = &report["session"];
        let pacing = counters(
            required(session, "worker_pacing")?,
            "requests late_requests max_late_ns rebases work_ns requested_wait_ns elapsed_wait_ns",
        )?;
        ensure!(
            pacing["requests"] > 0
                && pacing["requests"] >= pacing["late_requests"]
                && pacing["late_requests"] >= pacing["rebases"]
                && (pacing["max_late_ns"] > 0) == (pacing["late_requests"] > 0),
            "invalid worker pacing"
        );
        let audio = audio(session, identity["scope"] == SLINT)?;
        Ok(Self {
            identity,
            pacing,
            audio,
        })
    }
}
