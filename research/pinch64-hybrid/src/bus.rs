// SPDX-License-Identifier: GPL-3.0-or-later

//! Bus logs in files. `pinch64_core::flat::BusLog` says what they hold.

use crate::{Hybrid, Options};
use pinch64_core::flat::{BusLog, Position, Replay};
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

/// What a replay that matched everywhere went through.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Matched {
    pub checkpoints: u64,
    pub at: Position,
}

/// Replay the log at `path` with the engine that the environment asks for.
pub fn replay(path: &Path) -> Result<Matched, String> {
    let file = File::open(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let options = Options::from_environment().unwrap_or_default();
    let mut replay = Replay::new(
        Box::new(BufReader::with_capacity(BUFFER, file)),
        Box::new(Hybrid::new(options)),
    )
    .map_err(|why| why.to_string())?;
    let mut checkpoints = 0;
    while replay
        .next_checkpoint()
        .map_err(|why| why.to_string())?
        .is_some()
    {
        checkpoints += 1;
    }
    Ok(Matched {
        checkpoints,
        at: replay.position(),
    })
}
