// SPDX-License-Identifier: GPL-3.0-or-later

use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

/// Let a child write the program. While this process holds it open for writing,
/// another test can fork and briefly inherit that descriptor. Linux then refuses
/// to run the program ("Text file busy").
pub fn write_program(path: &Path, text: &str) {
    let mut child = Command::new("/bin/sh")
        .args(["-c", "cat > \"$0\" && chmod 700 \"$0\""])
        .arg(path)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(text.as_bytes())
        .unwrap();
    assert!(child.wait().unwrap().success());
}
