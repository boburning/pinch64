// SPDX-License-Identifier: GPL-3.0-or-later
//! The plan runs at the workflow revision. Notice text and assembly use the selected
//! revision. A plain contract marker lets the former check the latter without running it.

use crate::inputs::hex;
use anyhow::{Result, ensure};
use clap::Subcommand;
use pinch64_ci::GitHub;
use sha2::{Digest, Sha256};
use std::{path::PathBuf, process::ExitCode};

mod assemble;
mod changes;
mod history;
mod plan;
mod preview;
pub use preview::Preview;
mod workflow;

const CONTRACT: &str = include_str!("../../../tools/package/release-contract");
const SUMS: &str = "SHA256SUMS";

#[derive(Subcommand)]
pub enum Release {
    /// Select a tag from the chosen commit, release history and reserved names.
    Plan(plan::Args),
    /// Check the workflow revision, chosen candidate, Required and publication gates.
    Qualify,
    /// Recheck the inventory, current attempt, blockers and tag before gh release create.
    AuthorizeUpload {
        #[arg(long)]
        dir: PathBuf,
        #[arg(long)]
        manifest: PathBuf,
    },
    /// Recheck the tag after upload and update the job summary.
    ConfirmUpload,
    /// Bind artifact receipts and stage a complete, checksummed release set.
    Assemble(assemble::Args),
    /// Read the complete interval since the previous application preview.
    Changes {
        #[arg(long)]
        tag: String,
        #[arg(long)]
        commit: String,
    },
    /// Print the public names, in checksum order, followed by SHA256SUMS.
    Inventory {
        #[arg(long)]
        tag: String,
    },
}

impl Release {
    pub fn run(self) -> ExitCode {
        let code = match &self {
            Self::Plan(_) => 3,
            _ => 1,
        };
        let result: Result<()> = (|| {
            match self {
                Self::Inventory { tag } => println!("{}", inventory(&tag)?.join("\n")),
                Self::Qualify => workflow::qualify()?,
                Self::AuthorizeUpload { dir, manifest } => {
                    workflow::authorize_upload(&dir, &manifest)?
                }
                Self::ConfirmUpload => workflow::confirm_upload()?,
                Self::Assemble(args) => {
                    for name in args.assemble()? {
                        println!("release/{name}");
                    }
                }
                Self::Changes { tag, commit } => println!(
                    "{}",
                    serde_json::to_string(&changes::Changes::collect(&tag, &commit)?)?
                ),
                Self::Plan(args) => {
                    let selection = args.read(&mut GitHub::default())?;
                    print!("{}", selection.report());
                }
            }
            Ok(())
        })();
        match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("release: {error:#}");
                ExitCode::from(if error.is::<plan::Blocked>() { 1 } else { code })
            }
        }
    }
}

pub(crate) fn version_numbers(version: &str) -> Option<[u64; 3]> {
    let mut parts = version.split('.');
    let mut numbers = [0; 3];
    for n in &mut numbers {
        let text = parts.next()?;
        if !text.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        *n = text.parse().ok()?;
    }
    parts.next().is_none().then_some(numbers)
}

pub(crate) fn preview(tag: &str) -> Option<([u64; 3], u64)> {
    let (version, suffix) = tag.strip_prefix('v')?.split_once("-preview.")?;
    if suffix.starts_with('0') || !suffix.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some((version_numbers(version)?, suffix.parse().ok()?))
}

fn inventory(tag: &str) -> Result<Vec<String>> {
    ensure!(preview(tag).is_some(), "not a preview tag: {tag}");
    let v = &tag[1..];
    Ok(vec![
        format!("Pinch64-{v}-Windows-x64.zip"),
        format!("Pinch64-{v}-Linux-x64.tar.gz"),
        format!("Pinch64-RetroArch-core-{v}-Windows-x64.zip"),
        format!("Pinch64-RetroArch-core-{v}-Linux-x64.zip"),
        format!("Pinch64-{v}-source.tar.gz"),
        format!("Pinch64-{v}-Linux-x64.AppImage"),
        format!("Pinch64-{v}-AppImage-runtime-source.tar.gz"),
        format!("Pinch64-{v}-debug-symbols.zip"),
        SUMS.to_owned(),
    ])
}

fn digest(data: impl AsRef<[u8]>) -> String {
    hex(&Sha256::digest(data))
}

pub(crate) fn is_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}
