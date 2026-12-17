// SPDX-License-Identifier: GPL-3.0-or-later

//! The profile save writer when a flush reports an I/O error after the
//! writes themselves succeeded, as removed or failing media would.
//!
//! Each case reruns this test binary in a child process with a small
//! `LD_PRELOAD` library that makes `fsync` fail with EIO for one path, after
//! skipping a given number of calls on it. The library is compiled from the
//! source below with the system C compiler, `CC` (one program, default `cc`).
//! The parent, which did not run the failing publication, then checks the files. The
//! library fails the call without reaching the kernel, so this checks the
//! writer's results and visible files, not what failing media retains.
//! `LD_PRELOAD` needs a dynamically linked glibc binary.
#![cfg(all(
    target_os = "linux",
    target_env = "gnu",
    not(target_feature = "crt-static")
))]

use pinch64_host::{SaveHistory, WriteStateError, previous_save_name};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const SHIM: &str = r#"
#define _GNU_SOURCE
#include <errno.h>
#include <limits.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/syscall.h>
#include <unistd.h>

static long skipped;

int fsync(int fd) {
    const char *target = getenv("PINCH64_FAIL_FSYNC");
    const char *skip = getenv("PINCH64_FAIL_FSYNC_SKIP");
    char link[64], path[PATH_MAX];
    snprintf(link, sizeof link, "/proc/self/fd/%d", fd);
    ssize_t length = readlink(link, path, sizeof path - 1);
    if (target && length > 0) {
        path[length] = 0;
        if (strcmp(path, target) == 0 && skipped++ >= (skip ? atol(skip) : 0)) {
            errno = EIO;
            return -1;
        }
    }
    return (int)syscall(SYS_fsync, fd);
}
"#;

const SAVE: usize = 2048;
const FIRST: u8 = 0x11;
const SECOND: u8 = 0x22;
const THIRD: u8 = 0x33;

fn shim(directory: &Path) -> PathBuf {
    let source = directory.join("fail_fsync.c");
    let library = directory.join("fail_fsync.so");
    fs::write(&source, SHIM).unwrap();
    let compiler = std::env::var_os("CC").unwrap_or_else(|| "cc".into());
    let status = Command::new(compiler)
        .args(["-shared", "-fPIC", "-O2", "-o"])
        .args([&library, &source])
        .status()
        .expect("this test needs a C compiler (set CC)");
    assert!(status.success(), "compiling the fsync shim failed");
    library
}

struct Case {
    root: PathBuf,
    save: PathBuf,
}

impl Case {
    /// A profile directory whose save holds SECOND, with a recovery copy
    /// of FIRST, as after two confirmed publications.
    fn new(name: &str) -> Self {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("pinch64-sync-{name}-{}", std::process::id()));
        // Refuse an existing name, which could be another user's link.
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join("profile")).unwrap();
        let save = root.join("profile").join("game.sra");
        let mut history = SaveHistory::default();
        history.write(&save, &[FIRST; SAVE], None).unwrap();
        history
            .write(&save, &[SECOND; SAVE], Some(&[FIRST; SAVE]))
            .unwrap();
        Self { root, save }
    }

    fn copy(&self, byte: u8) -> PathBuf {
        self.save
            .with_added_extension("previous")
            .join(previous_save_name(&[byte; SAVE]))
    }

    /// Publish THIRD over SECOND in a child process whose fsync fails for
    /// `target` after `skip` calls on it.
    fn publish_failing(&self, target: &Path, skip: u32, expect: &str) {
        let library = shim(&self.root);
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "child_publishes_third", "--ignored"])
            .env("LD_PRELOAD", library)
            .env("PINCH64_FAIL_FSYNC", target)
            .env("PINCH64_FAIL_FSYNC_SKIP", skip.to_string())
            .env("PINCH64_SYNC_SAVE", &self.save)
            .env("PINCH64_SYNC_EXPECT", expect)
            .output()
            .unwrap();
        let log = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.status.success(), "child failed:\n{log}");
        assert!(
            log.contains("test result: ok. 1 passed;"),
            "the child test did not run:\n{log}"
        );
    }

    fn staging_files(&self) -> Vec<PathBuf> {
        let mut found = Vec::new();
        let mut pending = vec![self.root.join("profile")];
        while let Some(directory) = pending.pop() {
            for entry in fs::read_dir(directory).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    pending.push(path);
                } else if path.extension().is_some_and(|ext| ext == "partial") {
                    found.push(path);
                }
            }
        }
        found
    }

    /// From the parent process, the committed save and both recovery copies.
    fn assert_files(&self, save: u8, copies: &[u8]) {
        assert_eq!(fs::read(&self.save).unwrap(), [save; SAVE]);
        for &byte in copies {
            assert_eq!(fs::read(self.copy(byte)).unwrap(), [byte; SAVE]);
        }
        assert_eq!(self.staging_files(), Vec::<PathBuf>::new());
    }
}

impl Drop for Case {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// Runs only as the child of the cases below, under the fsync shim.
#[test]
#[ignore = "run by the sync failure cases under LD_PRELOAD"]
fn child_publishes_third() {
    let save = PathBuf::from(
        std::env::var_os("PINCH64_SYNC_SAVE").expect("set by the sync failure cases"),
    );
    let result = SaveHistory::default().write(&save, &[THIRD; SAVE], Some(&[SECOND; SAVE]));
    let error = match (
        std::env::var("PINCH64_SYNC_EXPECT")
            .expect("set by the sync failure cases")
            .as_str(),
        result,
    ) {
        ("before", Err(WriteStateError::BeforeReplacement(error))) => error,
        ("directory", Err(WriteStateError::DirectorySync(error))) => error,
        (expect, other) => panic!("expected {expect}, got {other:?}"),
    };
    assert_eq!(error.raw_os_error(), Some(libc::EIO), "{error}");
}

#[test]
fn a_failed_stage_flush_keeps_the_committed_save() {
    let case = Case::new("stage");
    case.publish_failing(&case.save.with_added_extension("partial"), 0, "before");
    case.assert_files(SECOND, &[FIRST]);
    assert!(!case.copy(SECOND).exists());
}

#[test]
fn a_failed_recovery_copy_flush_keeps_the_committed_save() {
    let case = Case::new("copy");
    let stage = case.copy(SECOND).with_added_extension("partial");
    case.publish_failing(&stage, 0, "before");
    case.assert_files(SECOND, &[FIRST]);
    assert!(!case.copy(SECOND).exists());
}

#[test]
fn a_failed_directory_sync_reports_the_visible_replacement() {
    let case = Case::new("directory");
    // The first sync of the profile directory confirms the recovery copy's
    // entry, before the rename. Fail the second, after the rename.
    let profile = case.root.join("profile");
    case.publish_failing(&profile, 1, "directory");
    case.assert_files(THIRD, &[FIRST, SECOND]);

    // After a restart, publishing the same bytes again reuses the complete
    // recovery copy and commits with every sync succeeding.
    SaveHistory::default()
        .write(&case.save, &[THIRD; SAVE], Some(&[SECOND; SAVE]))
        .unwrap();
    case.assert_files(THIRD, &[SECOND]);
}

/// The recovery copy is already visible when its directory sync fails, but
/// the save has not been replaced. A later publication reuses the copy.
fn assert_unreplaced_with_reusable_copy(case: &Case) {
    assert_eq!(fs::read(&case.save).unwrap(), [SECOND; SAVE]);
    assert_eq!(fs::read(case.copy(FIRST)).unwrap(), [FIRST; SAVE]);
    assert_eq!(case.staging_files(), Vec::<PathBuf>::new());
    assert_eq!(fs::read(case.copy(SECOND)).unwrap(), [SECOND; SAVE]);

    // Reusing the copy syncs its directory again before the rename.
    case.publish_failing(&case.save.with_added_extension("previous"), 0, "before");
    assert_eq!(fs::read(&case.save).unwrap(), [SECOND; SAVE]);
    case.assert_files(SECOND, &[FIRST, SECOND]);
    SaveHistory::default()
        .write(&case.save, &[THIRD; SAVE], Some(&[SECOND; SAVE]))
        .unwrap();
    case.assert_files(THIRD, &[SECOND]);
}

#[test]
fn a_failed_recovery_directory_sync_keeps_the_committed_save() {
    let case = Case::new("recovery-directory");
    case.publish_failing(&case.save.with_added_extension("previous"), 0, "before");
    assert_unreplaced_with_reusable_copy(&case);
}

#[test]
fn a_failed_profile_sync_before_the_rename_keeps_the_committed_save() {
    let case = Case::new("profile-before");
    case.publish_failing(&case.root.join("profile"), 0, "before");
    assert_unreplaced_with_reusable_copy(&case);
}
