// SPDX-License-Identifier: GPL-3.0-or-later

use std::{fs, process::Command};
const CHECK: &str = env!("CARGO_BIN_EXE_pinch64-catalog-check");

#[test]
fn unpinned_sources_are_rejected_before_opening_rust_input() {
    let dir = tempfile::tempdir().unwrap();
    let candidate = dir.path().join("source with spaces.cpp");
    fs::write(&candidate, b"untrusted").unwrap();
    for command in ["save-boards", "rumble-games"] {
        let result = Command::new(CHECK)
            .arg(command)
            .arg(&candidate)
            .arg("--rust")
            .arg(dir.path().join("missing.rs"))
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&result.stderr).contains("SHA-256"));
        assert!(result.stdout.is_empty());
    }
}
