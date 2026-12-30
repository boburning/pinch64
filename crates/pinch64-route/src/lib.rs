// SPDX-License-Identifier: GPL-3.0-or-later

//! Independent readers of v2 cartridge run evidence. No cartridge, route
//! script, machine or network is needed. Validation errors identify a role
//! or index only. Keep report paths, action names and guest data private.

#![forbid(unsafe_code)]

pub mod audio;
mod compare;
pub mod frames;
mod input;
mod request;
pub mod save;
pub mod thread;
mod timing;

pub use compare::{Comparison, ComparisonOptions, Summary, compare};
pub use request::{field_ticks, scanout};

use anyhow::{Result, ensure};
use pinch64_artifacts::{parse_json, read_input};
use serde_json::Value;
use std::path::Path;

/// The same per-input bound applies to raw companion logs.
pub const LIMIT: usize = 64 * 1024 * 1024;

pub fn load(path: &Path) -> Result<Value> {
    parse_json(&read_input(path, LIMIT)?)
}

fn unsigned(value: &Value, max: u64, what: &str) -> Result<u64> {
    let Some(number) = value.as_u64() else {
        anyhow::bail!("{what} is not an unsigned integer in range")
    };
    ensure!(number <= max, "{what} is not an unsigned integer in range");
    Ok(number)
}

fn request(value: &Value, what: &str) -> Result<usize> {
    Ok(unsigned(value, u32::MAX.into(), what)? as usize)
}
