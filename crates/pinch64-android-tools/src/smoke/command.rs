// SPDX-License-Identifier: GPL-3.0-or-later

use super::{Reason, require};
use anyhow::{Context, Result};
use std::{
    io::{self, Read, Write},
    os::unix::process::CommandExt,
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

pub trait Transport {
    fn execute(
        &mut self,
        args: &[&str],
        data: &[u8],
        timeout: Duration,
        cleanup: bool,
    ) -> Result<Vec<u8>>;
}

pub struct Adb {
    serial: String,
    port: u16,
    stop: Arc<AtomicBool>,
}

impl Adb {
    pub fn new(serial: String, port: u16, stop: Arc<AtomicBool>) -> Self {
        Self { serial, port, stop }
    }
}

impl Transport for Adb {
    fn execute(
        &mut self,
        args: &[&str],
        data: &[u8],
        timeout: Duration,
        cleanup: bool,
    ) -> Result<Vec<u8>> {
        capture(
            Command::new("adb")
                .args([
                    "-H",
                    "localhost",
                    "-P",
                    &self.port.to_string(),
                    "-s",
                    &self.serial,
                ])
                .args(args),
            data,
            timeout,
            (!cleanup).then_some(&self.stop),
            true,
        )
    }
}

/// No retries. A stale tap or a repeated append changes the device state.
/// Write and drain concurrently so stalled transfers obey the same deadline
/// as the child. Stop only the process group created for this invocation.
pub fn capture(
    cmd: &mut Command,
    input: &[u8],
    timeout: Duration,
    stop: Option<&AtomicBool>,
    output: bool,
) -> Result<Vec<u8>> {
    let end = Instant::now() + timeout;
    let check = || {
        require(
            !stop.is_some_and(|s| s.load(Ordering::Relaxed)),
            "interrupted",
        )?;
        require(Instant::now() < end, "command timed out")
    };
    check()?;
    cmd.stdin(if input.is_empty() {
        Stdio::null()
    } else {
        Stdio::piped()
    })
    .stdout(if output {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stderr(Stdio::null())
    .process_group(0);
    let mut child = cmd.spawn().map_err(|_| Reason("command unavailable"))?;
    let (send, recv) = mpsc::channel();
    if let Some(mut input_pipe) = child.stdin.take() {
        let bytes = input.to_vec();
        let tx = send.clone();
        thread::spawn(move || {
            let _ = tx.send(input_pipe.write_all(&bytes).map(|_| Vec::new()));
        });
    }
    if let Some(output) = child.stdout.take() {
        let tx = send.clone();
        thread::spawn(move || {
            let mut response = Vec::new();
            let result = output
                .take(128 * 1024 * 1024 + 1)
                .read_to_end(&mut response);
            let _ = tx.send(result.and_then(|_| {
                if response.len() > 128 * 1024 * 1024 {
                    return Err(io::Error::other("oversized response"));
                }
                Ok(response)
            }));
        });
    }
    drop(send);
    let mut bytes = Vec::new();
    let mut done = false;
    let result = (|| -> Result<()> {
        loop {
            check()?;
            if !done && let Some(status) = child.try_wait()? {
                done = true;
                require(status.success(), "command failed")?;
            }
            match recv.try_recv() {
                Ok(reply) => bytes.extend(reply?),
                Err(mpsc::TryRecvError::Disconnected) if done => return Ok(()),
                Err(_) => thread::sleep(Duration::from_millis(10)),
            }
        }
    })();
    if !done {
        crate::linux::terminate(&mut child).context("reap")?;
    }
    result?;
    Ok(bytes)
}
