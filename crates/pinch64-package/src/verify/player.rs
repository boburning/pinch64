// SPDX-License-Identifier: GPL-3.0-or-later
//! Inspect every candidate before launch. Both desktop checks own an isolated
//! working directory and keep a process handle until the player is reaped.

use crate::{archive, build, platform::Platform, player, stage};
use anyhow::{Context, Result, ensure};
use clap::{ArgGroup, Args, ValueEnum};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod windows;

#[derive(Clone, Copy, ValueEnum, PartialEq)]
enum Case {
    Both,
    Home,
    Shortcut,
}

#[derive(Args)]
#[command(group(ArgGroup::new("input").required(true).args(["package", "binary", "built"])))]
pub struct CheckPlayer {
    /// Linux tar.gz, AppImage or Windows ZIP archive.
    package: Option<PathBuf>,
    /// Exercise an existing development binary.
    #[arg(long, visible_alias = "executable", conflicts_with = "boot")]
    binary: Option<PathBuf>,
    /// Select the one native player archive in this output directory.
    #[arg(long)]
    built: Option<PathBuf>,
    /// Select the AppImage in --built instead of the native archive.
    #[arg(long, requires = "built")]
    appimage: bool,
    /// Exercise startup and progress with the authored guest on Linux Xvfb.
    #[arg(long, conflicts_with = "windows_session")]
    boot: bool,
    /// Exercise Home and the shortcut error window on Windows.
    #[arg(long)]
    windows_session: bool,
    /// Run a single Windows check in its own workflow step.
    #[arg(long, value_enum, requires = "windows_session")]
    case: Option<Case>,
}

fn platform(path: &Path) -> Result<Platform> {
    let name = path
        .file_name()
        .context("missing player archive name")?
        .to_string_lossy();
    if name.ends_with(".zip") {
        Ok(Platform::Windows)
    } else if name.ends_with(".tar.gz") || name.ends_with(".AppImage") {
        Ok(Platform::Linux)
    } else {
        anyhow::bail!("expected a player .zip, .tar.gz or .AppImage file")
    }
}

pub(crate) fn unpack(package: &Path, destination: &Path) -> Result<Value> {
    let platform = platform(package)?;
    if package.extension().is_some_and(|s| s == "AppImage") {
        #[cfg(target_os = "linux")]
        return crate::appimage::inspect(package, destination);
        #[cfg(not(target_os = "linux"))]
        anyhow::bail!("inspect AppImages on Linux with unsquashfs");
    }
    let modes = archive::extract(package, destination)?;
    let mut files = stage::inventory(destination)?;
    let entries = files.as_object_mut().context("invalid inventory")?;
    entries.remove("MANIFEST.json");
    // Archive semantics are independent of the host doing the verification.
    for (name, value) in entries {
        if platform == Platform::Windows {
            value.as_object_mut().unwrap().remove("executable");
        } else {
            value["executable"] = Value::Bool(modes[name] & 0o100 != 0);
        }
    }
    let info = serde_json::from_slice(&fs::read(destination.join("MANIFEST.json"))?)?;
    player::validate(&info, platform, &files)?;
    Ok(info)
}

impl CheckPlayer {
    pub fn run(self) -> Result<()> {
        if self.windows_session || self.boot || self.binary.is_some() {
            crate::interrupt::listen()?;
        }
        let (_temp, work) = build::new_work("p64-session-")?;
        let staged = self.binary.is_none();
        let binary = if let Some(path) = self.binary {
            dunce::canonicalize(path)?
        } else {
            let package = if let Some(dir) = self.built {
                let suffix = match Platform::host()? {
                    Platform::Linux if self.appimage => ".AppImage",
                    Platform::Windows if self.appimage => {
                        anyhow::bail!("use Linux for AppImage verification")
                    }
                    Platform::Linux => ".tar.gz",
                    Platform::Windows => ".zip",
                };
                super::single(&dir, "pinch64-player-", suffix)?
            } else {
                self.package.context("missing archive")?
            };
            let platform = platform(&package)?;
            let stage = work.join("Pinch64 stage");
            unpack(&package, &stage)?;
            println!(
                "Verified {} including the file inventory and runtime",
                package.display()
            );
            if self.boot || self.windows_session {
                ensure!(platform == Platform::host()?, "use a player for this host");
            }
            if package.extension().is_some_and(|e| e == "AppImage") {
                stage.join("Pinch64.AppImage")
            } else {
                stage.join(platform.player_file())
            }
        };
        if self.windows_session {
            #[cfg(windows)]
            return windows::run(&binary, &work, staged, self.case.unwrap_or(Case::Both));
            #[cfg(not(windows))]
            anyhow::bail!("--windows-session requires native Windows");
        }
        if self.boot || !staged {
            #[cfg(target_os = "linux")]
            return linux::run(&binary, &work);
            #[cfg(not(target_os = "linux"))]
            anyhow::bail!("use --windows-session on Windows or run boot checks on Linux Xvfb");
        }
        Ok(())
    }
}

fn command(binary: &Path, directory: &Path) -> Command {
    let mut cmd = Command::new(binary);
    for (key, _) in std::env::vars_os() {
        let name = key.to_string_lossy().to_uppercase();
        if [
            "SLINT_",
            "PINCH64_",
            "SDL_",
            "WGPU_",
            "LD_",
            "WAYLAND_",
            "APPIMAGE",
            "APPDIR",
            "FUSERMOUNT_PROG",
        ]
        .iter()
        .any(|prefix| name.starts_with(prefix))
            || matches!(name.as_str(), "GH_TOKEN" | "GITHUB_TOKEN")
        {
            cmd.env_remove(key);
        }
    }
    cmd.current_dir(directory)
        .stdin(Stdio::null())
        .env("SDL_AUDIO_DRIVER", "dummy")
        .env("SLINT_BACKEND", "winit-software")
        .env("SLINT_DEBUG_PERFORMANCE", "refresh_lazy,console");
    cmd
}

fn renderer(log: &[u8]) -> Result<()> {
    let text = String::from_utf8_lossy(log);
    let mut found = false;
    for line in text
        .lines()
        .filter(|s| s.starts_with("Slint: Build config: "))
    {
        ensure!(
            line.ends_with("; Backend: software"),
            "Slint selected another renderer"
        );
        found = true;
    }
    ensure!(found, "did not observe the Slint software renderer");
    println!("Observed the Slint software renderer");
    Ok(())
}

struct Session(Child);

impl Session {
    fn start(command: &mut Command) -> Result<Self> {
        crate::interrupt::check()?;
        let child = command
            .spawn()
            .with_context(|| format!("launching {:?}", command.get_program()))?;
        Ok(Self(child))
    }

    fn running(&mut self) -> Result<u32> {
        crate::interrupt::check()?;
        if let Some(status) = self.0.try_wait()? {
            anyhow::bail!("player exited early with {status}");
        }
        Ok(self.0.id())
    }

    fn finish(&mut self, seconds: u64, expected: i32) -> Result<()> {
        let until = Instant::now() + Duration::from_secs(seconds);
        loop {
            crate::interrupt::check()?;
            if let Some(status) = self.0.try_wait()? {
                ensure!(
                    status.code() == Some(expected),
                    "expected player exit {expected}, got {status}"
                );
                return Ok(());
            }
            ensure!(
                Instant::now() < until,
                "player did not exit in {seconds} seconds"
            );
            thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renderer_report_cannot_be_missing_or_contradictory() -> Result<()> {
        let software = "Slint: Build config: opt; Backend: software\r\n";
        let other = "Slint: Build config: dev; Backend: femtovg\n";
        renderer(software.as_bytes())?;
        for bad in [
            "",
            other,
            "Backend: software",
            &format!("{software}{other}"),
        ] {
            assert!(renderer(bad.as_bytes()).is_err());
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn exit_status_and_deadline_are_enforced_with_process_cleanup() -> Result<()> {
        let mut early = Session::start(Command::new("sh").args(["-c", "exit 2"]))?;
        early.finish(5, 2)?;
        assert!(early.running().is_err());
        assert!(early.finish(5, 0).is_err());
        let mut hanging = Session::start(Command::new("sleep").arg("15"))?;
        let pid = hanging.running()?;
        assert!(hanging.finish(0, 0).is_err());
        drop(hanging);
        #[cfg(target_os = "linux")]
        assert!(!PathBuf::from(format!("/proc/{pid}")).exists());
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod fixtures {
    use super::*;
    use crate::{notices::player::SDL_TEXTS, platform::PLAYER, runtime::desktop, stage::Stage};
    use serde_json::json;

    pub(crate) fn package(
        dir: &Path,
        platform: Platform,
        change: impl FnOnce(&Stage, &mut Value) -> Result<()>,
    ) -> Result<PathBuf> {
        let stage = Stage::new(dir.join("player"))?;
        let binary = platform.player_file();
        for name in [
            binary,
            "LICENSE",
            "COPYING.md",
            "THIRD_PARTY.md",
            "PLAYER.md",
            "SBOM.cdx.json",
            "licenses/rust-std/COPYRIGHT-library.html",
            "licenses/native/Fluent-MIT.txt",
            "licenses/native/apache-2.0.txt",
            "licenses/native/Flutter-BSD-3-Clause.txt",
            "licenses/option-ext-0.2.0/LICENSE.txt",
            "licenses/taffy-0.15.1/taffy-MIT.txt",
            "licenses/slint-1.19.1/GPL-3.0-only.txt",
        ] {
            stage.put(name, name)?;
        }
        for text in SDL_TEXTS {
            stage.put(&format!("licenses/SDL/{text}"), text)?;
        }
        if platform == Platform::Windows {
            for name in desktop::REQUIRED {
                stage.put(name, name)?;
            }
            stage.put(
                "licenses/clipboard-win-5.5.0/clipboard-win-BSL-1.0.txt",
                "clipboard",
            )?;
        } else {
            stage.put("licenses/native/Cantarell-OFL-1.1.txt", "font")?;
            stage.executable(binary)?;
        }
        let mut files = stage.inventory()?;
        for (name, item) in files.as_object_mut().unwrap() {
            if platform == Platform::Windows {
                item.as_object_mut().unwrap().remove("executable");
            } else {
                item["executable"] = json!(name == binary);
            }
        }
        let mut info = json!({"format":PLAYER,"target":platform.target(),"player":binary,
            "commit":"a".repeat(40),"cpu":"reference","native_rsp_default":true,
            "slint":"1.19.1","license":"GPL-3.0-only","missing_license_texts":[],"files":files,
            "source_date_epoch":1_700_000_000});
        change(&stage, &mut info)?;
        stage.manifest(&info)?;
        let out = dir.join(platform.player_name("aaaaaaaaaaaa"));
        if platform == Platform::Windows {
            archive::write_zip(&stage.path, &out, 1_700_000_000)?;
        } else {
            archive::write_tar(&out, 1_700_000_000, 5, |tar| {
                for (name, path) in crate::inputs::regular_files(&stage.path)? {
                    let mode = if name == binary && info["files"][binary]["executable"] == true {
                        0o755
                    } else {
                        0o644
                    };
                    archive::append_bytes(tar, &name, 1_700_000_000, mode, &fs::read(path)?)?;
                }
                Ok(())
            })?;
        }
        Ok(out)
    }

    #[test]
    fn either_host_can_check_both_player_layouts_and_reject_changes() -> Result<()> {
        for platform in [Platform::Linux, Platform::Windows] {
            let tmp = tempfile::tempdir()?;
            let path = package(tmp.path(), platform, |_, _| Ok(()))?;
            let unpacked = tmp.path().join("installed player");
            unpack(&path, &unpacked)?;
            assert_eq!(
                fs::read_to_string(unpacked.join(platform.player_file()))?,
                platform.player_file()
            );
            for key in [
                "target",
                "slint",
                "native_rsp_default",
                "cpu",
                "license",
                "format",
                "missing_license_texts",
                "commit",
            ] {
                let tmp = tempfile::tempdir()?;
                let path = package(tmp.path(), platform, |_, info| {
                    info[key] = json!("changed");
                    Ok(())
                })?;
                assert!(
                    unpack(&path, &tmp.path().join("unpacked")).is_err(),
                    "{key}"
                );
            }
            for name in [
                "THIRD_PARTY.md",
                "SBOM.cdx.json",
                "licenses/SDL/LICENSE.txt",
                "licenses/slint-1.19.1/GPL-3.0-only.txt",
                if platform == Platform::Linux {
                    "licenses/native/Cantarell-OFL-1.1.txt"
                } else {
                    "vcruntime140.dll"
                },
            ] {
                let tmp = tempfile::tempdir()?;
                let path = package(tmp.path(), platform, |stage, info| {
                    fs::remove_file(stage.path.join(name))?;
                    info["files"].as_object_mut().unwrap().remove(name);
                    Ok(())
                })?;
                assert!(
                    unpack(&path, &tmp.path().join("unpacked")).is_err(),
                    "{name}"
                );
            }
            let tmp = tempfile::tempdir()?;
            let path = package(tmp.path(), platform, |stage, _| {
                stage.put("extra", "unexpected")
            })?;
            assert!(unpack(&path, &tmp.path().join("unpacked")).is_err());
        }
        let tmp = tempfile::tempdir()?;
        let path = package(tmp.path(), Platform::Linux, |_, info| {
            info["files"]["bin/pinch64"]["executable"] = json!(false);
            Ok(())
        })?;
        assert!(unpack(&path, &tmp.path().join("unpacked")).is_err());
        Ok(())
    }
}
