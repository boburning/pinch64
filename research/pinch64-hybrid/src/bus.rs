// SPDX-License-Identifier: GPL-3.0-or-later

//! Bus logs in files. `pinch64_core::flat::BusLog` says what they hold.

use crate::{Hybrid, Options};
use pinch64_core::flat::{BusLog, BusLogSummary, Replay, Replayed};
use std::fs::File;
use std::io::{BufReader, BufWriter};
use std::path::Path;

const BUFFER: usize = 1 << 20;

/// The log to write for `PINCH64_BUS_LOG=FILE`, a new file or a named pipe.
pub fn log_from_environment() -> Result<Option<BusLog>, String> {
    let Some(path) = std::env::var_os("PINCH64_BUS_LOG") else {
        return Ok(None);
    };
    let pipe = std::fs::metadata(&path).is_ok_and(|found| {
        use std::os::unix::fs::FileTypeExt;
        found.file_type().is_fifo()
    });
    let mut options = File::options();
    options.write(true);
    if !pipe {
        options.create_new(true);
    }
    let file = options
        .open(&path)
        .map_err(|error| format!("PINCH64_BUS_LOG {}: {error}", path.display()))?;
    let sink = BufWriter::with_capacity(BUFFER, file);
    Ok(Some(BusLog::new(Box::new(sink))))
}

fn hex(digest: [u8; 32]) -> String {
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// What identifies a recording, as one line of JSON. Keep it apart from the
/// log: a replay of a log that was cut or begins again cannot tell by itself.
pub fn identity(summary: &BusLogSummary) -> String {
    line(
        summary.at.retired,
        summary.at.faults,
        summary.starts,
        summary.checkpoints,
        &hex(summary.sha256),
    )
}

/// The same for what a replay went through.
pub fn replayed(replayed: &Replayed) -> String {
    line(
        replayed.at.retired,
        replayed.at.faults,
        replayed.starts,
        replayed.checkpoints,
        &replayed.sha256.map(hex).unwrap_or_default(),
    )
}

fn line(retired: u64, faults: u64, starts: u64, checkpoints: u64, sha256: &str) -> String {
    format!(
        "{{\"format\":\"pinch64-bus-log\",\"version\":1,\"retired\":{retired},\"faults\":{faults},\"starts\":{starts},\"checkpoints\":{checkpoints},\"sha256\":\"{sha256}\"}}"
    )
}

/// Replay the log at `path` with the engine that the environment asks for.
/// With the `expected` identity of its recording, anything else fails.
pub fn replay(path: &Path, expected: Option<&str>) -> Result<Replayed, String> {
    let file = File::open(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let options = Options::from_environment().unwrap_or_default();
    let mut replay = Replay::new(
        Box::new(BufReader::with_capacity(BUFFER, file)),
        Box::new(Hybrid::new(options)),
    )
    .map_err(|why| why.to_string())?;
    while replay
        .next_checkpoint()
        .map_err(|why| why.to_string())?
        .is_some()
    {}
    let found = replay.replayed();
    match expected {
        Some(expected) if expected.trim() != replayed(&found) => Err(format!(
            "every checkpoint matches, but this is not the recording: {}",
            replayed(&found)
        )),
        _ => Ok(found),
    }
}
