// SPDX-License-Identifier: GPL-3.0-or-later

//! Verify that the report describes the requested launch before judging
//! activity. Never turn a host failure or missing observation into a title
//! failure. The evidence text contains no free-form child diagnostics.

use super::{
    Outcome,
    recipe::{CARD_SHA, window},
};
use crate::{route, route_audio};
use anyhow::{Context, Result, ensure};
use pinch64_artifacts::{digest, hash_hex, is_sha, parse_json, timing::profile_name};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};

pub(super) struct Attempt {
    pub outcome: Outcome,
    pub detail: String,
    // A usable report on the second route supersedes the first, even
    // when the reported cartridge has no board.
    pub board: Option<Option<String>>,
}

pub(super) struct Request<'a> {
    pub image: &'a str,
    pub renderer: &'a str,
    pub fields: u32,
    pub expansion: bool,
    pub script: &'a str,
    pub pak: bool,
}

impl Request<'_> {
    pub fn inspect(&self, stdout: &[u8], stderr: &[u8], status: i32) -> Result<Attempt> {
        let report = parse_json(stdout).unwrap_or(Value::Null);
        // A later passing route must not hide evidence from a different
        // cartridge on the first attempt, even in an incomplete report.
        if report["format"] == "pinch64-cartridge-run" {
            ensure!(
                report["cartridge_sha256"] == self.image,
                "the report names another cartridge"
            );
        }
        Ok(self
            .observe(&report, stderr, status)
            .unwrap_or_else(|_| Attempt {
                outcome: Outcome::Unusable,
                detail: format!("No usable report (exit status {status})."),
                board: None,
            }))
    }

    fn observe(&self, report: &Value, stderr: &[u8], status: i32) -> Result<Attempt> {
        if report["format"] == "pinch64-cartridge-startup" {
            ensure!(
                status == 1
                    && report["version"] == 1
                    && report["stage"] == "boot"
                    && report["outcome"] == "error"
                    && report["requests_attempted"] == 0,
                "unconfirmed boot refusal"
            );
            return Ok(Attempt {
                outcome: Outcome::Failed,
                detail: "The image was refused at boot before any request.".into(),
                board: None,
            });
        }
        let board = self.launch(report)?;
        let (outcome, mut detail) = classify(report, self.fields)?;
        check_exit(report, stderr, status, &mut detail)?;
        Ok(Attempt {
            outcome,
            detail,
            board: Some(board),
        })
    }

    fn launch(&self, report: &Value) -> Result<Option<String>> {
        ensure!(
            report["format"] == "pinch64-cartridge-run"
                && report["version"] == 2
                && report["renderer"] == self.renderer
                && report["expansion_pak"] == self.expansion
                && report["requested_fields"] == self.fields
                && report["input"]["source"] == "script"
                && report["input"]["script_sha256"] == self.script
                && report.get("engine").is_none_or(|v| v == "exact")
                && report.get("render_scale").is_none_or(|v| v == 1)
                && report.get("vi_gamma_dither").is_none_or(|v| v == true)
                && report.get("wider_view").is_none()
                && report.get("draws_discarded").is_none_or(|v| v == false),
            "unexpected run or renderer"
        );
        ensure!(
            [
                "state",
                "roundtrip",
                "cheats",
                "patches",
                "disk_drive",
                "disk",
                "disk_changes",
                "sd_card",
                "is_viewer",
                "pak_changes",
                "voice_unit",
                "mouse",
                "snap_station"
            ]
            .iter()
            .all(|name| report.get(*name).is_none())
                && report.get("buffered_eeprom").is_none_or(|v| v == false),
            "unexpected launch options"
        );

        let timing = &report["timing"];
        let boot = &timing["effective"][0];
        ensure!(
            report["timing_contract"] == "exact"
                && timing["schema"] == 1
                && timing["effective"]
                    .as_array()
                    .is_some_and(|rows| rows.len() == 1)
                && boot["event"] == "boot"
                && boot["request"] == 0
                && boot["ticks"] == 0,
            "unexpected timing history"
        );
        for profile in [&timing["requested"], &boot["profile"]] {
            // Surveys tolerate extra report metadata, including on a
            // profile. Validate all cost-bearing fields and their types.
            let fixed = json!({"name":profile["name"],"version":profile["version"],"costs":profile["costs"]});
            ensure!(
                profile_name(&fixed)? == "exact",
                "unexpected timing profile"
            );
        }
        if let Some(ports) = report.get("paks") {
            let ports = ports
                .as_array()
                .filter(|p| p.len() == 4 && p[1..].iter().all(Value::is_null))
                .context("unexpected controller ports")?;
            if self.pak {
                ensure!(
                    ports[0]["kind"] == "controller" && ports[0]["initial_sha256"] == CARD_SHA,
                    "unexpected Controller Pak"
                );
            } else {
                ensure!(ports[0].is_null(), "unexpected Pak");
            }
        } else {
            ensure!(!self.pak, "missing Controller Pak");
        }
        let save = report.get("save").context("missing save media")?;
        if save.is_null() {
            return Ok(None);
        }
        let size = save["bytes"].as_u64().context("missing save size")?;
        let board = match (save["kind"].as_str(), size) {
            (Some("eeprom"), 512 | 2048) => format!("EEPROM {} Kibit", size * 8 / 1024),
            (Some("sram"), 32768 | 98304 | 131072) => format!("SRAM {} KiB", size / 1024),
            (Some("flashram"), 131072) => "FlashRAM 128 KiB".into(),
            _ => anyhow::bail!("unexpected save board"),
        };
        ensure!(
            save["initial_sha256"] == digest(&vec![0xff; size as usize]),
            "expected erased media"
        );
        Ok(Some(board))
    }
}

fn check_exit(report: &Value, stderr: &[u8], status: i32, detail: &mut String) -> Result<()> {
    let rows = report["fields"].as_array().context("missing fields")?;
    let halted = !report["halt"].is_null();
    let unprobed = rows.iter().enumerate().find_map(|(i, row)| {
        let vi = row.get("vi_memory")?;
        (vi.get("sha256") == Some(&Value::Null)).then_some((i + 1, vi["physical"].as_str()?))
    });
    // A field whose VI origin left RDRAM can still supply the registers
    // this survey needs. Excuse only its exact CLI diagnostic and exit.
    let problem = if let Some((i, physical)) = unprobed {
        Some(format!(
            "--vi-memory: field {i} at {physical}+0x4 is not observable guest memory"
        ))
    } else if halted && rows.iter().all(|row| row.get("vi_memory").is_none()) {
        Some("--vi-memory: no VI field started".into())
    } else {
        None
    };
    let mut found = false;
    for line in String::from_utf8_lossy(stderr)
        .lines()
        .filter(|line| line.starts_with("--"))
    {
        ensure!(
            Some(line) == problem.as_deref(),
            "unexpected observation failure"
        );
        found = true;
    }
    ensure!(unprobed.is_none() || found, "missing VI diagnostic");
    ensure!(
        status == i32::from(halted || unprobed.is_some()),
        "unexpected exit status"
    );
    if !halted && let Some((i, physical)) = unprobed {
        detail.push_str(&format!(" VI origin {physical} left RDRAM at request {i}."));
    }
    Ok(())
}

fn hex(word: &Value, digits: usize) -> Result<&str> {
    word.as_str()
        .filter(|word| {
            word.len() == digits + 2
                && word.starts_with("0x")
                && word[2..].bytes().all(|b| b.is_ascii_hexdigit())
        })
        .context("invalid hexadecimal word")
}

fn picture(row: &Value) -> Result<Option<&str>> {
    let scanout = row.get("scanout").context("missing scanout")?;
    if row["outcome"] != "field" {
        ensure!(
            scanout.is_null() && row.get("vi_memory").is_none(),
            "picture without a field"
        );
        return Ok(None);
    }
    let vi = &row["vi_memory"];
    let regs = vi["registers"]
        .as_array()
        .filter(|r| r.len() == 14)
        .context("invalid VI registers")?;
    for word in regs {
        hex(word, 8)?;
    }
    ensure!(
        vi["physical"] == regs[1]
            && vi["length"] == 4
            && vi
                .get("sha256")
                .is_some_and(|sha| sha.is_null() || is_sha(sha)),
        "invalid VI probe"
    );
    if scanout.is_null() {
        return Ok(None);
    }
    let hash = route::scanout(row)?["rgb_sha256"].as_str().unwrap();
    // VI gamma dither alone adds fresh noise to a frozen picture.
    let control = u32::from_str_radix(&hex(&regs[0], 8)?[2..], 16)?;
    Ok((control & 4 == 0).then_some(hash))
}

fn drew(row: &Value) -> Result<bool> {
    let draws = &row["rdp_draws"];
    let targets = draws["targets"]
        .as_array()
        .filter(|t| t.len() <= 16)
        .context("invalid RDP targets")?;
    let mut active = false;
    // Validate all counters even after observing the first draw. Using a
    // boolean also avoids overflow for a full range of unsigned counts.
    for target in targets {
        for kind in ["triangles", "texture_rectangles", "fill_rectangles"] {
            active |= target[kind].as_u64().context("missing target counts")? != 0;
        }
    }
    for kind in ["unassigned", "omitted"] {
        active |= draws[kind].as_u64().context("invalid RDP counts")? != 0;
    }
    Ok(active)
}

/// Only confirmed cartridge run v2 guest stops constitute a negative.
/// Renderer failures and any new kinds need investigation.
const GUEST_STOPS: &[&str] = &[
    "unsupported_instruction",
    "rsp_unsupported_instruction",
    "unsupported_address",
    "address_error",
    "tlb_shutdown",
    "stalled_address_error_delivered",
    "stalled_watchpoint_delivered",
    "stalled_arithmetic_overflow_delivered",
    "stalled_interrupt_delivered",
    "stalled_cop0_unusable_delivered",
    "stalled_cop1_unusable_delivered",
    "stalled_cop2_unusable_delivered",
    "stalled_floating_point_exception_delivered",
    "stalled_software_exception_delivered",
    "stalled_reserved_instruction_delivered",
    "stalled_tlb_fault_delivered",
];

static SILENCE: [u8; 4 * route_audio::MAX_FRAMES] = [0; 4 * route_audio::MAX_FRAMES];

fn classify(report: &Value, fields: u32) -> Result<(Outcome, String)> {
    let first = window(fields) as usize;
    let tail = first;
    let gap = (fields as usize / 30).clamp(2, 120);
    let fields = fields as usize;
    let rows = report["fields"]
        .as_array()
        .filter(|rows| !rows.is_empty() && rows.len() <= fields)
        .context("missing field reports")?;
    let halt = report.get("halt").context("missing halt status")?;
    let mut lit = false;
    let mut pictures = HashSet::new();
    let (mut drawn, mut audible, mut heard, mut streak, mut longest) = (0, 0, 0, 0, 0);
    let (mut ticks, mut total, mut batches) = (0, 0u64, 0);
    let mut last_pcm = None;
    let mut silence = Sha256::new();
    let mut hashes = HashMap::new();
    for (index, row) in rows.iter().enumerate() {
        let now = route::field_ticks(rows, index)?;
        let outcome = &row["outcome"];
        let valid = if !halt.is_null() && index + 1 == rows.len() {
            outcome == "halted"
        } else {
            outcome == "field" || outcome == "no_field"
        };
        ensure!(now >= ticks && valid, "unexpected field sequence");
        ticks = now;
        let clean = picture(row)?;
        lit |= !row["scanout"].is_null();
        let active = drew(row)?;
        if index >= fields - tail {
            drawn += usize::from(active);
            pictures.extend(clean);
        }
        // Validate segments and rates before selecting a bounded silence
        // digest. An incomplete capture can establish neither outcome.
        let (frames, incomplete) = route_audio::capture(row)?;
        ensure!(!incomplete, "incomplete audio capture");
        if frames > 0 {
            total += frames;
            batches += 1;
            last_pcm = Some(&row["audio"]["pcm_sha256"]);
            let bytes = &SILENCE[..4 * frames as usize];
            silence.update(bytes);
            if hashes.len() == 128 {
                hashes.clear();
            }
            let silent = hashes.entry(frames).or_insert_with(|| digest(bytes));
            if row["audio"]["pcm_sha256"] != silent.as_str() {
                audible += 1;
                heard += usize::from(index >= fields / 2);
            }
        }
        streak = if index >= first && outcome != "field" {
            streak + 1
        } else {
            0
        };
        longest = longest.max(streak);
    }
    let summary = &report["audio"];
    let pcm = &summary["pcm_sha256"];
    ensure!(
        route_audio::digest(summary)? == (total, false)
            && (pcm != &hash_hex(silence.finalize())) == (audible > 0)
            && (batches != 1 || Some(pcm) == last_pcm),
        "inconsistent audio summary"
    );

    let failed = |message: String| Ok((Outcome::Failed, message));
    if !halt.is_null() {
        let kind = halt["kind"]
            .as_str()
            .filter(|kind| GUEST_STOPS.contains(kind))
            .context("unknown stop")?;
        let pc = hex(&halt["pc"], 16)?;
        ensure!(
            halt["ticks"] == ticks
                && halt
                    .get("detail")
                    .is_some_and(|d| d.is_null() || d.is_string()),
            "unconfirmed guest halt"
        );
        return failed(format!(
            "Halted at request {}: {kind} at PC {pc}.",
            rows.len()
        ));
    }
    ensure!(rows.len() == fields, "incomplete run without a halt");
    if !lit {
        return failed("No picture was scanned out.".into());
    }
    if longest >= gap {
        return failed(format!(
            "{longest} consecutive requests without a field after input began."
        ));
    }
    let pictures = pictures.len();
    let activity = format!(
        "RDP draws in {drawn} of the last {tail} requests and {pictures} distinct pictures there without VI gamma dither"
    );
    // A static interlaced picture can alternate between two scanouts.
    if drawn < 2 && pictures < 3 {
        return failed(format!("No continued activity: {activity}."));
    }
    if heard == 0 {
        return failed(format!(
            "{activity}, but all audio in the second half was zero ({audible} audible requests earlier)."
        ));
    }
    Ok((
        Outcome::Passed,
        format!(
            "{activity}. {audible} of {fields} requests had non-zero audio, {heard} of them in the second half."
        ),
    ))
}

#[cfg(test)]
mod tests;
