// SPDX-License-Identifier: GPL-3.0-or-later

//! Git discovery, bounded local subprocesses and private clone state.

use anyhow::{Context, Result, bail, ensure};
use rustix::fs::OFlags;
use rustix::process::{Pid, Signal, getuid, kill_process_group};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::env;
use std::fs::{DirBuilder, File, OpenOptions, Permissions};
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};
use tempfile::NamedTempFile;

pub const GIT_TIMEOUT: Duration = Duration::from_secs(5);

/// Git and rustfmt are observers, separate from the explicit local check.
/// Drain their output concurrently, including while writing staged source
/// to rustfmt. Do not print or retain captured diagnostics.
pub fn capture(
    cmd: &mut Command,
    timeout: Duration,
    input: Option<Vec<u8>>,
) -> Result<(ExitStatus, Vec<u8>)> {
    let deadline = Instant::now() + timeout;
    let mut child = cmd
        .process_group(0)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut stdout = child.stdout.take().unwrap();
    let (send, receive) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = vec![];
        let _ = send.send(stdout.read_to_end(&mut bytes).map(|_| bytes));
    });
    if let Some(mut stdin) = child.stdin.take() {
        thread::spawn(move || {
            let _ = stdin.write_all(&input.unwrap());
        });
    }
    // Don't reap until output closes. If a stalled child spawned a helper,
    // its process group still belongs to us at the deadline.
    if let Ok(output) = receive.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        loop {
            if let Some(status) = child.try_wait()? {
                return Ok((status, output?));
            }
            if Instant::now() >= deadline {
                break;
            }
            thread::sleep(Duration::from_millis(1));
        }
    }
    let _ = kill_process_group(Pid::from_child(&child), Signal::KILL);
    let _ = child.kill();
    child.wait()?;
    bail!("Local observer timed out")
}

/// Invoke only tools on the user's absolute PATH outside this checkout.
/// An explicit runner command, in contrast, inherits the selected environment.
pub fn observer(name: &str) -> Result<Command> {
    let cwd = env::current_dir()?;
    let root = cwd.ancestors().find(|dir| dir.join(".git").exists());
    let path = env::var_os("PATH").context("Missing PATH")?;
    let mut dirs = Vec::new();
    let mut selected = None;
    for dir in env::split_paths(&path).filter(|d| d.is_absolute()) {
        let candidate = dir.join(name);
        if let Some(base) = root
            && (dir.starts_with(base)
                || dir.canonicalize().is_ok_and(|p| p.starts_with(base))
                || candidate.canonicalize().is_ok_and(|p| p.starts_with(base)))
        {
            continue;
        }
        if selected.is_none()
            && candidate
                .metadata()
                .is_ok_and(|m| m.is_file() && m.mode() & 0o111 != 0)
        {
            selected = Some(candidate);
        }
        dirs.push(dir);
    }
    let mut cmd = Command::new(selected.context("Local observer unavailable")?);
    cmd.env("PATH", env::join_paths(dirs)?);
    Ok(cmd)
}

pub fn git_status(dir: &Path, args: &[&str], timeout: Duration) -> Result<(ExitStatus, Vec<u8>)> {
    capture(
        observer("git")?
            .current_dir(dir)
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .args(["--no-optional-locks", "-c", "core.fsmonitor=false"])
            .args(args),
        timeout,
        None,
    )
}

pub fn git_timed(dir: &Path, args: &[&str], timeout: Duration) -> Result<Vec<u8>> {
    let (status, data) = git_status(dir, args, timeout)?;
    ensure!(status.success(), "Git operation failed");
    Ok(data)
}

pub fn git(dir: &Path, args: &[&str]) -> Result<Vec<u8>> {
    git_timed(dir, args, GIT_TIMEOUT)
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn digest(data: impl AsRef<[u8]>) -> String {
    hex(&Sha256::digest(data))
}

pub fn random_id<const N: usize>() -> Result<String> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes)?;
    Ok(hex(&bytes))
}

fn private(path: &Path) -> Result<()> {
    DirBuilder::new().mode(0o700).recursive(true).create(path)?;
    let metadata = path.symlink_metadata()?;
    ensure!(
        metadata.is_dir() && metadata.uid() == getuid().as_raw() && metadata.mode() & 0o077 == 0,
        "Expected an owner-only directory"
    );
    Ok(())
}

pub fn atomic(path: &Path, data: &[u8], mode: u32, new: bool) -> Result<()> {
    let mut tmp = NamedTempFile::new_in(path.parent().context("Missing parent directory")?)?;
    tmp.write_all(data)?;
    tmp.as_file()
        .set_permissions(Permissions::from_mode(mode))?;
    if new {
        tmp.persist_noclobber(path).map_err(|e| e.error)?;
    } else {
        tmp.persist(path).map_err(|e| e.error)?;
    }
    Ok(())
}

pub fn save(path: &Path, value: &impl Serialize) -> Result<()> {
    atomic(path, &serde_json::to_vec(value)?, 0o600, false)
}

/// Resolve existing symlinks before handling nonexistent output components.
/// Reject dangling links or other lookup failures instead of treating them
/// as ordinary directories.
pub fn resolve(path: &Path) -> Result<PathBuf> {
    let mut resolved = PathBuf::new();
    for part in std::path::absolute(path)?.components() {
        match part {
            Component::ParentDir => {
                resolved.pop();
            }
            Component::Normal(name) => {
                resolved.push(name);
                match resolved.symlink_metadata() {
                    Ok(info) if info.is_symlink() => resolved = resolved.canonicalize()?,
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                    _ => {}
                }
            }
            _ => resolved.push(part),
        }
    }
    Ok(resolved)
}

pub struct Repo {
    pub root: PathBuf,
    pub common: PathBuf,
    pub main: PathBuf,
    pub key: String,
    pub home: PathBuf,
}

impl Repo {
    pub fn discover() -> Result<Self> {
        let paths = String::from_utf8(git(
            Path::new("."),
            &[
                "rev-parse",
                "--path-format=absolute",
                "--show-toplevel",
                "--git-common-dir",
            ],
        )?)?;
        let mut paths = paths.lines().map(PathBuf::from);
        let root = paths.next().context("Missing checkout")?;
        let common = paths.next().context("Missing Git directory")?;
        ensure!(
            paths.next().is_none()
                && common.file_name().is_some_and(|name| name == ".git")
                && root.is_absolute()
                && common.is_absolute(),
            "Expected a conventional non-bare clone"
        );
        let main = common.parent().unwrap().to_owned();
        let default = if cfg!(target_os = "macos") {
            "Library/Application Support"
        } else {
            ".local/state"
        };
        let base = match env::var_os("XDG_STATE_HOME").filter(|p| !p.is_empty()) {
            Some(value) => PathBuf::from(value),
            None => PathBuf::from(env::var_os("HOME").context("Missing HOME")?).join(default),
        };
        ensure!(base.is_absolute(), "Expected an absolute state path");
        let key = digest(common.as_os_str().as_bytes());
        let state = base.join("pinch64-hooks").join(&key);
        let home = resolve(&state)?;
        ensure!(
            !state.is_symlink()
                && !state.parent().unwrap().is_symlink()
                && !home.starts_with(&root)
                && !home.starts_with(&main)
                && !home
                    .ancestors()
                    .any(|p| p.join(".git").is_file() || p.join(".git/HEAD").is_file()),
            "Private hook state must be outside the checkout"
        );
        Ok(Self {
            root,
            common,
            main,
            key,
            home,
        })
    }

    /// Keep this file alive from read through atomic replacement. flock on
    /// both supported systems also coordinates older installed launchers.
    pub fn lock(&self) -> Result<File> {
        private(&self.home)?;
        let lock = OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o600)
            .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
            .open(self.home.join("lock"))?;
        ensure!(lock.metadata()?.is_file(), "Invalid lock");
        lock.lock()?;
        Ok(lock)
    }

    pub fn sessions(&self) -> Result<PathBuf> {
        let sessions = self.home.join("sessions");
        // The old installer used pathlib.mkdir(parents=True, mode=0o700)
        // on the leaf. The intermediate inherited the process umask. We
        // already hold the lock in the checked, owner-only clone home.
        DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(&sessions)?;
        let parent = OpenOptions::new()
            .read(true)
            .custom_flags((OFlags::NOFOLLOW | OFlags::DIRECTORY).bits() as i32)
            .open(&sessions)?;
        let meta = parent.metadata()?;
        ensure!(
            meta.uid() == getuid().as_raw() && meta.mode() & 0o700 == 0o700,
            "Unexpected sessions owner or permissions"
        );
        if meta.mode() & 0o077 != 0 {
            parent.set_permissions(Permissions::from_mode(0o700))?;
        }
        let checkout = sessions.join(digest(self.root.as_os_str().as_bytes()));
        private(&checkout)?;
        Ok(checkout)
    }
}

#[test]
fn observer_timeout_stops_an_unresponsive_subprocess() {
    let result = capture(
        Command::new("sh").args(["-c", "sleep 30"]),
        Duration::from_millis(50),
        None,
    );
    assert_eq!(result.unwrap_err().to_string(), "Local observer timed out");
}
