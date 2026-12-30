// SPDX-License-Identifier: GPL-3.0-or-later

//! The POSIX bootstrap must isolate Cargo before its first build.
#![cfg(unix)]

use std::{
    env, fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
    process::{Command, Output},
};
use tempfile::{Builder, TempDir};

fn checkout() -> TempDir {
    let dir = Builder::new().prefix("cargo fixture ").tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("Cargo.toml"), []).unwrap();
    fs::create_dir(root.join("target")).unwrap();
    fs::write(root.join("target/keep"), b"receipt").unwrap();
    let cargo = root.join("cargo");
    fs::write(
        &cargo,
        r#"#!/bin/sh
set -eu
test "$CARGO_TARGET_DIR" = "$CARGO_BUILD_BUILD_DIR"
case "$CARGO_TARGET_DIR" in
    "$PWD"/.local/cargo.*/target) ;;
    *) exit 91 ;;
esac
case "$1" in
    clean)
        test "$2" = --frozen
        test "$3" = --manifest-path
        test "$4" = "$PWD/Cargo.toml"
        test "$5" = --target-dir
        test "$6" = "$CARGO_TARGET_DIR"
        rmdir "$CARGO_TARGET_DIR"
        echo cleaned ;;
    *)
        test "$2" = --locked
        if test "$RESULT" = link; then ln -s "$PWD/target" "$CARGO_TARGET_DIR"; exit 0; fi
        mkdir "$CARGO_TARGET_DIR"
        exit "$RESULT" ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(cargo, fs::Permissions::from_mode(0o700)).unwrap();
    dir
}

fn invoke(dir: &TempDir, args: &[&str], result: &str) -> Output {
    let root = dir.path();
    let path = env::join_paths(
        std::iter::once(root.to_owned()).chain(env::split_paths(&env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let output = Command::new("sh")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/ci/cargo-scratch.sh"))
        .args(args)
        .current_dir(root)
        .env("PATH", path)
        .env("RESULT", result)
        .env("CARGO_TARGET_DIR", root.join("target"))
        .env("CARGO_BUILD_BUILD_DIR", root.join("target"))
        .output()
        .unwrap();
    assert_eq!(fs::read(root.join("target/keep")).unwrap(), b"receipt");
    output
}

#[test]
fn release_only_after_success_and_preserve_program_arguments() {
    let dir = checkout();
    let run = invoke(&dir, &["run", "--", "--target-dir", "caller value"], "0");
    assert!(run.status.success(), "{run:?}");
    assert_eq!(run.stdout, b"cleaned\n");
    let children = || fs::read_dir(dir.path().join(".local")).unwrap();
    assert_eq!(children().count(), 0);
    let failed = invoke(&dir, &["test"], "17");
    assert_eq!(failed.status.code(), Some(17));
    assert!(failed.stdout.is_empty());
    assert_eq!(children().count(), 1);
    assert!(
        children()
            .next()
            .unwrap()
            .unwrap()
            .path()
            .join("target")
            .is_dir()
    );
}

#[test]
fn reject_redirects_links_and_builds_requiring_retention() {
    for args in [
        &["clean"][..],
        &["test", "--no-run"],
        &["check", "--timings"],
        &["check", "--target-dir=target"],
        &["run", "--config", "build.build-dir='target'"],
        &["test", "--manifest-path", "Cargo.toml"],
    ] {
        assert_eq!(invoke(&checkout(), args, "0").status.code(), Some(2));
    }
    let dir = checkout();
    symlink(dir.path().join("target"), dir.path().join(".local")).unwrap();
    assert!(!invoke(&dir, &["check"], "0").status.success());
    assert_eq!(fs::read_dir(dir.path().join("target")).unwrap().count(), 1);
    assert!(!invoke(&checkout(), &["check"], "link").status.success());
}
