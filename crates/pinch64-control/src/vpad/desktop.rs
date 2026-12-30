// SPDX-License-Identifier: GPL-3.0-or-later

use crate::process::{OwnedChild, exit_code};
use anyhow::Result;
use pinch64_control::Deadline;
use std::{
    fs::File,
    io::{self, Read, Seek},
    process::{Command, Stdio},
    sync::atomic::AtomicBool,
    time::Duration,
};
use tempfile::NamedTempFile;

pub struct Desktop {
    pub child: OwnedChild,
    stderr: File,
}

impl Desktop {
    pub fn start(command: &mut Command) -> Result<Self> {
        let stderr = NamedTempFile::new()?;
        // Independent offsets, with no path left for the child to replace.
        let writer = stderr.reopen()?;
        let stderr = stderr.into_file();
        let child = OwnedChild::start(command.stdout(Stdio::null()).stderr(writer))?;
        Ok(Self { child, stderr })
    }

    pub fn lines(&mut self) -> Result<Vec<String>> {
        let file = &mut self.stderr;
        file.rewind()?;
        let mut bytes = Vec::new();
        let length = file.metadata()?.len();
        file.take(length).read_to_end(&mut bytes)?;
        Ok(String::from_utf8_lossy(&bytes)
            .lines()
            .map(str::to_owned)
            .collect())
    }

    pub fn named(&mut self, timeout: Duration, stop: &AtomicBool) -> Result<bool> {
        let deadline = Deadline::after(timeout)?.cancellable(stop);
        let mut partial = Vec::new();
        loop {
            let done = self.child.exited()?.is_some();
            // Consume fresh stderr without blocking on a pipe. Wait for
            // the newline (or exit) before interpreting a partial suffix.
            let file = &mut self.stderr;
            let fresh = file
                .metadata()?
                .len()
                .saturating_sub(file.stream_position()?);
            file.take(fresh).read_to_end(&mut partial)?;
            let mut start = 0;
            for (i, b) in partial.iter().enumerate() {
                if *b == b'\n' {
                    if partial[start..i].ends_with(b" is controller 1") {
                        return Ok(true);
                    }
                    start = i + 1;
                }
            }
            partial.drain(..start);
            if done {
                return Ok(partial.ends_with(b" is controller 1"));
            }
            if let Err(error) = deadline.pause(Duration::from_millis(20)) {
                if error.kind() == io::ErrorKind::TimedOut {
                    return Ok(false);
                }
                return Err(error.into());
            }
        }
    }

    /// SDL translates SIGINT to its quit event. Bound that path too.
    pub fn finish(&mut self, timeout: Duration) -> Result<i32> {
        self.child.interrupt()?;
        match self.child.wait(Deadline::after(timeout)?) {
            Ok(status) => Ok(exit_code(status)),
            Err(e)
                if e.downcast_ref::<io::Error>()
                    .is_some_and(|e| e.kind() == io::ErrorKind::TimedOut) =>
            {
                Ok(exit_code(self.child.reap()?))
            }
            Err(e) => Err(e),
        }
    }
}

#[cfg(test)]
#[test]
fn discovery_keeps_stderr_and_shutdown_cannot_wait_forever() -> Result<()> {
    let timeout = Duration::from_secs(3);
    let stop = AtomicBool::new(false);
    let mut desktop = Desktop::start(Command::new("sh").args([
        "-c",
        "trap '' INT; echo 'pad is controller 1' >&2; exec sleep 10",
    ]))?;
    assert!(desktop.named(timeout, &stop)?);
    assert_eq!(desktop.finish(Duration::from_millis(200))?, -9);
    assert_eq!(desktop.lines()?, ["pad is controller 1"]);
    let mut other =
        Desktop::start(Command::new("sh").args(["-c", "echo 'pad is controller 2' >&2"]))?;
    assert!(!other.named(timeout, &stop)?);
    assert_eq!(other.finish(timeout)?, 0);
    Ok(())
}
