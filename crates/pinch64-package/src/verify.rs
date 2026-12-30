// SPDX-License-Identifier: GPL-3.0-or-later
//! Only load packages produced locally or by the trusted build jobs.

mod libretro;
mod player;
pub use player::CheckPlayer;
#[cfg(all(test, target_os = "linux"))]
pub(crate) use player::fixtures;
#[cfg(target_os = "linux")]
pub(crate) use player::unpack;
mod probe;
pub use libretro::CheckLibretro;
pub use probe::Probe;

use anyhow::{Context, Result, ensure};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, ExitStatus},
    thread,
    time::{Duration, Instant},
};

pub(crate) fn single(dir: &Path, prefix: &str, suffix: &str) -> Result<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir)? {
        let item = entry?;
        let name = item.file_name();
        let name = name.to_str().context("non-UTF-8 artifact path")?;
        if name.starts_with(prefix) && name.ends_with(suffix) && item.file_type()?.is_file() {
            found.push(item.path());
        }
    }
    ensure!(
        found.len() == 1,
        "expected one {prefix}*{suffix} in {}",
        dir.display()
    );
    Ok(found.pop().unwrap())
}

fn wait(cmd: &mut Command, limit: Duration) -> Result<ExitStatus> {
    crate::interrupt::check()?;
    let mut child = cmd.spawn()?;
    let deadline = Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) if Instant::now() < deadline && !crate::interrupt::pending() => {
                thread::sleep(Duration::from_millis(50))
            }
            result => {
                let _ = child.kill();
                let _ = child.wait();
                result?;
                crate::interrupt::check()?;
                anyhow::bail!("timed out waiting for {:?}", cmd.get_program());
            }
        }
    }
}
