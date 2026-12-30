// SPDX-License-Identifier: GPL-3.0-or-later

//! Process boundaries for offline experiments. The child gets exactly the
//! requested Pinch64 switches; inherited timing/debug overrides would make
//! a matched pair of reports insufficient evidence.

pub use pinch64_artifacts::process::{bounded, terminate, wait_for};
use std::{io, path::Path, process::Command};

pub fn command(path: &Path) -> io::Result<Command> {
    let mut cmd = Command::new(std::path::absolute(path)?);
    for (key, _) in std::env::vars_os() {
        if key
            .as_encoded_bytes()
            .get(..7)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"PINCH64"))
        {
            cmd.env_remove(key);
        }
    }
    Ok(cmd)
}
