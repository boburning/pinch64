// SPDX-License-Identifier: GPL-3.0-or-later

//! Count a frame only when the VI flips to another non-overlapping source
//! and the renderer scanout changes. The starting action seeds the counter.

use crate::{input, scanout, unsigned};
use anyhow::{Context, Result, ensure};
use pinch64_artifacts::is_sha;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

// CPU PClock in pinch64-core/src/m1.rs
const HZ: u64 = 93_750_000;

fn source_extent(window: u64, scale: u64, divisor: u64) -> Result<u64> {
    ensure!(
        window & !0x03ff03ff == 0 && scale & !0x0fff0fff == 0,
        "invalid VI window or scale"
    );
    let (start, stop, step) = (window >> 16, window & 1023, scale & 4095);
    ensure!(stop > start && step > 0, "empty VI window or scale");
    // A vertical window is in half-lines. Count the final partial line,
    // otherwise two overlapping buffers could qualify.
    let count = (stop - start).div_ceil(divisor);
    Ok(1 + ((scale >> 16) + (count - 1) * step) / 1024)
}

#[derive(PartialEq)]
struct Geometry {
    mode: [u64; 14],
    width: u64,
    height: u64,
}

struct Source<'a> {
    geometry: Geometry,
    origin: u64,
    extent: u64,
    rgb: &'a Value,
}

fn source(row: &Value, memory: u64, dither: bool) -> Result<Source<'_>> {
    let image = scanout(row)?;
    let probe = &row["vi_memory"];
    ensure!(
        probe.is_object(),
        "missing VI probe, record with --vi-memory 1"
    );
    let words = probe["registers"]
        .as_array()
        .filter(|v| v.len() == 14)
        .context("invalid VI probe")?;
    ensure!(
        probe["physical"] == words[1] && is_sha(&probe["sha256"]),
        "invalid VI probe"
    );
    let mut vi = [0; 14];
    for (word, dst) in words.iter().zip(&mut vi) {
        let hex = word
            .as_str()
            .and_then(|s| s.strip_prefix("0x"))
            .filter(|s| s.len() == 8 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'A'..=b'F')))
            .context("invalid VI probe")?;
        *dst = u64::from_str_radix(hex, 16).unwrap();
    }
    let [control, origin, width, ..] = vi;
    // Noise on a still image changes every digest. Alternating fields
    // likewise cannot distinguish motion from interlace.
    ensure!(
        !dither || control & 4 == 0,
        "VI gamma dither: record with --no-vi-gamma-dither"
    );
    ensure!(
        control & 64 == 0 && vi[6] % 2 == 1,
        "interlaced fields cannot be counted as frames"
    );
    ensure!(
        control <= 0x1ffff
            && control & 3 >= 2
            && (1..=4095).contains(&width)
            && (3..=1021).contains(&vi[6])
            && vi[4] <= 1023
            && vi[10] >> 17 < vi[6].div_ceil(2),
        "need an active 16-bit or 32-bit VI source"
    );

    // Clipping by VideoInterface::decode_vi_registers moves the source
    // offset without shortening the vertical sample count. Exclude it.
    let (left, top, bottom) = if vi[6] > 550 {
        (128, 44, 620)
    } else {
        (108, 34, 514)
    };
    let (x, y) = (vi[9] >> 16, vi[10] >> 16);
    ensure!(
        (left..left + 640).contains(&x) && (top..bottom).contains(&y) && vi[10] & 1023 >= y + 2,
        "clipped VI start or empty scanout window"
    );
    let size = if control & 3 == 2 { 2 } else { 4 };
    let columns = source_extent(vi[9], vi[12], 1)?;
    let lines = source_extent(vi[10], vi[13], 2)?;
    let length = unsigned(&probe["length"], memory, "VI probe length")?;
    // A half-pixel step over an odd window can sample the next stride's
    // first pixel, even on the last row.
    let extent = (lines * width + columns.saturating_sub(width)) * size;
    ensure!(
        length > 0
            && columns <= width + 1
            && origin > 0
            && origin.is_multiple_of(size)
            && origin + length.max(extent) <= memory,
        "invalid VI source range"
    );
    // The mode excludes origin, interrupt setting and current line except parity.
    vi[1] = 0;
    vi[3] = 0;
    vi[4] &= 1;
    Ok(Source {
        geometry: Geometry {
            mode: vi,
            width: image["width"].as_u64().unwrap(),
            height: image["height"].as_u64().unwrap(),
        },
        origin,
        extent,
        rgb: &image["rgb_sha256"],
    })
}

/// Report counts for the half-open guest interval `(start, end]`. No run
/// identifiers, hashes or screen data appear in the result.
pub fn measure(report: &Value, start: &str, end: &str) -> Result<Value> {
    let input::Measurement {
        rows,
        first: [first, last],
        ..
    } = input::measurement(report, [start, end])?;
    ensure!(
        first < last,
        "the start action must match before the end action"
    );
    ensure!(
        report["renderer"].as_str().is_some_and(|s| !s.is_empty())
            && report
                .get("render_scale")
                .is_none_or(|n| n.as_u64() == Some(1))
            && report["expansion_pak"].is_boolean(),
        "need a native-scale rendered run with known memory size"
    );
    let dither = report.get("vi_gamma_dither").is_none();
    ensure!(
        dither || report["vi_gamma_dither"] == false,
        "invalid VI gamma dither setting"
    );
    let memory = if report["expansion_pak"] == true {
        8 << 20
    } else {
        4 << 20
    };
    let seed = rows[first]["ticks"].as_u64().unwrap();
    let ticks = rows[last]["ticks"].as_u64().unwrap() - seed;
    let seconds = ticks / HZ;
    let mut previous = source(&rows[first], memory, dither)?;
    let mut origins = BTreeSet::from([previous.origin]);
    let mut per_second = BTreeMap::new();
    let (mut flips, mut frames, mut in_place) = (0u64, 0u64, 0u64);
    for row in &rows[first + 1..=last] {
        let next = source(row, memory, dither)?;
        ensure!(
            previous.geometry == next.geometry,
            "VI mode or scanout dimensions changed"
        );
        origins.insert(next.origin);
        if next.origin != previous.origin {
            flips += 1;
            if next.rgb != previous.rgb {
                frames += 1;
                let second = (row["ticks"].as_u64().unwrap() - seed - 1) / HZ;
                *per_second.entry(second).or_insert(0u64) += 1;
            }
        } else if next.rgb != previous.rgb {
            in_place += 1;
        }
        previous = next;
    }
    // Nonconsecutive origins may also be views of one scrolling image.
    ensure!(
        origins
            .iter()
            .zip(origins.iter().skip(1))
            .all(|(a, b)| b - a >= previous.extent),
        "overlapping VI source buffers"
    );

    // Count empty seconds without allocating by reported guest time.
    let tail = per_second.remove(&seconds).unwrap_or_default();
    let mut histogram = BTreeMap::new();
    let empty = seconds - per_second.len() as u64;
    if empty != 0 {
        histogram.insert(0, empty);
    }
    for frames in per_second.into_values() {
        *histogram.entry(frames).or_default() += 1;
    }
    let peak = histogram.values().max();
    let mut modes = histogram.keys().filter(|n| histogram.get(n) == peak);
    let mode = modes.next().filter(|_| modes.next().is_none());
    let bins: Vec<_> = histogram
        .iter()
        .map(|(n, s)| json!({"frames":n,"seconds":s}))
        .collect();
    Ok(json!({
        "format":"pinch64-route-frames","version":1,"guest_ticks":ticks,
        "ticks_per_second":HZ,"fields":last-first,"flips":flips,
        "in_place_changes":in_place,"frames":frames,
        "frames_per_guest_second":(frames*HZ) as f64 / ticks as f64,
        "whole_seconds":seconds,"histogram":bins,"mode":mode,
        "tail_ticks":ticks%HZ,"tail_frames":tail,"vi_gamma_dither":dither,
    }))
}
