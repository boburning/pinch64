// SPDX-License-Identifier: GPL-3.0-or-later

#![forbid(unsafe_code)]

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[path = "entry.rs"]
mod local;

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn main() -> anyhow::Result<std::process::ExitCode> {
    local::run()
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn main() -> std::process::ExitCode {
    eprintln!("Native qualification required before activating hooks on this platform.");
    std::process::ExitCode::from(2)
}
