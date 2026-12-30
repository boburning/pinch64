// SPDX-License-Identifier: GPL-3.0-or-later

mod doctor;
mod setup;
mod skills;

use anyhow::Result;
use clap::{Parser, Subcommand};
use serde::Deserialize;

#[derive(Parser)]
#[command(bin_name = "cargo xtask")]
struct Cli {
    #[command(subcommand)]
    command: Task,
}

#[derive(Subcommand)]
enum Task {
    /// Check the selected tools without installing or updating anything.
    Doctor {
        #[arg(value_enum, default_value = "rust")]
        workflow: doctor::Workflow,
    },
    /// Check agent skills, their provenance and generated mirrors, and the
    /// local links of skills and guides.
    Skills(skills::Options),
    /// Install workflow helpers. OS libraries, SDK licenses and devices remain local.
    Setup {
        #[command(subcommand)]
        tools: setup::Tools,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct Pins {
    actionlint: Release,
    cargo_deny: Release,
    cargo_ndk: CargoTool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Release {
    version: String,
    linux_x64_sha256: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CargoTool {
    version: String,
}

fn pins() -> Result<Pins> {
    Ok(toml::from_str(include_str!(
        "../../../tools/ci/aux-tools.toml"
    ))?)
}

const TARGETS: [&str; 2] = ["aarch64-linux-android", "x86_64-linux-android"];

fn main() -> Result<()> {
    match Cli::parse().command {
        Task::Doctor { workflow } => doctor::check(workflow, &pins()?),
        Task::Skills(options) => options.run(),
        Task::Setup { tools } => tools.install(&pins()?),
    }
}
