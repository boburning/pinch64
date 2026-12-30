// SPDX-License-Identifier: GPL-3.0-or-later
#![cfg(target_os = "linux")]

use anyhow::Result;
use serde_json::Value;
use std::{fs, os::unix::fs::PermissionsExt, process::Command};

const TOOL: &str = env!("CARGO_BIN_EXE_pinch64-android-tools");

#[test]
fn wrong_revision_is_a_json_failure() -> Result<()> {
    let output = Command::new(TOOL).args(["check", "short"]).output()?;
    assert_eq!(output.status.code(), Some(1));
    let result: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(result["revision"], "short");
    assert_eq!(result["outcome"], "failed");
    assert!(String::from_utf8(output.stderr)?.contains("Wrong revision"));
    Ok(())
}

#[test]
fn adb_failure_is_unavailable_without_disclosing_the_device() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let repo = temp.path().join("empty checkout");
    let config = temp.path().join(".config/pinch64");
    fs::create_dir(&repo)?;
    fs::create_dir_all(&config)?;
    let serial = config.join("android-serial");
    fs::write(&serial, "private-device-001\n")?;
    fs::set_permissions(&serial, fs::Permissions::from_mode(0o600))?;
    let adb = temp.path().join("adb");
    fs::write(&adb, "#!/bin/sh\necho \"$*\" >&2\nexit 1\n")?;
    fs::set_permissions(&adb, fs::Permissions::from_mode(0o700))?;
    let git_path = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|dir| dir.join("git"))
        .find(|path| path.is_file())
        .unwrap()
        .canonicalize()?;
    std::os::unix::fs::symlink(git_path, temp.path().join("git"))?;
    let command = |program| {
        let mut cmd = Command::new(program);
        cmd.current_dir(&repo)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env("HOME", temp.path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("PATH", temp.path());
        cmd
    };
    let git = |args: &[&str]| -> Result<String> {
        let output = command("git").args(args).output()?;
        assert!(output.status.success(), "{output:?}");
        Ok(String::from_utf8(output.stdout)?.trim().to_owned())
    };
    git(&["init", "-q"])?;
    git(&[
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.invalid",
        "commit",
        "--allow-empty",
        "-qm",
        "Fixture",
    ])?;
    let head = git(&["rev-parse", "HEAD"])?;
    let output = command(TOOL).args(["smoke", &head]).output()?;
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stderr.is_empty());
    let public = String::from_utf8(output.stdout)?;
    assert!(public.contains("command failed"), "{public}");
    assert!(!public.contains("private-device"));
    let folder = public.split_ascii_whitespace().next().unwrap();
    let record = fs::read(
        temp.path()
            .join(".local/state/pinch64")
            .join(folder)
            .join("result.json"),
    )?;
    let result: Value = serde_json::from_slice(&record)?;
    assert_eq!(result["outcome"], "unavailable");
    assert_eq!(result["revision"], head);
    Ok(())
}
