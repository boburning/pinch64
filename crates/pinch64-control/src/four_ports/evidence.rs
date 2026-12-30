// SPDX-License-Identifier: GPL-3.0-or-later

//! Compare SDL readings, time-bounded polls and ordinary save commits at
//! the same field. A matching port assignment alone is not a guest poll.

use super::{BUTTONS, SRAM_BYTES};
use anyhow::{Context, Result, ensure};
use pinch64_control::{Deadline, Session, open_regular};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fmt, io::Read, path::Path};

#[derive(Debug)]
pub(super) enum Incomplete {
    Unsupported(&'static str),
    Budget,
}

impl fmt::Display for Incomplete {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(name) => write!(f, "missing {name}"),
            Self::Budget => write!(f, "guest field budget exhausted"),
        }
    }
}

impl std::error::Error for Incomplete {}

pub(super) fn check_files(files: &Value, save: Option<&Path>) -> Result<()> {
    let expected = match save {
        None => json!([]),
        Some(path) => {
            json!([{"file":"save","path":path.to_string_lossy(),"error":null,"conflict":null}])
        }
    };
    ensure!(
        files == &expected,
        "unexpected persistence target, conflict or write failure"
    );
    Ok(())
}

pub(super) fn saved_counter(save: &Path) -> Result<Value> {
    let mut data = Vec::with_capacity(SRAM_BYTES + 1);
    open_regular(save)
        .context("cannot read the committed save")?
        .take(SRAM_BYTES as u64 + 1)
        .read_to_end(&mut data)?;
    ensure!(
        data.len() == SRAM_BYTES && data[4..].iter().all(|b| *b == 0xff),
        "wrong SRAM size or bytes outside the counter"
    );
    let word = u32::from_be_bytes(data[..4].try_into().unwrap());
    Ok(json!({"word": word, "sha256": hex::encode(Sha256::digest(data))}))
}

fn select(reply: &Value, names: &[&str]) -> Result<Value> {
    let mut selected = json!({});
    for name in names {
        selected[name] = reply
            .get(name)
            .with_context(|| format!("missing {name}"))?
            .clone();
    }
    Ok(selected)
}

pub(super) fn exercise(
    session: &mut Session,
    report: &mut Value,
    save: Option<&Path>,
    deadline: Deadline<'_>,
) -> Result<()> {
    let hello = select(
        &session.hello,
        &[
            "protocol",
            "session",
            "timeline",
            "field",
            "engine",
            "renderer",
            "cartridge",
        ],
    )?;
    report["hello"] = hello.clone();
    report["last_ack"] = json!("hello");
    ensure!(
        hello["protocol"] == 1
            && hello["cartridge"] == report["rom_sha256"]
            && hello["engine"] == "reference"
            && hello["session"].as_str().is_some_and(|s| !s.is_empty())
            && hello["field"] == 0
            && hello["timeline"] == 0,
        "unexpected starting session"
    );

    for name in ["controller_polls", "quit_completion"]
        .into_iter()
        .chain(save.map(|_| "save_digests"))
    {
        if session.hello[name] != true {
            return Err(Incomplete::Unsupported(name).into());
        }
    }
    let mut observe = json!({"op":"observe"});
    if save.is_some() {
        observe["save_digests"] = json!(true);
        let initial = session.send_until(observe.clone(), deadline)?;
        report["last_ack"] = json!("observe boot");
        let progress = &mut report["progress"];
        progress["mounted_at_boot"] = initial["save_digests"]["cartridge"].clone();
        ensure!(
            initial["session"] == hello["session"]
                && initial["field"] == 0
                && initial["timeline"] == 0
                && progress["mounted_at_boot"] == progress["expected_at_boot"],
            "wrong mounted SRAM at cold boot"
        );
    }

    for port in 1..=4 {
        let attached = session.send_until(
            json!({"op":"attach", "pad":format!("p{port}"), "port":port}),
            deadline,
        )?;
        ensure!(attached["port"] == port, "wrong port for p{port}");
        report["last_ack"] = json!(format!("attach p{port}"));
    }

    let mut start = 0;
    for index in 0..2 {
        let mut pads = json!({});
        for (p, button) in BUTTONS.iter().enumerate() {
            let held = if index == 0 {
                json!([button])
            } else {
                json!([])
            };
            pads[format!("p{}", p + 1)] = json!({"buttons": held});
        }
        session.send_until(json!({"op":"set", "pads":pads}), deadline)?;
        report["last_ack"] = json!(format!("set {index}"));
        let step = session.send_until(json!({"op":"step","fields":1}), deadline)?;
        report["last_ack"] = json!(format!("step {index}"));
        let [field] = step["fields"]
            .as_array()
            .context("missing step fields")?
            .as_slice()
        else {
            anyhow::bail!("expected one field");
        };
        let record = select(
            field,
            &[
                "field", "timeline", "outcome", "halt", "pads", "ports", "polls",
            ],
        )?;
        report["fields"].as_array_mut().unwrap().push(record);
        if field["outcome"] == "no_field" {
            return Err(Incomplete::Budget.into());
        }
        ensure!(
            field["halt"].is_null()
                && field["outcome"] == "field"
                && step["stop"] == "fields"
                && step["ran"] == 1
                && field["field"] == index
                && field["timeline"] == 0,
            "guest did not complete the requested field"
        );

        let state = session.send_until(observe.clone(), deadline)?;
        report["last_ack"] = json!(format!("observe {index}"));
        let end = state["guest_ticks"]
            .as_u64()
            .context("missing guest ticks")?;
        let record = &mut report["fields"][index];
        record["end_ticks"] = json!(end);
        ensure!(
            state["session"] == hello["session"]
                && state["timeline"] == 0
                && state["field"] == step["next_field"]
                && state["field"] == index + 1
                && end > start
                && state["last_polls"] == json!({"field":index,"ports":field["polls"]}),
            "inconsistent field observation"
        );
        if let Some(save) = save {
            for response in [field, &step, &state] {
                check_files(&response["files"], Some(save))?;
            }
            record["mounted"] = state["save_digests"]["cartridge"].clone();
            record["committed"] = saved_counter(save)?;
            ensure!(
                state["cartridge_save_busy"] == false
                    && record["mounted"] == record["committed"]["sha256"],
                "guest save is busy or differs from the file"
            );
            if index != 0 {
                ensure!(
                    report["fields"][index]["committed"] == report["fields"][0]["committed"],
                    "progress changed after the first field"
                );
            }
        }
        let polls = field["polls"]
            .as_array()
            .filter(|row| row.len() == 4)
            .context("missing port observations")?;
        for (p, poll) in polls.iter().enumerate() {
            let port = p + 1;
            let name = format!("p{port}");
            let pad = &field["pads"][&name];
            ensure!(
                pad["port"] == port && pad["sdl"]["buttons"] == pads[&name]["buttons"],
                "SDL did not apply {name} input"
            );
            if !poll.is_null() {
                let tick = poll["guest_ticks"].as_u64().context("missing poll tick")?;
                ensure!((start..end).contains(&tick), "poll outside field");
                ensure!(poll.get("bytes").is_some(), "missing poll bytes");
            }
            let actual = &poll["bytes"];
            let wanted = &report["expected"][index][p];
            if actual != wanted {
                let mismatch = json!({
                    "field": format!("fields[{index}].polls[{p}].bytes"),
                    "expected": wanted, "actual": actual,
                });
                report["mismatches"].as_array_mut().unwrap().push(mismatch);
            }
        }
        start = end;
    }
    Ok(())
}
