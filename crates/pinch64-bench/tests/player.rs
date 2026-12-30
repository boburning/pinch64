// SPDX-License-Identifier: GPL-3.0-or-later

//! Preserve the command contract as well as the in-memory calculations.

use serde_json::Value;
use std::{fs, process::Command};

const BENCH: &str = env!("CARGO_BIN_EXE_pinch64-bench");

#[test]
fn player_cli_accepts_historical_reports_and_keeps_failures_private() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("private report Å.json");
    let run = || {
        Command::new(BENCH)
            .arg("player")
            .arg(&path)
            .arg(&path)
            .output()
            .unwrap()
    };
    fs::write(&path, include_bytes!("../src/player/report.json")).unwrap();
    let result = run();
    assert!(result.status.success(), "{result:?}");
    assert!(result.stderr.is_empty());
    let data: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(data["requests"], 240);
    assert_eq!(data["samples"].as_array().unwrap().len(), 2);
    fs::write(&path, br#"{"private":1,"private":2}"#).unwrap();
    let duplicate = run();
    fs::remove_file(&path).unwrap();
    let absent = run();
    for output in [duplicate, absent] {
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        assert_eq!(
            String::from_utf8(output.stderr).unwrap().trim(),
            "report 1: unreadable or invalid player report"
        );
    }
}

#[cfg(not(windows))]
#[test]
fn player_cli_never_runs_the_command_under_a_local_substitute_lease() {
    let result = Command::new(BENCH)
        .args(["windows-lease", "--", "this-must-not-run"])
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(2));
    assert!(result.stdout.is_empty());
    assert!(
        String::from_utf8(result.stderr)
            .unwrap()
            .contains("native Windows")
    );
}

#[cfg(windows)]
#[test]
#[ignore = "uses the real global mutex on a dedicated Windows runner"]
fn player_cli_holds_the_host_lease_and_forwards_arguments_and_status() {
    use std::env;
    const PROBE: &str = "PINCH64_LEASE_CHILD";
    const ARG: &str = "spaces & Å \"quoted\" \\";
    let lease = || {
        let mut cmd = Command::new(BENCH);
        cmd.args(["windows-lease", "--"]);
        cmd
    };
    if env::var_os(PROBE).is_some() {
        assert!(env::args().any(|arg| arg == ARG));
        let busy = lease().arg("this-must-not-run").output().unwrap();
        assert_eq!(busy.status.code(), Some(2));
        assert!(
            String::from_utf8(busy.stderr)
                .unwrap()
                .contains("another launcher")
        );
        std::process::exit(0x1201);
    }
    // An unavailable child must leave the same mutex usable immediately.
    let failed = lease()
        .arg("missing-pinch64-test-command")
        .output()
        .unwrap();
    assert_eq!(failed.status.code(), Some(2));
    assert!(
        String::from_utf8(failed.stderr)
            .unwrap()
            .contains("cannot run")
    );
    let result = lease()
        .arg(env::current_exe().unwrap())
        .args([
            "--exact",
            "player_cli_holds_the_host_lease_and_forwards_arguments_and_status",
            "--ignored",
            "--skip",
            ARG,
        ])
        .env(PROBE, "1")
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(0x1201), "{result:?}");
}
