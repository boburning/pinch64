// SPDX-License-Identifier: GPL-3.0-or-later

//! The observer in pinch64-core owns instruction accounting. Check the file
//! representation independently here, including ordering, totals and targets.

use crate::{input::is_sha, parse_json};
use anyhow::{Result, anyhow, ensure};
use serde_json::Value;

pub(crate) type Pair = (u32, u32);
pub(crate) type Row = (u32, u32, u64);

#[derive(Debug)]
pub struct RetireRecord {
    pub(crate) cartridge: String,
    pub(crate) from_request: u32,
    pub(crate) requests: u32,
    pub(crate) retired: u64,
    pub(crate) idle_skipped: u64,
    pub(crate) idle: Option<Vec<(u32, u64)>>,
    pub(crate) instructions: Vec<Row>,
    pub(crate) targets: Vec<Pair>,
}

pub(crate) fn unsigned<T: TryFrom<u64>>(value: &Value, what: &str) -> Result<T> {
    value
        .as_u64()
        .and_then(|n| n.try_into().ok())
        .ok_or_else(|| anyhow!("{what} is not an unsigned integer in range"))
}

/// Validate a sorted set of instruction pairs once. Counts may be absent
/// (call targets), scalar (retirements) or a triple (CPU fallback paths).
pub(crate) fn pairs<T>(
    rows: &Value,
    width: usize,
    what: &str,
    mut parse: impl FnMut(u32, u32, &[Value]) -> Result<T>,
) -> Result<Vec<T>> {
    let rows = rows
        .as_array()
        .ok_or_else(|| anyhow!("{what} is not a list"))?;
    let mut previous = None;
    let mut result = Vec::with_capacity(rows.len());
    for row in rows {
        let row = row
            .as_array()
            .filter(|r| r.len() == width)
            .ok_or_else(|| anyhow!("an entry of {what} is malformed"))?;
        let pc: u32 = unsigned(&row[0], "a PC")?;
        let word: u32 = unsigned(&row[1], "an instruction word")?;
        ensure!(pc.is_multiple_of(4), "a PC is not word aligned");
        ensure!(
            previous.is_none_or(|prev| prev < (pc, word)),
            "{what} is not in ascending order without repeats"
        );
        previous = Some((pc, word));
        result.push(parse(pc, word, &row[2..])?);
    }
    Ok(result)
}

fn idle(value: &Value, total: u64) -> Result<Vec<(u32, u64)>> {
    let shape = || anyhow!("idle places are not a list of pairs");
    let rows = value.as_array().ok_or_else(shape)?;
    let mut results = Vec::with_capacity(rows.len());
    let mut sum = 0u128;
    for row in rows {
        let row = row.as_array().filter(|r| r.len() == 2).ok_or_else(shape)?;
        let address: u32 = unsigned(&row[0], "an idle address")?;
        let count: u64 = unsigned(&row[1], "an idle count")?;
        ensure!(
            address.is_multiple_of(4),
            "an idle address is not word aligned"
        );
        ensure!(count > 0, "an idle place is listed with no retirement");
        ensure!(
            results.last().is_none_or(|&(prev, _)| prev < address),
            "idle places are not in ascending order without repeats"
        );
        sum += u128::from(count);
        results.push((address, count));
    }
    ensure!(
        sum == u128::from(total),
        "the idle places do not add up to the idle count"
    );
    Ok(results)
}

impl RetireRecord {
    /// A valid empty record may contribute to a multi-record build. On its
    /// own it has no share and cannot qualify a map.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        Self::read(&parse_json(bytes).map_err(|e| anyhow!("record: {e}"))?)
    }

    pub(crate) fn require_retirements(&self) -> Result<()> {
        ensure!(
            self.retired != 0,
            "the record counts no retired instruction"
        );
        Ok(())
    }

    pub fn instructions(&self) -> &[(u32, u32, u64)] {
        &self.instructions
    }

    pub fn call_targets(&self) -> &[(u32, u32)] {
        &self.targets
    }

    pub(crate) fn read(value: &Value) -> Result<Self> {
        let version = value["version"].as_u64();
        ensure!(
            value["format"] == "pinch64-retire-record" && matches!(version, Some(1 | 2)),
            "not a version 1 or 2 retire record"
        );
        ensure!(is_sha(&value["cartridge_sha256"]), "no cartridge SHA-256");
        let from_request = unsigned(&value["from_request"], "the first counted request")?;
        let requests = unsigned(&value["requests"], "the request count")?;
        let retired: u64 = unsigned(&value["retired"], "the retired count")?;
        let idle_skipped = unsigned(&value["idle_skipped"], "the idle count")?;
        let mut sum = 0u128;
        let instructions = pairs(
            &value["instructions"],
            3,
            "instructions",
            |pc, word, row| {
                let n: u64 = unsigned(&row[0], "a count")?;
                ensure!(n > 0, "an instruction is listed with no retirement");
                sum += u128::from(n);
                Ok((pc, word, n))
            },
        )?;
        ensure!(
            sum == u128::from(retired),
            "the counts do not add up to the retired count"
        );
        let targets = pairs(&value["call_targets"], 2, "call targets", |pc, word, _| {
            ensure!(
                instructions
                    .binary_search_by_key(&(pc, word), |&(pc, word, _)| (pc, word))
                    .is_ok(),
                "a call target is not among the retired instructions"
            );
            Ok((pc, word))
        })?;
        let idle = (version == Some(2))
            .then(|| idle(&value["idle"], idle_skipped))
            .transpose()?;
        Ok(Self {
            cartridge: value["cartridge_sha256"].as_str().unwrap().to_owned(),
            from_request,
            requests,
            retired,
            idle_skipped,
            idle,
            instructions,
            targets,
        })
    }
}
