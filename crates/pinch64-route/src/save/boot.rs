// SPDX-License-Identifier: GPL-3.0-or-later

//! A reported miss on the control needs actual pictures over the same
//! observation window. Test the hold against distances known from either boot.

use crate::{
    input::{self, Match, Route},
    request, scanout, timing, unsigned,
};
use anyhow::{Context, Result, ensure};
use pinch64_artifacts::is_sha;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

type Picture<'a> = (u64, u64, &'a str);

pub(super) struct Boot<'a> {
    pub route: Route<'a>,
    pub armed: usize,
    pub hit: Option<Match>,
    pub pictures: Vec<Picture<'a>>,
    best: (u32, usize), // Distance, then earliest request.
}

pub(super) fn read<'a>(
    report: &'a Value,
    settings: &Value,
    mounted: &str,
    resume: &str,
    pak: Option<u8>,
) -> Result<Boot<'a>> {
    let route = input::route(report)?;
    ensure!(
        super::setup(report, pak)? == *settings
            && super::carried(report, pak)?["initial_sha256"] == mounted,
        "cold boot used a different image, setup or starting save"
    );
    ensure!(
        timing::exact_reference(report),
        "cold boot timing is not Exact"
    );
    ensure!(
        is_sha(&report["input_sha256"]),
        "record both boots with --input-digest"
    );
    let rows = input::timeline(report)?;
    let mark = route
        .actions
        .first()
        .filter(|mark| {
            route.actions.len() == 1
                && mark.kind == "mark"
                && mark.name == resume
                && matches!(mark.status, "matched" | "missed")
                && matches!(route.status, "completed" | "mark_missed")
        })
        .context("need a finished route with just the progress mark")?;
    let armed = mark.armed.unwrap();
    let hit = mark.hit;
    ensure!(armed < rows.len(), "progress mark armed outside the run");
    let best = &report["route"]["actions"][0]["best"];
    ensure!(best.is_object(), "no observed progress comparison");
    let nearest = request(&best["request"], "best request")?;
    let distance = unsigned(&best["distance"], 25_500, "best distance")? as u32;
    ensure!(
        (armed..rows.len()).contains(&nearest),
        "best comparison outside the observation window"
    );
    let pictures = rows[armed..]
        .iter()
        .map(|row| {
            let image = scanout(row)?;
            Ok((
                image["width"].as_u64().unwrap(),
                image["height"].as_u64().unwrap(),
                image["rgb_sha256"].as_str().unwrap(),
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    if let Some(m) = hit {
        input::measurement(report, [resume])?;
        ensure!(
            nearest <= m.last
                && (distance..=25_500).contains(&m.distance)
                && (nearest != m.first || distance == m.distance)
                && (nearest <= m.first || distance != m.distance)
                && (m.last != m.first || nearest == m.first),
            "best comparison disagrees with the match"
        );
    }
    Ok(Boot {
        route,
        armed,
        hit,
        pictures,
        best: (distance, nearest),
    })
}

pub(super) fn check_hold(old: &Boot, new: &Boot) -> Result<()> {
    let hit = new.hit.unwrap();
    let armed = new.armed;
    let first = hit.first - armed;
    let stop = hit.last - armed + 1;
    // A later picture might be past the mark's maximum. The control
    // observed at least through this hold and its own best comparison.
    let observed = stop.max(old.best.1 - armed + 1);
    let closest = |b: &Boot| b.best.1 - armed;
    let mut distances = HashMap::from([(new.pictures[first], hit.distance)]);
    for b in [old, new] {
        let image = b.pictures[closest(b)];
        ensure!(
            *distances.entry(image).or_insert(b.best.0) == b.best.0,
            "identical pictures have conflicting distances"
        );
    }

    let mut qualifying: HashSet<_> = new.pictures[first..stop].iter().copied().collect();
    qualifying.insert(new.pictures[closest(new)]);
    // The control's best must qualify if at least as close as a known hit
    // or if the control showed any qualifying picture.
    if old.best.0 <= hit.distance
        || old.pictures[..observed]
            .iter()
            .any(|p| qualifying.contains(p))
    {
        qualifying.insert(old.pictures[closest(old)]);
    }
    for (boot, limit, control) in [(old, observed, true), (new, stop, false)] {
        let mut held = 0;
        for (i, picture) in boot.pictures[..limit].iter().enumerate() {
            ensure!(
                distances
                    .get(picture)
                    .is_none_or(|&d| (d, i + armed) >= boot.best),
                "a better or earlier identical picture contradicts the best comparison"
            );
            held = if qualifying.contains(picture) {
                held + 1
            } else {
                0
            };
            ensure!(
                held != stop - first || (!control && i + 1 == stop),
                "identical qualifying pictures contradict the reported hold"
            );
        }
    }
    Ok(())
}
