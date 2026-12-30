// SPDX-License-Identifier: GPL-3.0-or-later

//! Optional USB diagnostic. Only a fixed vocabulary of reasons may leave
//! the private result directory. Never format adb commands, serials or UI.

mod command;
mod phone;
mod picture;
#[cfg(test)]
mod tests;
mod ui;

use crate::{checkout, digest};
use anyhow::{Context, Result};
use clap::Args;
use serde_json::{Value, json};
use std::{
    env,
    fs::{self, File},
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, ExitCode},
    sync::atomic::Ordering,
    time::{Duration, SystemTime},
};

const APK: &str = "android/app/build/outputs/apk/debug/app-debug.apk";
const PROGRAM: &str = "cases/m1-input-video-audio/program.bin";

#[derive(Args)]
pub struct Options {
    /// Full commit ID of a clean, trusted checkout.
    revision: String,
    #[arg(long,default_value_t=5037, value_parser=clap::value_parser!(u16).range(1..))]
    port: u16,
    /// Also install when the installed digest already matches.
    #[arg(long)]
    reinstall: bool,
}

// Only literal, explicitly approved details may cross the privacy boundary.
#[derive(Debug)]
struct Reason(&'static str);
impl std::fmt::Display for Reason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for Reason {}

fn require(ok: bool, reason: &'static str) -> Result<()> {
    if !ok {
        return Err(Reason(reason).into());
    }
    Ok(())
}

fn write_result(out: &Path, result: &Value) -> Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(out)?;
    writeln!(file, "{result:#}")?;
    file.persist(out.join("result.json"))?;
    Ok(())
}

fn lease(state: &Path) -> Result<File> {
    let lock = File::options()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(state.join("android-device.lock"))?;
    lock.try_lock()
        .map_err(|_| Reason("device lease unavailable"))?;
    Ok(lock)
}

fn serial(home: &Path) -> Result<String> {
    let path = home.join(".config/pinch64/android-serial");
    let meta = path
        .symlink_metadata()
        .map_err(|_| Reason("missing serial configuration"))?;
    require(
        meta.is_file() && meta.permissions().mode() & 0o077 == 0,
        "check serial file permissions",
    )?;
    let value = fs::read_to_string(path)?;
    let value = value.trim();
    require(
        !value.is_empty()
            && value
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c)),
        "invalid serial configuration",
    )?;
    Ok(value.into())
}

impl Options {
    fn exercise(&self, home: &Path, out: &Path, result: &mut Value) -> Result<()> {
        let stop = crate::linux::cancellation()?;
        checkout(&self.revision, false).map_err(|_| Reason("check revision and clean checkout"))?;
        let adb = command::Adb::new(serial(home)?, self.port, stop.clone());
        let mut phone = phone::Phone::new(adb, out);
        phone.inspect(result)?;
        result["stage"] = json!("assembleDebug");
        command::capture(
            Command::new("./gradlew")
                .current_dir("android")
                .env("CARGO_NET_OFFLINE", "true")
                .args([
                    "--offline",
                    "--no-daemon",
                    "--dependency-verification=strict",
                    "assembleDebug",
                ]),
            &[],
            Duration::from_secs(900),
            Some(&stop),
            false,
        )?;
        checkout(&self.revision, false).map_err(|_| Reason("changed checkout"))?;
        result["stage"] = json!("device readiness");
        result["apk_sha256"] = json!(digest(Path::new(APK))?);
        result["program_sha256"] = json!(digest(Path::new(PROGRAM))?);
        phone.inspect(result)?;
        phone.exercise(result, Path::new(APK), self.reinstall)?;
        require(!stop.load(Ordering::Relaxed), "interrupted")?;
        if result["outcome"] != "fail" {
            result["outcome"] = json!("pass");
        }
        Ok(())
    }

    fn session(self, home: PathBuf) -> Result<ExitCode> {
        let state = home.join(".local/state/pinch64");
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&state)?;
        let out = tempfile::Builder::new()
            .prefix("android-m1-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(&state)?
            .keep();
        let mut result = json!({"outcome":"unavailable","test":"m1-input-video-audio/neutral",
            "revision":self.revision,"stage":"lease and prerequisites","build":"assembleDebug / cargo-ndk release",
            "started_utc":SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?.as_secs_f64()});
        let held = lease(&state);
        let execution = match &held {
            Ok(_) => self.exercise(&home, &out, &mut result),
            Err(_) => Err(Reason("device lease unavailable").into()),
        };
        if let Err(e) = execution {
            result["reason"] = json!(
                e.downcast_ref::<Reason>()
                    .map_or("local check unavailable", |r| r.0)
            );
        }
        write_result(&out, &result)?;
        drop(held);
        let outcome = result["outcome"].as_str().context("missing outcome")?;
        println!(
            "{} {outcome} {} {}",
            out.file_name().unwrap().to_string_lossy(),
            result["failure"].as_str().unwrap_or(""),
            result["reason"].as_str().unwrap_or("")
        );
        Ok(match outcome {
            "pass" => ExitCode::SUCCESS,
            "fail" => ExitCode::FAILURE,
            _ => ExitCode::from(2),
        })
    }

    pub fn run(self) -> ExitCode {
        rustix::process::umask(rustix::fs::Mode::from_raw_mode(0o077));
        env::home_dir().context("no home").and_then(|home|self.session(home)).unwrap_or_else(|_|{
            eprintln!("USB check unavailable. Check the private state directory and any pending cleanup.");
            ExitCode::from(2)
        })
    }
}
