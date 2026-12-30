// SPDX-License-Identifier: GPL-3.0-or-later

#![cfg(unix)]

use anyhow::Result;
use serde_json::Value;
use std::{fs, os::unix::fs::PermissionsExt, process::Command};

/// Interrupt the preview process *during* the fake POST, then during the
/// reconciliation read. Neither invocation can reach GitHub. The only command
/// on PATH is this fixture, and there are no inherited credentials.
#[test]
fn interrupted_request_preserves_one_intent_and_never_posts_twice() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let fake = dir.path().join("gh");
    fs::write(
        &fake,
        r#"#!/bin/sh
case "$*" in
  *"/compare/"*) printf 'HTTP/2.0 200 OK\n\n{"status":"identical","merge_base_commit":{"sha":"%s"}}' "$MINIMUM" ;;
  *"/release.yml/runs?"*)
    if test -e posted; then kill -INT "$PPID"; exit 1; fi
    printf 'HTTP/2.0 200 OK\n\n{"workflow_runs":[]}' ;;
  *"/release.yml/dispatches "*) printf x >>posted; kill -INT "$PPID"; exit 1 ;;
  *) exit 2 ;;
esac
"#,
    )?;
    fs::set_permissions(fake, fs::Permissions::from_mode(0o700))?;
    let state = dir.path().join("private request.json");
    let minimum = "1234567890abcdef1234567890abcdef12345678";
    let request = || -> Result<Value> {
        let output = Command::new(env!("CARGO_BIN_EXE_pinch64-package"))
            .current_dir(dir.path())
            .env_clear()
            .env("PATH", dir.path())
            .env("MINIMUM", minimum)
            .args([
                "preview",
                minimum,
                "--rebuild",
                "--json",
                "--timeout",
                "10",
                "--state",
            ])
            .arg(&state)
            .output()?;
        assert_eq!(output.status.code(), Some(1));
        Ok(serde_json::from_slice(&output.stdout)?)
    };
    let first = request()?;
    assert_eq!(first["outcome"], "uncertain");
    let intent = fs::read(&state)?;
    let saved: Value = serde_json::from_slice(&intent)?;
    assert_eq!(saved["request_id"], first["request_id"]);
    assert_eq!(saved["request_id"].as_str().unwrap().len(), 32);
    assert!(saved["id"].is_null());
    let resumed = request()?;
    assert_eq!(resumed["outcome"], "failed");
    assert_eq!(resumed["request_id"], first["request_id"]);
    assert!(resumed["reason"].as_str().unwrap().contains("interrupted"));
    assert_eq!(fs::read(&state)?, intent);
    assert_eq!(fs::read(dir.path().join("posted"))?, b"x");
    Ok(())
}
