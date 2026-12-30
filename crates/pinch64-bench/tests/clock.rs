// SPDX-License-Identifier: GPL-3.0-or-later

#![cfg(target_os = "linux")]

#[path = "../../pinch64-artifacts/tests/support/mod.rs"]
mod support;

use serde_json::Value;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command, Output},
};

const BENCH: &str = env!("CARGO_BIN_EXE_pinch64-bench");

fn run(dir: &Path, mode: &str, name: &str, tolerance: &str, fail: bool) -> Output {
    let mut command = Command::new(BENCH);
    command
        .current_dir(dir)
        .env("PATH", dir)
        .env("FAKE_QPC", mode)
        .env_remove("FAIL_WORK")
        .args([
            "wsl-clock",
            "--tolerance-percent",
            tolerance,
            "--out",
            name,
            "--",
            "private workload",
            "--flag",
            "private argument",
        ]);
    if fail {
        command.env("FAIL_WORK", "1");
    }
    command.output().unwrap()
}

fn report(dir: &Path, name: &str) -> Value {
    let path = dir.join(name);
    assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    let data = fs::read_to_string(path).unwrap();
    assert!(!data.contains("private") && !data.contains(dir.to_str().unwrap()));
    let report: Value = serde_json::from_str(&data).unwrap();
    assert_eq!(report["format"], "pinch64-wsl-clock-evidence");
    assert_eq!(report["version"], 1);
    report
}

fn setup(dir: &Path) {
    support::binary(dir, "clock.rs", "powershell.exe");
    support::binary(dir, "clock.rs", "private workload");
}

#[test]
fn two_native_samples_enclose_one_workload_preserving_both_streams() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    setup(root);
    let name = "private clock.json";
    // Scheduling can vary on any test host. The authored arithmetic
    // checks the verdict, here only its external status must agree.
    let done = run(root, "good", name, "90", false);
    assert_eq!(done.stdout, b"private workload output\n", "{done:?}");
    assert_eq!(done.stderr, b"private workload diagnostics\n");
    let data = report(root, name);
    assert_eq!(data["work"]["exit_status"], 0);
    assert_eq!(data["tolerance_percent"], "90");
    let expected = match data["verdict"].as_str() {
        Some("agree") => 0,
        Some("uncertain") => 3,
        Some("disagree") => 1,
        _ => panic!("{data}"),
    };
    assert_eq!(done.status.code(), Some(expected));
    let before = fs::read(root.join(name)).unwrap();
    for (target, tolerance) in [(name, "90"), ("missing", "100")] {
        let bad = run(root, "good", target, tolerance, false);
        assert_eq!(bad.status.code(), Some(2));
        assert!(bad.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&bad.stderr).contains("private"));
    }
    assert_eq!(fs::read(root.join(name)).unwrap(), before);
    assert!(!root.join("missing").exists());
    assert_eq!(
        fs::read_to_string(root.join("calls")).unwrap(),
        "QPC\nQPC\n"
    );
    let far = run(root, "far", "away", "90", false);
    assert_eq!(far.status.code(), Some(1));
    assert_eq!(report(root, "away")["verdict"], "disagree");
}

#[test]
fn unusable_samples_never_leak_native_diagnostics_or_retry_the_command() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    setup(root);
    for mode in ["bad", "zero", "huge", "error", "second-bad", "good"] {
        let failed = run(root, mode, mode, "1", mode == "good");
        assert_eq!(failed.status.code(), Some(2), "{failed:?}");
        let evidence = report(root, mode);
        assert_eq!(evidence["verdict"], "invalid");
        let log = fs::read_to_string(root.join("calls")).unwrap();
        if mode == "second-bad" || mode == "good" {
            assert_eq!(log, "QPC\nQPC\n");
            assert_eq!(failed.stdout, b"private workload output\n");
            assert_eq!(failed.stderr, b"private workload diagnostics\n");
            let status = if mode == "good" { 7 } else { 0 };
            assert_eq!(evidence["work"]["exit_status"], status);
            assert_eq!(evidence["after"].is_null(), mode == "second-bad");
        } else {
            assert_eq!(log, "QPC\n");
            assert!(failed.stdout.is_empty() && failed.stderr.is_empty());
            assert!(evidence["work"].is_null());
        }
        fs::remove_file(root.join("calls")).unwrap();
    }
}
