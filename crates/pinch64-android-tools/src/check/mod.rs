// SPDX-License-Identifier: GPL-3.0-or-later

mod apk;
mod export;
mod reports;

use crate::{checkout, digest, nonce};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    env, fs, io,
    path::Path,
    process::{Command, ExitCode},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

const BUILD: &str = "android/app/build";
const LIBRARY: &str = "libpinch64_android.so";

fn build(cmd: &mut Command, stop: &AtomicBool) -> Result<()> {
    ensure!(!stop.load(Ordering::Relaxed), "Build interrupted");
    #[cfg(target_os = "linux")]
    std::os::unix::process::CommandExt::process_group(cmd, 0);
    let mut child = cmd
        .env("CARGO_NET_OFFLINE", "true")
        .stdout(io::stderr())
        .spawn()
        .with_context(|| format!("Cannot launch {:?}", cmd.get_program()))?;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        #[cfg(target_os = "linux")]
        if stop.load(Ordering::Relaxed) {
            crate::linux::terminate(&mut child)?;
            anyhow::bail!("Build interrupted");
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    ensure!(
        status.success(),
        "{:?} failed with {status}",
        cmd.get_program()
    );
    Ok(())
}

fn configuration(
    sdk: &Path,
    host: &Path,
    game: bool,
    stop: &AtomicBool,
    export: Option<&mut export::GameApk>,
) -> Result<Value> {
    // A missing task or NO-SOURCE cannot recycle an old report. Use only
    // lowercase hexadecimal in the name accepted by Gradle's checkDir.
    let name = format!("check-{}", nonce()?);
    let dir = tempfile::Builder::new()
        .prefix(&name)
        .rand_bytes(0)
        .tempdir_in(BUILD)?;
    let mut gradle = Command::new("./gradlew");
    gradle.current_dir("android").args([
        "--offline",
        "--no-daemon",
        "--no-build-cache",
        "--no-configuration-cache",
        "--rerun-tasks",
        "--dependency-verification=strict",
        &format!("-Ppinch64.checkDir={name}"),
        &format!(
            "-Ppinch64.hostLibrary={}",
            host.to_str().context("JNI path must be UTF-8")?
        ),
        &format!("-Ppinch64.game={game}"),
        ":app:assembleDebug",
    ]);
    if !game {
        gradle.arg(":app:assembleRelease");
    }
    build(
        gradle.args([":app:testDebugUnitTest", ":app:lintDebug"]),
        stop,
    )?;
    let mut result = reports::inspect(dir.path(), game)?;
    let apk = dir.path().join("outputs/apk");
    let debug = apk.join("debug/app-debug.apk");
    result["debug"] = apk::inspect(&debug, sdk, game, dir.path())?;
    if game {
        if let Some(export) = export {
            export.stage(&debug)?;
        }
    } else {
        result["release_unsigned"] = apk::inspect(
            &apk.join("release/app-release-unsigned.apk"),
            sdk,
            false,
            dir.path(),
        )?;
    }
    dir.close()?;
    Ok(result)
}

fn verify(revision: &str, game_apk: Option<&Path>, result: &mut Value) -> Result<()> {
    ensure!(
        cfg!(all(target_os = "linux", target_arch = "x86_64")),
        "Run the APK check on x86-64 Linux"
    );
    #[cfg(target_os = "linux")]
    let stop = crate::linux::cancellation()?;
    #[cfg(not(target_os = "linux"))]
    let stop = AtomicBool::new(false);
    checkout(revision, true)?;
    let mut export = game_apk.map(export::GameApk::new).transpose()?;
    let sdk = env::var_os("ANDROID_HOME")
        .filter(|v| !v.is_empty())
        .context("Set ANDROID_HOME")?;
    let sdk = Path::new(&sdk).canonicalize()?;
    fs::create_dir_all(BUILD)?;
    let dir = tempfile::Builder::new().prefix("host-").tempdir_in(BUILD)?;
    let output = dir.path().canonicalize()?;
    let host = output.join("debug").join(LIBRARY);
    build(
        Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
            .args(["build", "--frozen", "-p", "pinch64-android", "--lib"])
            .env("CARGO_TARGET_DIR", &output)
            .env("CARGO_BUILD_BUILD_DIR", &output),
        &stop,
    )?;
    result["host_sha256"] = json!(digest(&host)?);
    result["diagnostic"] = configuration(&sdk, &host, false, &stop, None)?;
    result["game"] = configuration(&sdk, &host, true, &stop, export.as_mut())?;
    dir.close()?;
    ensure!(!stop.load(Ordering::Relaxed), "Build interrupted");
    checkout(revision, true)?;
    if let Some(export) = export {
        export.publish(&result["game"]["debug"]["apk_sha256"], &stop)?;
    }
    Ok(())
}

pub fn run(revision: &str, game_apk: Option<&Path>) -> ExitCode {
    let mut result = json!({"revision":revision,"outcome":"failed"});
    let status = match verify(revision, game_apk, &mut result) {
        Ok(()) => {
            result["outcome"] = json!("pass");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error:#}");
            ExitCode::FAILURE
        }
    };
    println!("{result:#}");
    status
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn interrupted_build_reaps_a_stalled_command() -> Result<()> {
    use std::{sync::Arc, thread};
    let stop = Arc::new(AtomicBool::new(false));
    let trigger = stop.clone();
    let cancel = thread::spawn(move || {
        thread::sleep(Duration::from_millis(150));
        trigger.store(true, Ordering::Relaxed);
    });
    let mut cmd = Command::new("sleep");
    cmd.arg("15");
    let err = build(&mut cmd, &stop).unwrap_err();
    cancel.join().unwrap();
    assert_eq!(err.to_string(), "Build interrupted");
    Ok(())
}
