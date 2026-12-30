// SPDX-License-Identifier: GPL-3.0-or-later

//! Bind both operations to the same executable and the same launch policy.

use super::Explorer;
use crate::process::wait_for;
use anyhow::{Result, anyhow, bail, ensure};
use std::{
    ffi::OsString,
    fs::File,
    io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::Ordering,
    time::Duration,
};

pub(super) fn resolve(binary: &Path) -> Result<PathBuf> {
    // Keep ./name distinct from a bare name. Hash and execute the file
    // selected by the host PATH search (including PATHEXT on Windows).
    which::which(binary)
        .ok()
        .and_then(|path| path.canonicalize().ok())
        .filter(|path| path.is_file())
        .ok_or_else(|| anyhow!("could not resolve the pinch64 binary"))
}

pub(super) fn file_digest(path: &Path) -> Result<String> {
    ensure!(
        path.is_file() && !path.is_symlink(),
        "an expected file is missing or incomplete"
    );
    let source = File::open(path)?;
    ensure!(
        source.metadata()?.len() > 0,
        "an expected file is missing or incomplete"
    );
    Ok(crate::input::digest_reader(source)?)
}

pub(super) enum Output<'a> {
    Play { start: u32 },
    Dump { size: usize, path: &'a Path },
}

pub(super) struct Runner<'a> {
    request: &'a Explorer<'a>,
    binary: PathBuf,
    // Never unlock explicitly. The lifetime of the open description,
    // including the worker's copy on Unix, owns the lock.
    _lock: File,
}

impl<'a> Runner<'a> {
    pub fn lock(request: &'a Explorer<'a>, binary: PathBuf) -> Result<Self> {
        let path = request.work.join(".run.lock");
        ensure!(
            !path.is_symlink() && (!path.exists() || path.is_file()),
            "the work directory has an invalid run lock"
        );
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        lock.try_lock().map_err(|e| match e {
            std::fs::TryLockError::WouldBlock => anyhow!("another run is using the work directory"),
            std::fs::TryLockError::Error(_) => anyhow!("could not lock the work directory"),
        })?;
        Ok(Self {
            request,
            binary,
            _lock: lock,
        })
    }

    fn stopped(&self) -> bool {
        self.request
            .interrupted
            .is_some_and(|flag| flag.load(Ordering::Relaxed))
    }

    pub fn check(&self) -> Result<()> {
        ensure!(!self.stopped(), "exploration interrupted");
        Ok(())
    }

    pub fn invoke(
        &self,
        fields: u32,
        folder: &Path,
        state: Option<&Path>,
        output: Output<'_>,
    ) -> Result<()> {
        self.check()?;
        // Play and dump reconstruction inherit the same host overrides.
        // Only the separate native timing trial sanitizes those variables.
        let mut child = Command::new(&self.binary);
        child
            .args(["cartridge", "run", "--format", "json"])
            .args(self.request.launch())
            .arg("--fields")
            .arg(fields.to_string())
            .arg("--input")
            .arg(folder.join("input.script"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        match output {
            Output::Play { start } => {
                let mut destination = OsString::from(format!("{}=", fields - 1));
                destination.push(folder.join("state"));
                child
                    .arg("--retire-record")
                    .arg(folder.join("retire.json"))
                    .arg("--retire-from")
                    .arg(start.to_string())
                    .arg("--state-out")
                    .arg(destination);
            }
            Output::Dump { size, path } => {
                child
                    .arg("--memory")
                    .arg(format!("0:{size:#x}"))
                    .arg("--memory-out")
                    .arg(path);
            }
        }
        if let Some(state) = state {
            child.arg("--state").arg(state);
        }
        child.arg(self.request.image);
        // cartridge run reads only its argument files. Use its otherwise
        // unused stdin to keep the POSIX lock alive after a killed parent.
        #[cfg(unix)]
        child.stdin(Stdio::from(self._lock.try_clone()?));
        let result = wait_for(&mut child, || {
            if self.stopped() {
                Err(io::ErrorKind::Interrupted.into())
            } else {
                Ok(Duration::MAX)
            }
        });
        self.check()?;
        let status = result.map_err(|_| anyhow!("could not run the pinch64 binary"))?;
        if !status.success() {
            if let Some(code) = status.code() {
                bail!("a pinch64 run ended with status {code}");
            }
            bail!("a pinch64 run was interrupted");
        }
        Ok(())
    }
}
