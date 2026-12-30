// SPDX-License-Identifier: GPL-3.0-or-later

#![cfg(target_os = "linux")]

#[path = "../../pinch64-artifacts/tests/support/mod.rs"]
mod support;
use pinch64_artifacts::digest;
use serde_json::json;
use std::{
    fs,
    os::unix::{ffi::OsStrExt, fs::PermissionsExt},
    path::Path,
    process::Command,
};

const BENCH: &str = env!("CARGO_BIN_EXE_pinch64-bench");
const NAME: &str = "roms/gb/Test #1 + 2.gb";

fn command(dir: &Path) -> Command {
    let mut command = Command::new(BENCH);
    command
        .arg("private-library")
        .current_dir(dir)
        .env_clear()
        .env("PATH", dir)
        .env("HOME", dir)
        .env("PINCH64_LIBRARY_HOST", "example.invalid")
        .env("PINCH64_CF_CLIENT_ID", "sentinel-id")
        .env("PINCH64_CF_CLIENT_SECRET", "sentinel-secret");
    command
}

fn fail(cmd: &mut Command) -> String {
    let result = cmd.output().unwrap();
    assert_eq!(result.status.code(), Some(2), "{result:?}");
    assert!(result.stdout.is_empty());
    let diagnostic = String::from_utf8(result.stderr).unwrap();
    for private in ["sentinel", "example.invalid", "panicked", NAME] {
        assert!(!diagnostic.contains(private), "{diagnostic}");
    }
    diagnostic
}

#[test]
fn cache_only_verified_sources_and_regenerate_the_working_copy_offline() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let curl = support::binary(dir, "curl.rs", "curl");
    let hash = digest(b"fixture");
    let catalog = json!({NAME: hash, "bios/Straße.bin":hash});
    fs::write(dir.join("index"), serde_json::to_vec(&catalog).unwrap()).unwrap();
    fs::write(dir.join("source"), b"fixture").unwrap();
    let out = command(dir).args(["get", NAME]).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let cache = dir.join(".cache/pinch64/private-library");
    let copy = cache.join(format!("{hash}.gb"));
    let source = cache.join(format!("{hash}.source"));
    assert_eq!(out.stdout, [copy.as_os_str().as_bytes(), b"\n"].concat());
    assert_eq!(fs::read(&source).unwrap(), b"fixture");
    assert_eq!(fs::read(&copy).unwrap(), b"fixture");
    assert_eq!(
        fs::metadata(&source).unwrap().permissions().mode() & 0o777,
        0o600
    );
    fs::write(&copy, b"changed").unwrap();
    let listing = command(dir)
        .env_remove("PINCH64_CF_CLIENT_ID")
        .env_remove("PINCH64_CF_CLIENT_SECRET")
        .env("NO_HEADERS", "1")
        .args(["list", "STRASSE"])
        .output()
        .unwrap();
    assert!(listing.status.success(), "{listing:?}");
    assert_eq!(listing.stdout, "bios/Straße.bin\n".as_bytes());
    fs::remove_file(curl).unwrap();
    let second = command(dir)
        .args(["--offline", "get", NAME])
        .output()
        .unwrap();
    assert!(second.status.success(), "{second:?}");
    assert_eq!(fs::read(&copy).unwrap(), b"fixture");
    assert_eq!(
        fs::read_to_string(dir.join("calls")).unwrap(),
        "index\nsource\nindex\n"
    );
    fs::write(&source, b"bad").unwrap();
    assert!(fail(command(dir).args(["--offline", "get", NAME])).contains("corrupt"));
    assert_eq!(fs::read(&copy).unwrap(), b"fixture");
    fail(command(dir).args(["--offline", "get", "absent"]));
}

#[test]
fn reject_ambiguous_partial_and_invalid_transfers_without_publishing_them_or_printing_secrets() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    support::binary(dir, "curl.rs", "curl");
    let cache = dir.join(".cache/pinch64/private-library");
    let bad = fail(
        command(dir)
            .args(["list", "all"])
            .env("PINCH64_CF_CLIENT_SECRET", "sentinel\n"),
    );
    assert!(bad.contains("credential format"));
    fail(
        command(dir)
            .args(["list", "all"])
            .env_remove("PINCH64_CF_CLIENT_ID"),
    );
    assert!(!dir.join("calls").exists());
    for response in ["redirect", "partial", "empty", "error", "oversized"] {
        fail(command(dir).args(["list", "all"]).env("RESPONSE", response));
        assert_eq!(fs::read_dir(&cache).unwrap().count(), 0);
    }
    fs::write(dir.join("index"), br#"{"roms/../x":"sentinel"}"#).unwrap();
    fail(command(dir).args(["list", "all"]));
    assert_eq!(fs::read_dir(&cache).unwrap().count(), 0);
    fs::write(
        dir.join("index"),
        serde_json::to_vec(&json!({NAME:"0".repeat(64)})).unwrap(),
    )
    .unwrap();
    fs::write(dir.join("source"), b"wrong").unwrap();
    assert!(fail(command(dir).args(["get", NAME])).contains("mismatch"));
    assert_eq!(fs::read_dir(&cache).unwrap().count(), 1);
    assert!(cache.join("catalog.json").is_file());
}

#[test]
fn interrupted_catalog_request_reaps_the_provider_without_creating_a_cache_entry() {
    use rustix::process::{Pid, Signal, kill_process};
    use std::{
        process::Stdio,
        thread,
        time::{Duration, Instant},
    };
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    support::binary(dir, "curl.rs", "curl");
    let mut child = command(dir)
        .args(["list", "all"])
        .env("RESPONSE", "hold")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let start = Instant::now();
    let pid = loop {
        if let Ok(text) = fs::read_to_string(dir.join("worker"))
            && let Ok(pid) = text.parse::<u32>()
        {
            break pid;
        }
        if child.try_wait().unwrap().is_some() {
            let output = child.wait_with_output().unwrap();
            panic!("catalog request exited before the provider was ready: {output:?}");
        }
        if start.elapsed() > Duration::from_secs(30) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("provider fixture failed to start");
        }
        thread::sleep(Duration::from_millis(10));
    };
    kill_process(Pid::from_raw(child.id() as i32).unwrap(), Signal::INT).unwrap();
    let response = child.wait_with_output().unwrap();
    assert_eq!(response.status.code(), Some(2));
    assert!(!String::from_utf8_lossy(&response.stderr).contains("sentinel"));
    assert!(response.stdout.is_empty());
    assert!(!Path::new(&format!("/proc/{pid}")).exists());
    assert_eq!(
        fs::read_dir(dir.join(".cache/pinch64/private-library"))
            .unwrap()
            .count(),
        0
    );
}
