// SPDX-License-Identifier: GPL-3.0-or-later

//! Run a child with the caller's working directory, environment and I/O.
//! On timeout or cancellation, stop and reap that direct child.

use std::{
    io,
    process::{Child, Command, ExitStatus},
    thread,
    time::{Duration, Instant},
};

/// Run a bounded control or public check. Callers redirect output to files
/// so the child never waits on a full pipe. Bound cleanup on timeout.
pub fn bounded(command: &mut Command, timeout: Duration) -> io::Result<ExitStatus> {
    let started = Instant::now();
    wait_for(command, || {
        let remaining = timeout.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            Err(io::ErrorKind::TimedOut.into())
        } else {
            Ok(remaining)
        }
    })
}

/// Poll a deadline or a cooperative cancellation flag. On interruption
/// reap the worker before its caller cleans up temporary artifacts.
pub fn wait_for(
    command: &mut Command,
    remaining: impl Fn() -> io::Result<Duration>,
) -> io::Result<ExitStatus> {
    remaining()?;
    let mut child = command.spawn()?;
    let problem = loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Err(error) => break error,
            Ok(None) => {}
        }
        match remaining() {
            Err(error) => break error,
            Ok(delay) => thread::sleep(delay.min(Duration::from_millis(10))),
        }
    };
    match terminate(&mut child, Duration::from_secs(5)) {
        Ok(()) => Err(problem),
        Err(cleanup) => Err(io::Error::new(
            problem.kind(),
            format!("{problem}, could not confirm child exit: {cleanup}"),
        )),
    }
}

/// Stop and reap the direct child within a cleanup grace period. The caller
/// owns any process group. A concurrent natural exit also counts as reaped.
pub fn terminate(child: &mut Child, grace: Duration) -> io::Result<()> {
    let killed = child.kill();
    await_exit(killed, grace, || {
        child.try_wait().map(|status| status.is_some())
    })
}

fn await_exit(
    killed: io::Result<()>,
    grace: Duration,
    mut exited: impl FnMut() -> io::Result<bool>,
) -> io::Result<()> {
    let start = Instant::now();
    loop {
        if exited()? {
            return Ok(());
        }
        let left = grace.saturating_sub(start.elapsed());
        if left.is_zero() {
            killed?;
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "child still running after termination",
            ));
        }
        thread::sleep(left.min(Duration::from_millis(10)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleanup_can_confirm_a_racing_exit_but_cannot_wait_indefinitely() {
        let denied = || Err(io::ErrorKind::PermissionDenied.into());
        assert!(await_exit(denied(), Duration::ZERO, || Ok(true)).is_ok());
        for (request, kind) in [
            (Ok(()), io::ErrorKind::TimedOut),
            (denied(), io::ErrorKind::PermissionDenied),
        ] {
            assert_eq!(
                await_exit(request, Duration::ZERO, || Ok(false))
                    .unwrap_err()
                    .kind(),
                kind
            );
        }
    }

    #[test]
    fn reap_a_live_child_and_accept_its_already_observed_exit() {
        const FLAG: &str = "PINCH64_ARTIFACTS_CHILD_TEST";
        if std::env::var_os(FLAG).is_some() {
            thread::sleep(Duration::from_secs(30));
            return;
        }
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "process::tests::reap_a_live_child_and_accept_its_already_observed_exit",
            ])
            .env(FLAG, "1")
            .spawn()
            .unwrap();
        terminate(&mut child, Duration::from_secs(5)).unwrap();
        assert!(child.try_wait().unwrap().is_some());
        terminate(&mut child, Duration::ZERO).unwrap();
    }
}
