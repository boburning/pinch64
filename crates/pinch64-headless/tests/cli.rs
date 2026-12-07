// SPDX-License-Identifier: GPL-3.0-or-later

use std::process::Command;

#[test]
fn reports_version_and_rejects_unsupported_input() {
    let binary = env!("CARGO_BIN_EXE_pinch64");
    let version = Command::new(binary).arg("--version").output().unwrap();
    assert!(version.status.success());
    assert_eq!(
        String::from_utf8(version.stdout).unwrap(),
        format!("pinch64 {}\n", env!("CARGO_PKG_VERSION"))
    );

    let rejected = Command::new(binary).arg("diagnostic").output().unwrap();
    assert_eq!(rejected.status.code(), Some(2));
    assert!(rejected.stdout.is_empty());
    assert!(
        String::from_utf8(rejected.stderr)
            .unwrap()
            .contains("--help")
    );
}
