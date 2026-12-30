// SPDX-License-Identifier: GPL-3.0-or-later

//! The walk has a host deadline separate from the guest field budget. Cargo
//! may leave a compiler or ROM packer behind, so stop the entire group.
//! Files keep a descendant holding an output handle from delaying EOF.

use anyhow::{Context, Result, bail, ensure};
use signal_hook::{
    consts::{SIGINT, SIGTERM},
    flag,
};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    process::{Child, Command, Output},
    sync::{
        Arc, LazyLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

static STOP: LazyLock<Arc<AtomicBool>> = LazyLock::new(Arc::default);
const CLEANUP_GRACE: Duration = Duration::from_secs(5);

pub fn listen() -> Result<()> {
    for signal in [SIGINT, SIGTERM] {
        flag::register(signal, STOP.clone())?;
    }
    Ok(())
}

pub fn check() -> Result<()> {
    ensure!(!STOP.load(Ordering::Relaxed), "interrupted");
    Ok(())
}

#[cfg(unix)]
fn stop_tree(id: u32) -> Result<()> {
    use rustix::process::{Pid, Signal, kill_process_group};
    let group = Pid::from_raw(id as i32).context("invalid child group")?;
    match kill_process_group(group, Signal::KILL) {
        // The entire group may have exited since the last poll.
        Ok(()) | Err(rustix::io::Errno::SRCH) => Ok(()),
        Err(error) => Err(error).context("could not terminate process group"),
    }
}

#[cfg(windows)]
fn stop_tree(id: u32) -> Result<()> {
    use std::process::Stdio;
    let status = pinch64_artifacts::process::bounded(
        Command::new("taskkill.exe")
            .args(["/T", "/F", "/PID", &id.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
        CLEANUP_GRACE,
    )
    .context("could not run taskkill.exe")?;
    ensure!(status.success(), "taskkill.exe failed ({status})");
    Ok(())
}

fn stop(child: &mut Child) -> Result<()> {
    // Only while this child owns the ID. Never kill a reaped process group.
    // Attempt direct termination and bounded reaping even if tree cleanup failed.
    let tree = stop_tree(child.id());
    let leader = pinch64_artifacts::process::terminate(child, CLEANUP_GRACE)
        .context("could not confirm child exit");
    match (tree, leader) {
        (Err(tree), Err(leader)) => bail!("{tree:#}, {leader:#}"),
        (tree, leader) => tree.and(leader),
    }
}

fn bytes(mut file: File, tail: bool) -> Result<Vec<u8>> {
    let len = file.metadata()?.len();
    let start = if tail { len.saturating_sub(2048) } else { 0 };
    file.seek(SeekFrom::Start(start))?;
    let mut out = Vec::new();
    file.take(len - start).read_to_end(&mut out)?;
    Ok(out)
}

pub fn stdin(data: &[u8]) -> Result<File> {
    let mut file = tempfile::tempfile()?;
    file.write_all(data)?;
    file.rewind()?;
    Ok(file)
}

pub fn run(cmd: &mut Command, phase: &str, timeout: Option<u64>) -> Result<Output> {
    check()?;
    let stdout = tempfile::tempfile()?;
    let stderr = tempfile::tempfile()?;
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: the closure only performs the async-signal-safe setsid
        // system call and converts a failure directly from errno.
        unsafe {
            cmd.pre_exec(|| rustix::process::setsid().map(|_| ()).map_err(Into::into));
        }
    }
    let child = cmd
        .stdout(stdout.try_clone()?)
        .stderr(stderr.try_clone()?)
        .spawn()
        .with_context(|| format!("{phase}: cannot start {:?}", cmd.get_program()))?;
    monitor(child, stdout, stderr, phase, timeout, stop)
}

fn monitor(
    mut child: Child,
    stdout: File,
    stderr: File,
    phase: &str,
    timeout: Option<u64>,
    stop: impl FnOnce(&mut Child) -> Result<()>,
) -> Result<Output> {
    let start = Instant::now();
    let (reason, cleanup) = loop {
        match child.try_wait() {
            Ok(Some(_)) if STOP.load(Ordering::Relaxed) => {
                // The child exited during cancellation and has been reaped.
                // Preserve its diagnostic streams without targeting its old ID.
                break ("interrupted".to_owned(), Ok(()));
            }
            Ok(Some(status)) => {
                return Ok(Output {
                    status,
                    stdout: bytes(stdout, false)?,
                    stderr: bytes(stderr, false)?,
                });
            }
            Ok(None) => {}
            Err(error) => break (format!("waiting for child: {error}"), stop(&mut child)),
        }
        if STOP.load(Ordering::Relaxed) {
            break ("interrupted".to_owned(), stop(&mut child));
        }
        if let Some(limit) = timeout
            && start.elapsed().as_secs() >= limit
        {
            break (format!("host timeout after {limit}s"), stop(&mut child));
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    // Cleanup and reading either diagnostic stream can fail independently.
    // Keep the original reason and all available evidence in one error.
    let cleanup = match cleanup {
        Ok(()) => String::new(),
        Err(error) => format!("\ncleanup failed: {error:#}"),
    };
    let tail = |file| match bytes(file, true) {
        Ok(data) => String::from_utf8_lossy(&data).into_owned(),
        Err(error) => format!("<unavailable: {error:#}>"),
    };
    bail!(
        "{phase}: {reason}{cleanup}\nstdout tail: {}\nstderr tail: {}",
        tail(stdout),
        tail(stderr)
    );
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn collects_both_streams_and_keeps_the_status() -> Result<()> {
        let output = run(
            Command::new("/bin/sh").args(["-c", "echo out; echo err >&2; exit 5"]),
            "build",
            Some(2),
        )?;
        assert_eq!(output.status.code(), Some(5));
        assert_eq!(output.stdout, b"out\n");
        assert_eq!(output.stderr, b"err\n");
        Ok(())
    }

    #[test]
    fn cleanup_failure_keeps_original_error_and_both_tails() -> Result<()> {
        let error = monitor(
            Command::new("sleep").arg("10").spawn()?,
            stdin(b"out\n")?,
            stdin(b"err\n")?,
            "building the ROM",
            Some(1),
            |child| {
                pinch64_artifacts::process::terminate(child, CLEANUP_GRACE)?;
                bail!("simulated tree termination failure")
            },
        )
        .unwrap_err()
        .to_string();
        for expected in [
            "building the ROM: host timeout after 1s",
            "simulated tree termination failure",
            "stdout tail: out",
            "stderr tail: err",
        ] {
            assert!(error.contains(expected), "{error}");
        }
        Ok(())
    }

    #[test]
    fn interrupted_child_cleanup_preserves_the_signal_and_captured_output() -> Result<()> {
        // Signal only a disposable test process. Its child remains in a
        // separate session just as Cargo or the emulator would.
        const MARK: &str = "PINCH64_CONFORMANCE_SIGNAL_TEST";
        if std::env::var_os(MARK).is_none() {
            let result = Command::new(std::env::current_exe()?)
                .args([
                    "--exact",
                    "process::tests::interrupted_child_cleanup_preserves_the_signal_and_captured_output",
                ])
                .env(MARK, "1")
                .output()?;
            ensure!(result.status.success(), "{result:?}");
            return Ok(());
        }
        listen()?;
        let running = run(
            Command::new("/bin/sh").args([
                "-c",
                "echo partial; echo failure >&2; kill -INT \"$PPID\"; exec sleep 10",
            ]),
            "running Pinch64",
            Some(3),
        );
        // Reproduce the exit race deterministically with SIGINT already
        // pending and an observed exit. Its process ID is no longer ours.
        let mut done = Command::new("/bin/sh").args(["-c", "exit 0"]).spawn()?;
        assert!(done.wait()?.success());
        let reaped = monitor(
            done,
            stdin(b"partial\n")?,
            stdin(b"failure\n")?,
            "running Pinch64",
            Some(3),
            |_| panic!("cannot target a reaped child"),
        );
        for result in [running, reaped] {
            let error = result.unwrap_err().to_string();
            for expected in [
                "running Pinch64: interrupted",
                "stdout tail: partial",
                "stderr tail: failure",
            ] {
                assert!(error.contains(expected), "{error}");
            }
        }
        Ok(())
    }

    #[test]
    fn timeout_stops_the_group_and_retains_both_tails() -> Result<()> {
        use std::os::unix::net::UnixStream;
        let (mut read, write) = UnixStream::pair()?;
        // Both shell and descendant inherit stdin. EOF must occur before
        // sleep ends, even if only the shell handled a terminal event.
        let script = r#"
            exec 3<&0
            (printf x >&3
             printf 'stdout beginning %4096s stdout tail\n' x
             printf 'stderr beginning %4096s stderr tail\n' x >&2
             exec sleep 10) <&3 &
            wait
        "#;
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", script])
            .stdin(std::os::fd::OwnedFd::from(write));
        let error = run(&mut cmd, "running Pinch64", Some(1))
            .unwrap_err()
            .to_string();
        drop(cmd);
        for text in [
            "running Pinch64",
            "host timeout",
            "stdout tail\n",
            "stderr tail\n",
        ] {
            assert!(error.contains(text), "{error}");
        }
        assert!(!error.contains("beginning"));
        read.set_read_timeout(Some(Duration::from_secs(1)))?;
        let mut marker = [0];
        read.read_exact(&mut marker)?;
        assert_eq!(&marker, b"x");
        assert_eq!(read.read(&mut [0])?, 0);
        Ok(())
    }
}
