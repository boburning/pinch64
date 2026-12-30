// SPDX-License-Identifier: GPL-3.0-or-later
//! Pinch64's developer-side package tools. Nothing here links into a player or core.

use anyhow::{Context, Result, ensure};
use std::process::{Command, Stdio};

pub mod advisories;
pub mod appimage;
mod archive;
mod build;
mod core;
mod driver;
pub use driver::Driver;
mod guest;
mod interrupt;
mod notices;
mod runtime;
mod stage;
mod training;
pub mod verify;
pub use build::BuildArgs;
pub mod inputs;
mod platform;
mod player;
pub use player::Player;
pub mod release;
mod source;

const LINUX: &str = "x86_64-unknown-linux-gnu";
const WINDOWS: &str = "x86_64-pc-windows-msvc";
const SUBMODULE: &str = "third_party/parallel-rdp-standalone";
const EXPORT: &str = "https://github.com/Themaister/parallel-rdp-standalone";

// Never print a build environment (Command's Debug representation includes it).
fn output(command: &mut Command) -> Result<String> {
    interrupt::check()?;
    let result = command
        .stderr(Stdio::inherit())
        .output()
        .with_context(|| format!("running {:?}", command.get_program()))?;
    let program = command.get_program();
    ensure!(
        result.status.success(),
        "{program:?} exited with {}",
        result.status
    );
    String::from_utf8(result.stdout).with_context(|| format!("expected UTF-8 from {program:?}"))
}

fn check(command: &mut Command) -> Result<()> {
    let status =
        interrupt::run(command).with_context(|| format!("running {:?}", command.get_program()))?;
    ensure!(
        status.success(),
        "{:?} exited with {status}",
        command.get_program()
    );
    Ok(())
}

fn json_bytes(value: &serde_json::Value) -> Result<Vec<u8>> {
    let mut object = value.clone();
    object.sort_all_objects();
    let mut bytes = serde_json::to_vec_pretty(&object)?;
    bytes.push(b'\n');
    Ok(bytes)
}
