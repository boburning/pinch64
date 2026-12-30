// SPDX-License-Identifier: GPL-3.0-or-later

//! Independent observations of poll-script playback. The state offered for
//! a field, the count of reads and the words actually consumed are separate
//! checks. This runner deliberately does not import the producer's parser.

mod driver;
mod evidence;

pub(crate) use driver::{Expected, Trial, private_directory};

use crate::{report, route};
use anyhow::{Context, Result, anyhow, ensure};
use pinch64_artifacts::{digest, read_input};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fmt::Write as _, path::Path};

pub(crate) type Word = [u8; 4];
pub(crate) const LIMIT: usize = 2048;
pub(crate) const NEUTRAL: Word = [0; 4];

#[derive(Clone, Copy)]
pub(crate) struct Boot<'a> {
    pub game: &'a str,
    pub save: Option<(&'static str, usize)>,
    pub expansion: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct Reply {
    pub tick: u64,
    pub data: Word,
}

pub(crate) struct Run {
    pub report: Value,
    pub replies: Vec<Vec<Reply>>,
}

pub(crate) fn script(samples: &[Word], game: &str, expansion: bool, poll: bool) -> String {
    let mut text = if poll {
        "poll-input-v1\n".to_string()
    } else {
        String::new()
    };
    writeln!(
        text,
        "program {game}\nstart boot{}",
        if expansion { " expansion-pak" } else { "" }
    )
    .unwrap();
    let mut previous = NEUTRAL;
    for (n, &word) in samples.iter().enumerate() {
        if word != previous {
            let [a, b, x, y] = word;
            writeln!(text, "{n} 0x{a:02x}{b:02x} {} {}", x as i8, y as i8).unwrap();
            previous = word;
        }
    }
    writeln!(text, "end {}", samples.len()).unwrap();
    text
}

impl Run {
    pub(crate) fn load(path: &Path, boot: Boot<'_>) -> Result<Self> {
        let report = report::read(&read_input(path, 16 * 1024 * 1024)?)?;
        Self::observe(report, boot)
    }

    fn observe(report: Value, boot: Boot<'_>) -> Result<Self> {
        let save = &report["save"];
        ensure!(
            report["cartridge_sha256"] == boot.game
                && report["expansion_pak"].is_boolean()
                && report["renderer"]
                    .as_str()
                    .is_some_and(|name| !name.is_empty())
                && [
                    "paks",
                    "sd_card",
                    "roundtrip",
                    "buffered_eeprom",
                    "wider_view",
                    "is_viewer"
                ]
                .iter()
                .all(|key| report.get(*key).is_none())
                && report.get("save").is_some()
                && boot.save.is_none() == save.is_null(),
            "unexpected game, renderer, save or accessories"
        );
        if let Some((kind, size)) = boot.save {
            ensure!(
                save["kind"] == kind
                    && save["bytes"] == size
                    && save["initial_sha256"] == digest(&vec![0xff; size]),
                "expected erased {size}-byte {kind}"
            );
        }
        let rows = report["fields"]
            .as_array()
            .filter(|rows| {
                (1..=8192).contains(&rows.len())
                    && report["requested_fields"] == rows.len()
                    && report.get("halt") == Some(&Value::Null)
            })
            .context("incomplete or oversized run")?;
        let mut replies = Vec::with_capacity(rows.len());
        let mut previous = 0;
        for (i, row) in rows.iter().enumerate() {
            let ticks = route::field_ticks(rows, i)?;
            ensure!(
                ticks >= previous && matches!(row["outcome"].as_str(), Some("field" | "no_field")),
                "request {i}: missing or invalid field record"
            );
            let ports = row["polls"]
                .as_array()
                .filter(|p| p.len() == 4 && p[1..].iter().all(Value::is_null))
                .with_context(|| {
                    format!("request {i}: expected controller polls on port 1 only")
                })?;
            let poll = &ports[0];
            let mut group = vec![];
            if !poll.is_null() {
                report::check_poll(poll, previous, ticks)
                    .map_err(|e| anyhow!("request {i}: {e}"))?;
                ensure!(
                    matches!(poll["count"].as_u64(), Some(1 | 2)),
                    "request {i}: need explicit count and every reply"
                );
                for reply in poll.get("first").into_iter().chain([poll]) {
                    let bytes = reply["bytes"].as_array().unwrap();
                    ensure!(bytes.len() == 4, "request {i}: partial reply");
                    group.push(Reply {
                        tick: reply["guest_ticks"].as_u64().unwrap(),
                        data: std::array::from_fn(|index| bytes[index].as_u64().unwrap() as u8),
                    });
                }
            }
            replies.push(group);
            previous = ticks;
        }
        Ok(Self { report, replies })
    }

    pub(crate) fn counts(&self) -> Vec<u8> {
        self.replies.iter().map(|group| group.len() as u8).collect()
    }

    pub(crate) fn check_inputs(&self, states: &[Word], source: &Value) -> Result<()> {
        ensure!(
            self.report["input"] == *source && self.replies.len() == states.len(),
            "unexpected script or request count"
        );
        let mut offered = Vec::with_capacity(states.len() * 20);
        for state in states {
            offered.push(1);
            offered.extend(state);
            offered.extend([0; 15]);
        }
        ensure!(
            self.report["input_sha256"] == digest(&offered),
            "offered input digest mismatch"
        );
        for (i, (group, state)) in self.replies.iter().zip(states).enumerate() {
            ensure!(
                group.iter().all(|r| r.data == *state),
                "request {i}: controller reply mismatch"
            );
        }
        Ok(())
    }

    fn delivered(
        &self,
        samples: &[Word],
        boot: Boot<'_>,
        markers: &BTreeMap<usize, &str>,
    ) -> Result<Value> {
        let mut received = vec![];
        let mut offered = vec![];
        let mut last = None;
        let mut result = json!({});
        for (i, group) in self.replies.iter().enumerate() {
            let cursor = received.len();
            offered.push(
                *samples
                    .get(cursor)
                    .with_context(|| format!("request {i}: exhausted at sample {cursor}"))?,
            );
            for reply in group {
                let n = received.len();
                ensure!(
                    last.is_none_or(|tick| reply.tick > tick),
                    "request {i}: ambiguous tick at sample {n}"
                );
                ensure!(
                    samples.get(n) == Some(&reply.data),
                    "request {i}: missing or different sample {n}"
                );
                if let Some(&name) = markers.get(&n) {
                    result[name] = json!(i);
                }
                received.push(reply.data);
                last = Some(reply.tick);
            }
        }
        let consumed = received.len();
        let sha = digest(script(samples, boot.game, boot.expansion, true).as_bytes());
        ensure!(
            self.report["input"]["consumed"].is_u64(),
            "missing sample position"
        );
        ensure!(
            self.report["input"]["consumed"] == consumed,
            "expected final sample position {consumed}"
        );
        self.check_inputs(
            &offered,
            &json!({"source":"poll_script","script_sha256":sha,"consumed":consumed,"error":null}),
        )?;
        result["samples"] = json!(consumed);
        result["received_sha256"] = json!(digest(received.as_flattened()));
        result["script_sha256"] = json!(sha);
        result["counts_sha256"] = json!(digest(&self.counts()));
        Ok(result)
    }
}

#[cfg(test)]
mod tests;
