// SPDX-License-Identifier: GPL-3.0-or-later

//! Own only the desktop or probe we launched. The desktop can be frozen,
//! even before startup or after acknowledging quit.

use anyhow::Result;
use pinch64_control::{Deadline, Refused, Session};
use serde_json::{Value, json};
use std::{
    cell::OnceCell,
    io,
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
    time::Duration,
};

pub fn private_directory(parent: &Path) -> io::Result<tempfile::TempDir> {
    let mut builder = tempfile::Builder::new();
    // tempfile's default directory mode can allow access by other users.
    #[cfg(unix)]
    {
        use std::{fs::Permissions, os::unix::fs::PermissionsExt};
        builder.permissions(Permissions::from_mode(0o700));
    }
    builder.prefix("pinch64-").tempdir_in(parent)
}

pub struct OwnedChild {
    child: Child,
    // Quit, final reporting and Drop must share one cleanup budget.
    termination: OnceCell<io::Result<()>>,
}

impl OwnedChild {
    pub fn start(command: &mut Command) -> io::Result<Self> {
        // Ctrl+C goes to the supervisor. The child gets a chance to release
        // pads and confirm persistence before the deadline.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(command, 0);
        Ok(Self {
            child: command.stdin(Stdio::null()).spawn()?,
            termination: OnceCell::new(),
        })
    }

    pub fn exited(&mut self) -> io::Result<Option<ExitStatus>> {
        self.child.try_wait()
    }

    pub fn wait(&mut self, deadline: Deadline<'_>) -> Result<ExitStatus> {
        loop {
            deadline.remaining()?;
            if let Some(status) = self.exited()? {
                return Ok(status);
            }
            deadline.pause(Duration::from_millis(10))?;
        }
    }

    /// A matched failure with final files still ends the session. Give
    /// the child the rest of its budget to return its own exit status,
    /// retaining the write failure even if shutdown then times out.
    pub fn quit(
        &mut self,
        mut session: Session,
        deadline: Deadline<'_>,
        report: &mut Value,
    ) -> Result<Value> {
        let result = session.send_until(json!({"op":"quit"}), deadline);
        drop(session);
        if let Err(e) = &result
            && let Some(Refused { reply }) = e.downcast_ref::<Refused>()
            && reply["files"].is_array()
        {
            report["quit_failure"] = json!({"error":reply["error"], "files":reply["files"]});
            let wait = self.wait(deadline);
            let cleanup = self.record_exit(report);
            wait?;
            cleanup?;
        }
        result
    }

    #[cfg(target_os = "linux")]
    pub fn interrupt(&mut self) -> Result<()> {
        use rustix::process::{Pid, Signal, kill_process};
        if self.exited()?.is_none()
            && let Some(pid) = Pid::from_raw(self.child.id() as i32)
            && let Err(e) = kill_process(pid, Signal::INT)
            && self.exited()?.is_none()
        {
            return Err(e.into());
        }
        Ok(())
    }

    pub fn reap(&mut self) -> io::Result<ExitStatus> {
        if let Some(status) = self.exited()? {
            return Ok(status);
        }
        let child = &mut self.child;
        self.termination
            .get_or_init(|| pinch64_artifacts::process::terminate(child, Duration::from_secs(5)))
            .as_ref()
            .map_err(|e| io::Error::new(e.kind(), format!("could not confirm child exit: {e}")))?;
        // Child caches the exit status observed by terminate.
        self.exited()?
            .ok_or_else(|| io::Error::other("missing child exit status"))
    }

    pub fn record_exit(&mut self, report: &mut Value) -> io::Result<()> {
        let status = self.reap().inspect_err(|e| {
            report["cleanup_error"] = json!(e.to_string());
        })?;
        report["exit"] = json!(exit_code(status));
        Ok(())
    }
}

impl Drop for OwnedChild {
    fn drop(&mut self) {
        let _ = self.reap();
    }
}

pub fn exit_code(status: ExitStatus) -> i32 {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return -signal;
        }
    }
    status.code().unwrap_or(1)
}

#[cfg(all(test, unix))]
#[test]
fn failed_cleanup_has_one_budget_and_never_invents_an_exit() -> Result<()> {
    let mut child = OwnedChild::start(Command::new("sleep").arg("60"))?;
    // The shared helper tests the kill/wait race. Model its failed result
    // without requiring a separate privileged account on the build host.
    child
        .termination
        .set(Err(io::ErrorKind::PermissionDenied.into()))
        .unwrap();
    let mut report = json!({"quit_failure": {"files": []}});
    let first = child.record_exit(&mut report);
    let repeated = child.reap();
    let alive = child.exited();
    // Restore supervision before assertions so a failure also reaps sleep.
    child.termination.take();
    let status = child.reap()?;
    assert_eq!(first.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(
        repeated.unwrap_err().kind(),
        io::ErrorKind::PermissionDenied
    );
    assert!(alive?.is_none());
    assert!(report.get("exit").is_none());
    assert!(
        report["cleanup_error"]
            .as_str()
            .unwrap()
            .contains("could not confirm")
    );
    assert_eq!(report["quit_failure"]["files"], json!([]));
    assert_eq!(child.reap()?, status);
    Ok(())
}
