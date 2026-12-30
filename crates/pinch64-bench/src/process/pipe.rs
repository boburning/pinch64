// SPDX-License-Identifier: GPL-3.0-or-later

//! Bound both pipe directions and process exit with the same deadline.
//! A helper can exit while a descendant still holds a pipe open. Waiting
//! for the direct child alone cannot then bound an EOF or a blocked write.

use super::{check_running, spawn, stop, wait};
use anyhow::{Context, Result, ensure};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::{Errno, ioctl_fionbio};
use std::{
    io::{self, Read, Write},
    os::fd::AsFd,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// Send private requests only through stdin, never arguments or a file.
pub(crate) fn pipe(
    command: &mut Command,
    input: Option<&[u8]>,
    limit: usize,
    timeout: Duration,
) -> Result<Vec<u8>> {
    command
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    check_running()?;
    let deadline = Instant::now()
        .checked_add(timeout)
        .context("invalid timeout")?;
    let child = spawn(command)?;
    let bytes = exchange(
        child.take_stdout().expect("piped stdout"),
        child.take_stdin(),
        input.unwrap_or_default(),
        limit,
        deadline,
    )
    .map_err(|error| stop(&child, error))?;
    ensure!(wait(&child, Some(deadline))?.success(), "worker failed");
    if Instant::now() > deadline {
        return Err(io::Error::from(io::ErrorKind::TimedOut).into());
    }
    Ok(bytes)
}

fn exchange(
    mut output: impl Read + AsFd,
    mut input: Option<impl Write + AsFd>,
    mut request: &[u8],
    limit: usize,
    deadline: Instant,
) -> io::Result<Vec<u8>> {
    ioctl_fionbio(&output, true)?;
    if let Some(writer) = &input {
        ioctl_fionbio(writer, true)?;
    }
    let mut data = Vec::new();
    let mut buffer = [0; 65536];
    let mut eof = false;
    while !eof || !request.is_empty() {
        check_running()?;
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or(io::ErrorKind::TimedOut)?;
        if request.is_empty() {
            input.take();
        }
        // Wake for either side. The short maximum also lets the signal
        // handler cancel an inherited descriptor after the worker exited.
        let timeout = Timespec::try_from(remaining.min(Duration::from_millis(100))).unwrap();
        let read = PollFd::new(&output, PollFlags::IN);
        let write = input.as_ref().map(|w| PollFd::new(w, PollFlags::OUT));
        let ready = match write {
            Some(write) if eof => poll(&mut [write], Some(&timeout)),
            Some(write) => poll(&mut [read, write], Some(&timeout)),
            None => poll(&mut [read], Some(&timeout)),
        };
        match ready {
            Ok(0) | Err(Errno::INTR) => continue,
            Err(e) => return Err(e.into()),
            Ok(_) => {}
        }
        if let Some(writer) = &mut input {
            match writer.write(request) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(n) => request = &request[n..],
                Err(e) if retry(&e) => {}
                Err(e) => return Err(e),
            }
        }
        if !eof {
            let take = buffer.len().min((limit - data.len()).saturating_add(1));
            match output.read(&mut buffer[..take]) {
                Ok(0) => eof = true,
                Ok(n) if n > limit - data.len() => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "oversized response",
                    ));
                }
                Ok(n) => data.extend_from_slice(&buffer[..n]),
                Err(e) if retry(&e) => {}
                Err(e) => return Err(e),
            }
        }
    }
    Ok(data)
}

fn retry(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_surviving_pipe_writer_cannot_extend_the_sample_deadline() {
        let (read, mut held) = io::pipe().unwrap();
        held.write_all(b"10000000 100\n").unwrap();
        let result = exchange(
            read,
            None::<io::PipeWriter>,
            &[],
            128,
            Instant::now() + Duration::from_millis(50),
        );
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
        drop(held);
    }

    #[test]
    fn drain_and_supply_more_than_a_pipe_buffer_and_enforce_the_exact_limit() {
        let payload = vec![42; 512 * 1024];
        let run = |limit| {
            pipe(
                &mut Command::new("cat"),
                Some(&payload),
                limit,
                Duration::from_secs(10),
            )
        };
        assert_eq!(run(payload.len()).unwrap(), payload);
        assert!(
            run(payload.len() - 1)
                .unwrap_err()
                .to_string()
                .contains("oversized")
        );
    }
}
