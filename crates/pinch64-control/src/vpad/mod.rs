// SPDX-License-Identifier: GPL-3.0-or-later

//! Opt-in Linux kernel adapter and two independent SDL checks. The OS
//! path is exercised only by explicit vpad commands, never by the tests.

mod desktop;
mod device;
mod feedback;
mod ports;
mod verify;

use crate::{cancellation, seconds};
use anyhow::{Context, Result, ensure};
use clap::{Args, Subcommand};
use device::{Gamepad, NAME, PRODUCT, Pad, UINPUT, VENDOR};
use rustix::fs::{Access, access};
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Command, ExitCode},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};

#[derive(Subcommand)]
pub enum Task {
    /// Check uinput and evdev prerequisites without creating a gamepad.
    Check,
    /// Drive the M1 diagnostic and a Rumble Pak cartridge on controller 1.
    Verify(verify::Options),
    /// Drive four OS-visible pads through a desktop control session.
    Ports(ports::Options),
    /// Connect one pad and print feedback until Ctrl+C.
    Serve,
}

#[derive(Args)]
struct DesktopOptions {
    /// The pinch64-desktop executable.
    #[arg(long)]
    desktop: PathBuf,
    /// Directory for recordings and reports.
    #[arg(long, default_value = "target/virtual-gamepad")]
    out: PathBuf,
    /// Seconds to wait for a condition or for the desktop to finish.
    #[arg(long, default_value = "30", value_parser = seconds)]
    timeout: Duration,
    /// Use a visible window instead of offscreen video.
    #[arg(long)]
    window: bool,
}

impl DesktopOptions {
    fn command(&self) -> Command {
        let mut command = Command::new(&self.desktop);
        command.args(["--scale", "1"]);
        if !self.window {
            command.env("SDL_VIDEO_DRIVER", "offscreen");
        }
        if std::env::var_os("SDL_AUDIO_DRIVER").is_none() {
            command.env("SDL_AUDIO_DRIVER", "dummy");
        }
        command.env(
            "SDL_GAMECONTROLLER_IGNORE_DEVICES_EXCEPT",
            format!("0x{VENDOR:04x}/0x{PRODUCT:04x}"),
        );
        command
    }
}

fn other_pads(input: &str) -> Vec<&str> {
    let id = format!("Vendor={VENDOR:04x} Product={PRODUCT:04x}");
    input
        .split("\n\n")
        .filter(|block| {
            block
                .lines()
                .any(|line| line.starts_with("I: ") && line.contains(&id))
        })
        .map(|block| {
            block
                .lines()
                .find_map(|line| line.strip_prefix("N: Name=\"")?.strip_suffix('"'))
                .unwrap_or("?")
        })
        .collect()
}

fn available() -> bool {
    let mut ready = true;
    if !Path::new(UINPUT).exists() {
        eprintln!("/dev/uinput is missing: load the uinput module");
        ready = false;
    } else if access(UINPUT, Access::READ_OK | Access::WRITE_OK).is_err() {
        eprintln!("/dev/uinput is not readable and writable by this user");
        ready = false;
    }
    if !Path::new("/sys/module/evdev").is_dir() {
        eprintln!("evdev is not loaded, so no /dev/input/event* node appears");
        ready = false;
    }
    if !ready {
        eprintln!("See tools/virtual-gamepad/README.md#setup.");
    }
    ready
}

impl Task {
    pub fn run(self) -> Result<ExitCode> {
        if !available() {
            return Ok(if matches!(self, Self::Check) {
                ExitCode::FAILURE
            } else {
                ExitCode::from(2)
            });
        }
        let devices = fs::read_to_string("/proc/bus/input/devices");
        if devices.is_err() && matches!(self, Self::Ports(_)) {
            eprintln!("cannot check for conflicting devices in /proc/bus/input/devices");
            return Ok(ExitCode::from(2));
        }
        let devices = devices.unwrap_or_default();
        let others = other_pads(&devices);
        if !others.is_empty() {
            if matches!(self, Self::Ports(_)) {
                eprintln!(
                    "other devices with this identity are connected: {others:?}. Disconnect them and run one ports check at a time."
                );
                return Ok(ExitCode::from(2));
            }
            eprintln!("warning: a device with the same identity exists: {others:?}");
        }
        println!("ok: uinput and evdev are usable");
        let stop = cancellation()?;
        match self {
            Self::Check => Ok(ExitCode::SUCCESS),
            Self::Serve => serve(&stop),
            Self::Verify(options) => options.run(&stop),
            Self::Ports(options) => options.run(&stop),
        }
    }
}

fn serve(stop: &AtomicBool) -> Result<ExitCode> {
    let mut pad = Pad::open(NAME.into())?;
    println!("{NAME} connected. Ctrl+C removes it.");
    io::stdout().flush()?;
    while !stop.load(Ordering::Relaxed) && pad.serving() {
        thread::sleep(Duration::from_millis(100));
        let log = std::mem::take(&mut pad.feedback().log);
        for (when, event) in log {
            println!("{when:.3} {} {event}", event["kind"].as_str().unwrap());
        }
        io::stdout().flush()?;
    }
    pad.close()?;
    Ok(ExitCode::SUCCESS)
}

// The optional M1 and ports reports have different groupings. Both
// require every named phase and every check. Keep local diagnostics private.
fn finish(path: &Path, mut report: Value, phases: &[&str]) -> Result<ExitCode> {
    let mut passed = report.get("error").is_none();
    for &name in phases {
        let phase = if name == "ports" {
            &report
        } else {
            &report[name]
        };
        let Some(checks) = phase["checks"].as_object().filter(|v| !v.is_empty()) else {
            passed = false;
            continue;
        };
        for (check, ok) in checks {
            passed &= ok == true;
            println!(
                "{}  {name}: {check}",
                if ok == true { "pass" } else { "FAIL" }
            );
        }
        if let Some(hint) = phase["hint"].as_str() {
            println!("hint  {name}: {hint}");
        }
    }
    if let Some(error) = report["error"].as_str() {
        println!("error  {error}");
    }
    report["passed"] = json!(passed);
    let mut file =
        tempfile::NamedTempFile::new_in(path.parent().context("missing report directory")?)?;
    serde_json::to_writer_pretty(&mut file, &report)?;
    file.persist(path)?;
    println!(
        "{}  report: {}",
        if passed { "PASS" } else { "FAIL" },
        path.display()
    );
    Ok(if passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

fn active(stop: &AtomicBool) -> Result<()> {
    ensure!(!stop.load(Ordering::Relaxed), "cancelled");
    Ok(())
}

// Mid-bucket values survive SDL's single-unit axis rescaling.
const fn stick(byte: i32) -> i32 {
    byte * 256 + 128
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conflicting_xpad_identity_is_independent_of_device_name() {
        let input = "I: Bus=0003 Vendor=045e Product=028e Version=0114\nN: Name=\"Other\"\n\nI: Bus=0003 Vendor=1234 Product=028e\nN: Name=\"Xbox 360 Controller\"\n\nI: Bus=0003 Vendor=045e Product=028e\n";
        assert_eq!(other_pads(input), ["Other", "?"]);
    }

    #[test]
    fn missing_phase_and_missing_checks_cannot_pass() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("report.json");
        let mut report = json!({"input":{"checks":{"named":true}}});
        for rumble in [
            Value::Null,
            json!({"checks":{}}),
            json!({"checks":{"played":false}}),
        ] {
            report["rumble"] = rumble;
            assert_eq!(
                finish(&path, report.clone(), &["input", "rumble"])?,
                ExitCode::FAILURE
            );
            assert_eq!(
                serde_json::from_slice::<Value>(&fs::read(&path)?)?["passed"],
                false
            );
        }
        Ok(())
    }
}
