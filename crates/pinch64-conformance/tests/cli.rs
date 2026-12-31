// SPDX-License-Identifier: GPL-3.0-or-later

use anyhow::Result;
use std::{fs, process::Command};

const EXE: &str = env!("CARGO_BIN_EXE_pinch64-conformance");

#[test]
fn invalid_budget_or_revision_is_usage_error_before_any_io() -> Result<()> {
    let dir = tempfile::tempdir()?;
    for (flag, value) in [
        ("--engine", "unknown"),
        ("--level", "timing,cycle"),
        ("--fields", "0"),
        ("--build-timeout", "-1"),
        ("--run-timeout", "0"),
        ("--pinch64-source", "abcdef"),
    ] {
        let output = Command::new(EXE)
            .current_dir(dir.path())
            .args(["walk", "missing guest", "missing executable", "results"])
            .arg(format!("{flag}={value}"))
            .output()?;
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains(flag));
    }
    assert_eq!(fs::read_dir(dir.path())?.count(), 0);
    Ok(())
}

#[test]
fn bad_module_input_and_absent_cross_tools_fail_with_context() -> Result<()> {
    let dir = tempfile::tempdir()?;
    fs::write(dir.path().join("broken header.hpp"), "no bank")?;
    for (command, path, context) in [
        ("shader-bank", "broken header.hpp", "broken header.hpp"),
        ("verify-layout", "missing SDK", "mips64-elf-nm"),
    ] {
        let output = Command::new(EXE)
            .current_dir(dir.path())
            .args([command, path])
            .output()?;
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains(context));
    }
    Ok(())
}
