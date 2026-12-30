// SPDX-License-Identifier: GPL-3.0-or-later

//! Exercise the real generated commands, never the developer's installation.

#![cfg(any(target_os = "linux", target_os = "macos"))]

use serde_json::{Value, json};
use std::ffi::OsStr;
use std::fs;
use std::io::Write;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use tempfile::TempDir;

#[path = "../../pinch64-ci/tests/program/mod.rs"]
mod program;

mod installed {
    use super::*;
    mod management;
    mod protection;
    mod sessions;
    mod verification;
}

const BINARY: &str = env!("CARGO_BIN_EXE_pinch64-hooks");

fn write(path: impl AsRef<Path>, text: impl AsRef<[u8]>) {
    let file = path.as_ref();
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, text).unwrap();
}

fn command_file(path: &Path, body: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    program::write_program(path, &format!("#!/bin/sh\n{body}\n"));
}

fn permissions(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

fn invoke(cmd: &mut Command, input: &str) -> Output {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if !input.is_empty() {
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
    }
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success(), "{cmd:?}\n{result:?}");
    result
}

fn failed(cmd: &mut Command) {
    let result = cmd.output().unwrap();
    assert!(!result.status.success(), "{cmd:?}\n{result:?}");
}

fn text(cmd: &mut Command, input: &str) -> String {
    String::from_utf8(invoke(cmd, input).stdout).unwrap()
}

fn single(path: &Path, suffix: &str) -> PathBuf {
    let mut matches = fs::read_dir(path)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|p| p.to_str().unwrap().ends_with(suffix));
    let path = matches.next().unwrap();
    assert!(matches.next().is_none());
    path
}

fn read_json(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

struct Clone {
    _temp: TempDir,
    root: PathBuf,
    home: PathBuf,
    bin: PathBuf,
}

impl Clone {
    fn new() -> Self {
        let temp = tempfile::Builder::new()
            .prefix("hooks ' test ")
            .tempdir()
            .unwrap();
        let home = temp.path().canonicalize().unwrap();
        let root = home.join("test ' repo");
        let bin = home.join("bin");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&bin).unwrap();
        let repo = Self {
            _temp: temp,
            home,
            root,
            bin,
        };
        repo.git(&["init", "-q", "-b", "main"]);
        repo.write(
            ".codex/.gitignore",
            include_str!("../../../.codex/.gitignore"),
        );
        repo.git(&["add", ".codex/.gitignore"]);
        repo.git(&["commit", "-qm", "base"]);
        repo
    }

    fn installed() -> Self {
        let repo = Self::new();
        repo.manage(&["install", "--codex"]);
        repo
    }

    fn cmd(&self, program: impl AsRef<OsStr>) -> Command {
        let mut command = Command::new(program);
        command
            .env_clear()
            .current_dir(&self.root)
            .env(
                "PATH",
                format!("{}:{}", self.bin.display(), std::env::var("PATH").unwrap()),
            )
            .env("HOME", &self.home)
            .env("XDG_STATE_HOME", &self.home)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
            .env("CODEX_THREAD_ID", "one");
        command
    }

    fn git(&self, args: &[&str]) -> String {
        text(self.cmd("git").args(args), "")
    }

    fn linked(&self) -> PathBuf {
        let path = self.home.join("linked ' checkout");
        invoke(
            self.cmd("git")
                .args(["worktree", "add", "--detach"])
                .arg(&path),
            "",
        );
        path
    }

    fn write(&self, name: &str, data: impl AsRef<[u8]>) {
        write(self.root.join(name), data);
    }

    fn manage(&self, args: &[&str]) -> String {
        text(self.cmd(BINARY).args(args), "")
    }

    fn refuse(&self, args: &[&str]) {
        failed(self.cmd(BINARY).args(args));
    }

    fn state(&self) -> PathBuf {
        single(&self.home.join("pinch64-hooks"), "")
    }

    fn record(&self) -> PathBuf {
        let folders: Vec<_> = fs::read_dir(self.state().join("sessions"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.is_dir())
            .collect();
        assert_eq!(folders.len(), 1);
        single(&folders[0], ".v2.json")
    }

    fn launcher(&self) -> Command {
        self.cmd(self.root.join(".git/pinch64-hooks"))
    }

    fn put(&self, cwd: &Path, id: &str, notes: &Value) {
        invoke(
            self.launcher()
                .current_dir(cwd)
                .args(["checkpoint", "--session", id]),
            &notes.to_string(),
        );
    }

    fn show(&self, cwd: &Path, id: &str) -> Value {
        let data = text(
            self.launcher()
                .current_dir(cwd)
                .args(["checkpoint", "--session", id, "--show"]),
            "",
        );
        for private in [
            "test_private",
            "PRIVATE-OUTPUT",
            "private report",
            "private prompt",
        ] {
            assert!(!data.contains(private));
        }
        serde_json::from_str(&data).unwrap()
    }

    fn checkpoint(&self) -> Value {
        self.show(&self.root, "one")
    }

    fn event(&self, name: &str) -> Command {
        let config = read_json(&self.root.join(".codex/hooks.json"));
        let command = config["hooks"][name][0]["hooks"][0]["command"]
            .as_str()
            .unwrap();
        let args = shlex::split(command).unwrap();
        assert!(Path::new(&args[0]).is_absolute() && args[0].ends_with(".bin"));
        let mut cmd = self.cmd(&args[0]);
        cmd.args(&args[1..]);
        cmd
    }

    fn fire_at(&self, cwd: &Path, name: &str, fields: Value) -> Value {
        let mut payload = json!({"session_id":"one","turn_id":"turn","hook_event_name":name});
        payload
            .as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        let reply = text(self.event(name).current_dir(cwd), &payload.to_string());
        if reply.is_empty() {
            json!({})
        } else {
            serde_json::from_str(&reply).unwrap()
        }
    }

    fn fire(&self, name: &str, fields: Value) -> Value {
        self.fire_at(&self.root, name, fields)
    }
}
