// SPDX-License-Identifier: GPL-3.0-or-later

use anyhow::{Context, Result, bail};
use std::{
    marker::PhantomData,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    rc::Rc,
};
use windows::{
    Win32::{
        Foundation::{HANDLE, WAIT_ABANDONED, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject},
    },
    core::HSTRING,
};

// This is also the name used by existing .NET launchers. Retain both the
// global namespace and the exact spelling across sessions and checkouts.
const NAME: &str = r"Global\Pinch64.Benchmark";

pub(super) struct Guard {
    handle: OwnedHandle,
    // Windows ties mutex ownership to the thread, not merely to a handle.
    _owner: PhantomData<Rc<()>>,
}

impl Drop for Guard {
    fn drop(&mut self) {
        // SAFETY: the successful wait ran on this thread. The handle is
        // still live and OwnedHandle closes it after the release.
        if unsafe { ReleaseMutex(HANDLE(self.handle.as_raw_handle())) }.is_err() {
            eprintln!("Could not release the benchmark lease. Check host activity.");
        }
    }
}

fn open(name: &str) -> Result<OwnedHandle> {
    // SAFETY: CreateMutexW copies the provided name during the call. Default
    // security attributes create a non-inheritable handle. Transfer the
    // returned handle into exactly one owner, including on a timeout.
    unsafe {
        let handle = CreateMutexW(None, false, &HSTRING::from(name))
            .context("cannot open the global benchmark mutex")?;
        Ok(OwnedHandle::from_raw_handle(handle.0))
    }
}

fn wait(handle: OwnedHandle, ms: u32) -> Result<(Guard, bool)> {
    // SAFETY: handle is a live mutex, borrowed for the duration of the wait.
    let status = unsafe { WaitForSingleObject(HANDLE(handle.as_raw_handle()), ms) };
    let abandoned = match status {
        WAIT_OBJECT_0 => false,
        WAIT_ABANDONED => true,
        WAIT_TIMEOUT => bail!("another launcher holds the Pinch64 benchmark lease"),
        WAIT_FAILED => {
            return Err(std::io::Error::last_os_error()).context("benchmark mutex wait failed");
        }
        _ => bail!("unexpected benchmark mutex wait result"),
    };
    Ok((
        Guard {
            handle,
            _owner: PhantomData,
        },
        abandoned,
    ))
}

pub(super) fn acquire(seconds: u32) -> Result<Guard> {
    let (guard, abandoned) = wait(open(NAME)?, seconds * 1000)?;
    if abandoned {
        eprintln!(
            "The previous benchmark launcher exited while holding the lease. Check for surviving workloads."
        );
    }
    // Console signals reach both launcher and child. Keep the launcher
    // alive until the synchronous child exits, even when it needs time
    // for its own cleanup. Never pass the mutex to a child process.
    crate::process::interruptible()?;
    Ok(guard)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        env,
        process::{self, Command},
    };

    #[test]
    fn two_processes_contend_and_an_abandoned_owner_is_recoverable() -> Result<()> {
        // Use a distinct global object. A failing test must never interfere
        // with an actual measurement, including on a shared workstation.
        const PROBE: &str = "PINCH64_LEASE_PROBE";
        if let Ok(mode) = env::var(PROBE) {
            let id = env::var("PINCH64_PROBE_PARENT")?.parse::<u32>()?;
            let handle = open(&format!(r"Global\Pinch64.Benchmark.Test.{id}"))?;
            if mode == "contend" {
                assert!(wait(handle, 0).is_err_and(|e| e.to_string().contains("another launcher")));
                return Ok(());
            }
            assert_eq!(mode, "abandon");
            let (_owned, abandoned) = wait(handle, 0)?;
            assert!(!abandoned);
            process::exit(0); // no destructors, like a launcher that crashed
        }
        assert_eq!(NAME, r"Global\Pinch64.Benchmark");
        let id = process::id();
        let name = format!("{NAME}.Test.{id}");
        // An open handle preserves the kernel object when its owner dies.
        let observer = open(&name)?;
        let (first, abandoned) = wait(open(&name)?, 0)?;
        assert!(!abandoned);
        let child = |mode: &str| -> Result<()> {
            const CASE: &str = "windows::lease::tests::two_processes_contend_and_an_abandoned_owner_is_recoverable";
            // Keep the nested libtest harness out of the parent's pass count.
            let result = Command::new(env::current_exe()?)
                .args(["--exact", CASE, "--color", "never", "--format", "pretty"])
                .env(PROBE, mode)
                .env("PINCH64_PROBE_PARENT", id.to_string())
                .output()?;
            assert!(result.status.success(), "{result:?}");
            if mode == "contend" {
                // An empty filter selection can also exit successfully.
                let pass = format!("test {CASE} ... ok");
                assert!(
                    String::from_utf8_lossy(&result.stdout)
                        .lines()
                        .any(|l| l == pass),
                    "{result:?}"
                );
            }
            Ok(())
        };
        child("contend")?;
        drop(first);
        child("abandon")?;
        let (restored, abandoned) = wait(observer, 1000)?;
        assert!(abandoned);
        drop(restored);
        let (_, abandoned) = wait(open(&name)?, 0)?;
        assert!(!abandoned);
        Ok(())
    }
}
