// SPDX-License-Identifier: GPL-3.0-or-later

//! An unattended survey establishes only the Boots level. Confirm each
//! cold launch and classify a guest stop separately from unusable evidence.
//! Keep private reconciliation hashes out of the compatibility inventory.

mod driver;
mod evidence;
mod inventory;
mod recipe;

use crate::{
    catalog::{Catalog, sha1},
    json_report, process,
};
use anyhow::{Context, Result};
use clap::{Args, Subcommand};
use pinch64_artifacts::cartridge;
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, process::ExitCode, time::Duration};

#[derive(Subcommand)]
pub(crate) enum Task {
    /// Compare one private image with the pinned catalog. No emulator run.
    Identify {
        #[arg(value_name = "IMAGE")]
        rom: PathBuf,
    },
    /// Try generic controls, resuming settled observations for the same setup.
    #[command(args_override_self = true)]
    Run(Options),
    /// Add settled observations by image digest, preserving curated records.
    Merge {
        inventory: PathBuf,
        #[arg(long, required = true, value_name = "URL")]
        evidence: Vec<String>,
        records: PathBuf,
    },
}

#[derive(Args)]
pub(crate) struct Options {
    #[arg(long, value_name = "DIR")]
    cache: PathBuf,
    #[arg(long, value_name = "NEW_FILE")]
    out: PathBuf,
    #[arg(long, value_name = "COMMIT")]
    build: String,
    #[arg(long)]
    host: String,
    #[arg(long)]
    renderer: String,
    #[arg(long,value_parser=process::seconds,value_name="SECONDS")]
    timeout: Duration,
    #[arg(long,default_value_t=3600, value_parser=clap::value_parser!(u32).range(60..))]
    fields: u32,
    #[arg(long,default_value_t=1,value_parser=clap::value_parser!(u8).range(1..=32))]
    jobs: u8,
    #[arg(long)]
    expansion_pak: bool,
    /// Include matching catalog identities in the private fragment.
    #[arg(long)]
    matches: bool,
    /// Observation date, defaulting to today in UTC.
    #[arg(long, value_name = "YYYY-MM-DD")]
    date: Option<String>,
    executable: PathBuf,
    #[arg(required = true, value_name = "ROM")]
    roms: Vec<PathBuf>,
}

impl Task {
    pub fn run(self) -> Result<ExitCode> {
        let catalog = Catalog::load()?;
        let result = match self {
            Self::Identify { rom } => identify(&catalog, &rom),
            Self::Run(options) => options.survey(&catalog),
            Self::Merge {
                inventory,
                evidence,
                records,
            } => inventory::merge(&catalog, &inventory, &records, &evidence),
        };
        Ok(result.unwrap_or_else(|error| {
            eprintln!("{error}");
            ExitCode::FAILURE
        }))
    }
}

fn identify(catalog: &Catalog, path: &std::path::Path) -> Result<ExitCode> {
    let image = cartridge::read(path).context("unreadable or invalid cartridge image")?;
    let matched = catalog
        .association(&image, &sha1(&image.bytes))?
        .context("no matching cartridge in the catalog")?;
    json_report(&matched)?;
    Ok(ExitCode::SUCCESS)
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Outcome {
    Passed,
    Failed,
    #[serde(rename = "timed out")]
    Timeout,
    #[serde(rename = "harness error")]
    Unusable,
}

impl Outcome {
    fn label(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::Timeout => "timed out",
            Self::Unusable => "harness error",
        }
    }

    fn settled(self) -> bool {
        matches!(self, Self::Passed | Self::Failed)
    }
}

/// Only the established public fields cross from the survey fragment to
/// the inventory. In particular neither raw diagnostics nor a private
/// archive match is a source of public metadata.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Revision {
    title: String,
    revision: String,
    region: String,
    image: String,
    sha256: String,
    save_board: Option<String>,
    observations: Vec<Observation>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Observation {
    id: String,
    origin: String,
    tested_at: String,
    build: String,
    host: String,
    adapter: String,
    cpu: String,
    rdram_mib: u8,
    setup: String,
    scenario: String,
    level: Option<String>,
    outcome: Outcome,
    result: String,
    limits: String,
    evidence: Vec<String>,
}

fn encoded(value: &impl Serialize) -> Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    Ok(bytes)
}
