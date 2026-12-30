// SPDX-License-Identifier: GPL-3.0-or-later

use std::process::Command;

fn launcher() -> Command {
    Command::new(env!("CARGO_BIN_EXE_pinch64-xtask"))
}

#[test]
fn help_and_unknown_tasks_do_not_require_cargo() {
    for (task, code) in [("--help", 0), ("no-such-command", 2)] {
        let output = launcher().env("CARGO", "").arg(task).output().unwrap();
        assert_eq!(output.status.code(), Some(code));
        let message = if code == 0 {
            output.stdout
        } else {
            output.stderr
        };
        assert!(
            String::from_utf8(message)
                .unwrap()
                .contains("Usage: cargo xtask")
        );
    }
}

#[cfg(unix)]
#[test]
fn preserve_os_arguments_and_status_for_standalone_and_shared_commands() -> std::io::Result<()> {
    use std::{
        ffi::OsStr,
        fs,
        io::Write,
        os::unix::{ffi::OsStrExt, fs::OpenOptionsExt},
        path::Path,
    };
    // A Cargo stand-in records argument boundaries without invoking another build.
    let cargo =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("cargo stub {}", std::process::id()));
    fs::File::options()
        .create_new(true)
        .write(true)
        .mode(0o700)
        .open(&cargo)?
        .write_all(b"#!/bin/sh\nprintf '%s\\0' \"$@\"\nexit 37\n")?;
    let path = OsStr::from_bytes(b"game $(name) '\xff'\nfile");
    for (task, package, forward) in [
        ("conformance", "pinch64-conformance", false),
        ("program", "pinch64-program", false),
        ("doctor", "pinch64-repo", true),
        ("control", "pinch64-control", true),
        ("four-ports", "pinch64-control", true),
        ("vpad", "pinch64-control", true),
    ] {
        let output = launcher()
            .env("CARGO", &cargo)
            .arg(task)
            .arg(path)
            .args(["", "--help"])
            .output()?;
        assert_eq!(output.status.code(), Some(37), "{task}");
        let mut expected = format!("run\0--locked\0--quiet\0-p\0{package}\0--\0").into_bytes();
        if forward {
            expected.extend_from_slice(task.as_bytes());
            expected.push(0);
        }
        expected.extend_from_slice(path.as_bytes());
        expected.extend_from_slice(b"\0\0--help\0");
        assert_eq!(output.stdout, expected, "{task}");
    }
    fs::remove_file(cargo)
}
