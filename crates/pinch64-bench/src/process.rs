// SPDX-License-Identifier: GPL-3.0-or-later

//! Time the child from launch through exit. Fingerprinting, report parsing,
//! validation and formatting are deliberately outside that interval.

use anyhow::{Context, Result, ensure};
use pinch64_artifacts::digest_reader;
use shared_child::SharedChild;
use std::{
    fs::File,
    io::{self, Read, Seek},
    path::Path,
    process::{Command, ExitStatus, Output},
    sync::{Arc, Mutex, OnceLock, Weak},
    time::{Duration, Instant},
};

static ACTIVE: OnceLock<Mutex<Vec<Weak<SharedChild>>>> = OnceLock::new();
// First failure ends this invocation for all workers, including a
// survey with several cases in flight. A normal timeout is recoverable
// only when the timed-out child is known to have exited.
static STOP: OnceLock<Abort> = OnceLock::new();

#[derive(Clone, Copy)]
enum Abort {
    Interrupted,
    Unconfirmed,
}

impl Abort {
    fn error(self) -> io::Error {
        match self {
            Self::Interrupted => io::ErrorKind::Interrupted.into(),
            Self::Unconfirmed => io::Error::other("could not confirm worker exit, ending run"),
        }
    }
}

/// Opt in from commands that own temporary files or a sequence of launches.
/// The signal thread can stop a live child while the main thread is inside
/// a blocking wait. The spawning thread remains responsible for reaping it.
pub(crate) fn interruptible() -> Result<()> {
    let active = ACTIVE.get_or_init(Mutex::default);
    ctrlc::set_handler(move || {
        let _ = STOP.set(Abort::Interrupted);
        for child in active.lock().unwrap().iter().filter_map(Weak::upgrade) {
            let _ = child.kill();
        }
    })
    .context("could not install the interruption handler")
}

pub(crate) fn check_running() -> io::Result<()> {
    STOP.get().map_or(Ok(()), |&why| Err(why.error()))
}

pub(crate) fn fingerprint(path: &Path) -> Result<String> {
    ensure!(path.is_file(), "expected a regular input file");
    digest_reader(File::open(path)?).context("could not fingerprint an input")
}

pub(crate) fn seconds(input: &str) -> Result<Duration, &'static str> {
    input
        .parse::<f64>()
        .ok()
        .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok())
        .filter(|&limit| !limit.is_zero() && Instant::now().checked_add(limit).is_some())
        .ok_or("expected a positive finite timeout in seconds")
}

/// Wait for an exit notification. Adding a poll interval to every measurement
/// can overwhelm the effect under study. A timeout or a failed wait reaps
/// the direct child before returning.
pub(crate) fn timed(
    command: &mut Command,
    timeout: Option<Duration>,
) -> io::Result<(ExitStatus, Duration)> {
    check_running()?;
    let started = Instant::now();
    let deadline = timeout
        .map(|limit| {
            started
                .checked_add(limit)
                .ok_or(io::ErrorKind::InvalidInput)
        })
        .transpose()?;
    let child = spawn(command)?;
    let status = wait(&child, deadline)?;
    Ok((status, started.elapsed()))
}

fn spawn(command: &mut Command) -> io::Result<Arc<SharedChild>> {
    let child = Arc::new(SharedChild::spawn(command)?);
    if let Some(active) = ACTIVE.get() {
        let mut active = active.lock().unwrap();
        // A signal either sees this child in the list or sets STOP before
        // this check, including when it arrived inside spawn().
        if let Err(error) = check_running() {
            drop(active);
            return Err(stop(&child, error));
        }
        active.retain(|child| child.strong_count() != 0);
        active.push(Arc::downgrade(&child));
    }
    Ok(child)
}

fn wait(child: &SharedChild, deadline: Option<Instant>) -> io::Result<ExitStatus> {
    let outcome = match deadline {
        Some(deadline) => child.wait_deadline(deadline),
        None => child.wait().map(Some),
    };
    let error = match outcome {
        Ok(Some(status)) => return check_running().map(|()| status),
        Ok(None) => io::ErrorKind::TimedOut.into(),
        Err(error) => error,
    };
    Err(stop(child, error))
}

// Keep normal measurements on the native exit notification path. Bound
// only cleanup after a wait, read or write has already failed.
fn stop(child: &SharedChild, error: io::Error) -> io::Error {
    let killed = child.kill();
    let cleanup = match child.wait_timeout(Duration::from_secs(5)) {
        Ok(Some(_)) => return error,
        Ok(None) => killed
            .err()
            .unwrap_or_else(|| io::ErrorKind::TimedOut.into()),
        Err(problem) => problem,
    };
    failed_cleanup(&STOP, error, cleanup)
}

fn failed_cleanup(stop: &OnceLock<Abort>, primary: io::Error, cleanup: io::Error) -> io::Error {
    let _ = stop.set(Abort::Unconfirmed);
    io::Error::other(format!(
        "{primary}, could not confirm child exit: {cleanup}"
    ))
}

#[cfg(test)]
#[test]
fn unconfirmed_exit_ends_every_case_instead_of_scoring_an_ordinary_timeout() {
    let stop = OnceLock::new();
    let failure = failed_cleanup(
        &stop,
        io::ErrorKind::TimedOut.into(),
        io::ErrorKind::PermissionDenied.into(),
    );
    assert_eq!(failure.kind(), io::ErrorKind::Other);
    assert!(failure.to_string().contains("could not confirm child exit"));
    let _ = stop.set(Abort::Interrupted);
    assert_eq!(stop.get().unwrap().error().kind(), io::ErrorKind::Other);
}

/// Separate anonymous files let the guest report and renderer diagnostics
/// stream without pipe backpressure or a reader thread inside each sample.
pub(crate) fn capture(
    command: &mut Command,
    timeout: Option<Duration>,
) -> io::Result<(Output, Duration)> {
    let mut stdout = tempfile::tempfile()?;
    let mut stderr = tempfile::tempfile()?;
    command
        .stdout(stdout.try_clone()?)
        .stderr(stderr.try_clone()?);
    let (status, elapsed) = timed(command, timeout)?;
    let mut output = Output {
        status,
        stdout: vec![],
        stderr: vec![],
    };
    stdout.rewind()?;
    stdout.read_to_end(&mut output.stdout)?;
    stderr.rewind()?;
    stderr.read_to_end(&mut output.stderr)?;
    Ok((output, elapsed))
}

#[cfg(target_os = "linux")]
mod pipe;
#[cfg(target_os = "linux")]
pub(crate) use pipe::pipe;
