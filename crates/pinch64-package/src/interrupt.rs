// SPDX-License-Identifier: GPL-3.0-or-later
//! Each CLI process runs one command. Catch the first interruption so a
//! native session can reap its child, a preview can report its saved ID,
//! and a producer can dispose of its compiler tree or container.

use anyhow::{Result, ensure};
use signal_hook::{
    consts::{SIGINT, SIGTERM},
    flag,
};
use std::sync::{
    Arc, LazyLock,
    atomic::{AtomicBool, Ordering},
};

pub(crate) static STOP: LazyLock<Arc<AtomicBool>> = LazyLock::new(Arc::default);

static ACTIVE: AtomicBool = AtomicBool::new(false);

pub(crate) fn listen() -> Result<()> {
    for signal in [SIGINT, SIGTERM] {
        flag::register(signal, Arc::clone(&STOP))?;
    }
    ACTIVE.store(true, Ordering::Relaxed);
    Ok(())
}

pub(crate) fn pending() -> bool {
    STOP.load(Ordering::Relaxed)
}

pub(crate) fn check() -> Result<()> {
    ensure!(!pending(), "interrupted");
    Ok(())
}

/// Wait for a foreground build. On Unix give the producer a process
/// group of its own, so a signal sent to the packager alone can also
/// stop Cargo's compiler children before the scratch tree is removed.
pub(crate) fn run(cmd: &mut std::process::Command) -> Result<std::process::ExitStatus> {
    if !ACTIVE.load(Ordering::Relaxed) {
        return Ok(cmd.status()?);
    }
    check()?;
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(cmd, 0);
    let mut child = cmd.spawn()?;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                check()?;
                return Ok(status);
            }
            Ok(None) if !pending() => std::thread::sleep(std::time::Duration::from_millis(20)),
            result => {
                #[cfg(unix)]
                {
                    use rustix::process::{Pid, Signal, kill_process_group};
                    if let Some(pid) = Pid::from_raw(child.id() as i32) {
                        let _ = kill_process_group(pid, Signal::KILL);
                    }
                }
                let _ = child.kill();
                child.wait()?;
                result?;
                anyhow::bail!("interrupted");
            }
        }
    }
}

/// Capture a potentially large stream without waiting on a pipe while the
/// child can still be running. A private file shares the writer's position
/// until the child exits. This also lets tar readers avoid a second copy.
pub(crate) fn capture(cmd: &mut std::process::Command) -> Result<std::fs::File> {
    use std::{io::Seek, process::Stdio};
    let mut data = tempfile::tempfile()?;
    let status = run(cmd
        .stdin(Stdio::null())
        .stdout(data.try_clone()?)
        .stderr(Stdio::inherit()))?;
    ensure!(
        status.success(),
        "{:?} exited with {status}",
        cmd.get_program()
    );
    data.rewind()?;
    Ok(data)
}
