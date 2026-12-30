// SPDX-License-Identifier: GPL-3.0-or-later

use super::{PROGRAM, Reason, command::Transport, picture, require, ui, write_result};
use crate::{PACKAGE, nonce};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    fs,
    io::Read,
    path::Path,
    time::{Duration, Instant},
};

const PICKERS: [&str; 2] = ["com.android.documentsui", "com.google.android.documentsui"];
const TIMEOUT: Duration = Duration::from_secs(20);

pub struct Phone<'a, T> {
    adb: T,
    out: &'a Path,
}

impl<'a, T: Transport> Phone<'a, T> {
    pub fn new(adb: T, out: &'a Path) -> Self {
        Self { adb, out }
    }
    fn adb(&mut self, args: &[&str]) -> Result<Vec<u8>> {
        self.adb.execute(args, &[], TIMEOUT, false)
    }
    fn shell(&mut self, args: &[&str]) -> Result<String> {
        Ok(
            String::from_utf8(self.adb(&[&["shell"][..], args].concat())?)?
                .trim()
                .into(),
        )
    }
    fn cleanup(&mut self, args: &[&str]) -> Result<()> {
        self.adb
            .execute(&[&["shell"][..], args].concat(), &[], TIMEOUT, true)
            .map(|_| ())
            .map_err(|_| Reason("check pending cleanup").into())
    }

    pub fn inspect(&mut self, result: &mut Value) -> Result<()> {
        require(
            self.adb(&["get-state"])?.trim_ascii() == b"device"
                && self.adb(&["get-devpath"])?.starts_with(b"usb:"),
            "authorized USB required",
        )?;
        require(
            self.shell(&["dumpsys window | grep showing="])?
                .contains("showing=false"),
            "unlock the phone",
        )?;
        for key in [
            "ro.product.model",
            "ro.product.device",
            "ro.build.fingerprint",
            "ro.lineage.version",
            "ro.build.version.release",
            "ro.build.version.sdk",
        ] {
            result["properties"][key] = json!(self.shell(&["getprop", key])?);
        }
        result["page_size"] = json!(self.shell(&["getconf", "PAGE_SIZE"])?.parse::<u64>()?);
        result["power"] = json!(
            self.shell(&["dumpsys battery | grep -E 'powered:|level:|temperature:|status:'"])?
        );
        Ok(())
    }

    fn focused(&mut self, package: &str) -> Result<bool> {
        Ok(self
            .shell(&["dumpsys window | grep mCurrentFocus"])?
            .contains(&format!(" {package}/")))
    }

    fn dump(&mut self) -> Result<Vec<u8>> {
        self.adb(&["exec-out", "uiautomator", "dump", "/dev/tty"])
    }

    fn tap(&mut self, packages: &[&str], label: &str, title: bool) -> Result<()> {
        let dump = self.dump()?;
        let tree = ui::tree(&dump)?;
        let (package, x, y) = ui::target(&tree, packages, label, title)?;
        require(self.focused(package)?, "unexpected picker or UI")?;
        self.shell(&["input", "tap", &x.to_string(), &y.to_string()])?;
        Ok(())
    }

    pub(super) fn observe(
        &mut self,
        result: &mut Value,
        since: &str,
    ) -> Result<Option<&'static str>> {
        let pid = self.shell(&["pidof", PACKAGE])?;
        require(
            !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit()),
            "missing app process",
        )?;
        let log = self.shell(&[
            "logcat",
            "-d",
            "--pid",
            &pid,
            "-T",
            since,
            "-s",
            "nativeloader:D",
        ])?;
        let (entry, abi) = ui::loader(&log)?;
        result["loaded_abi"] = json!(abi);
        fs::write(self.out.join("loader.log"), format!("{entry}\n"))?;
        if abi != "arm64-v8a" {
            return Ok(Some("unexpected ABI"));
        }
        let surface = match ui::screen(&ui::tree(&self.dump()?)?)? {
            ui::Screen::Failed(reason) => return Ok(Some(reason)),
            ui::Screen::Running(bounds) => bounds,
        };
        require(self.focused(PACKAGE)?, "missing app surface")?;
        let image = self.adb(&["exec-out", "screencap", "-p"])?;
        require(
            self.focused(PACKAGE)? && self.shell(&["pidof", PACKAGE])? == pid,
            "app changed",
        )?;
        fs::write(self.out.join("neutral.png"), &image)?;
        let colors = picture::sample(&image, surface)?;
        result["srgb"] = json!(colors);
        Ok((!picture::matches(colors)).then_some("unexpected picture"))
    }

    fn installed(&mut self, digest: &str) -> Result<bool> {
        let installed = self.shell(&["pm", "list", "packages", PACKAGE])?;
        if !installed
            .lines()
            .any(|line| line == format!("package:{PACKAGE}"))
        {
            return Ok(false);
        }
        let path = self.shell(&["pm", "path", PACKAGE])?;
        let base = path.strip_prefix("package:").unwrap_or(&path);
        require(
            base.starts_with("/data/app/")
                && base.ends_with("/base.apk")
                && base
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_./=+~-".contains(&c))
                && !base.split('/').any(|s| matches!(s, "." | "..")),
            "unexpected package path",
        )?;
        Ok(self
            .shell(&["sha256sum", base])?
            .starts_with(&format!("{digest} ")))
    }

    pub(super) fn install(&mut self, result: &mut Value, path: &Path) -> Result<()> {
        let remote = format!("/data/local/tmp/pinch64-{}.apk", nonce()?);
        self.shell(&["test", "!", "-e", &remote])?;
        result["staged_apk"] = json!(remote);
        result["apk_cleanup"] = json!("pending");
        write_result(self.out, result)?;
        let upload = (|| -> Result<()> {
            let end = Instant::now() + Duration::from_secs(120);
            let mut file = fs::File::open(path)?;
            let mut bytes = [0; 48 * 1024];
            loop {
                let n = file.read(&mut bytes)?;
                if n == 0 {
                    break;
                }
                let left = end
                    .checked_duration_since(Instant::now())
                    .context(Reason("APK upload timed out"))?;
                self.adb.execute(
                    &["shell", "-T", &format!("cat >> {remote}")],
                    &bytes[..n],
                    TIMEOUT.min(left),
                    false,
                )?;
            }
            let hash = result["apk_sha256"].as_str().context("missing hash")?;
            require(
                self.shell(&["sha256sum", &remote])?
                    .starts_with(&format!("{hash} ")),
                "staged APK mismatch",
            )?;
            let outcome = self.adb.execute(
                &["shell", "pm", "install", "-r", &remote],
                &[],
                Duration::from_secs(60),
                false,
            )?;
            require(outcome.trim_ascii() == b"Success", "install failed")
        })();
        self.cleanup(&["rm", "-f", &remote])?;
        result["apk_cleanup"] = json!("complete");
        upload
    }

    pub fn exercise(&mut self, result: &mut Value, apk: &Path, reinstall: bool) -> Result<()> {
        result["stage"] = json!("verify or install APK");
        let hash = result["apk_sha256"]
            .as_str()
            .context("missing hash")?
            .to_owned();
        let reuse = !reinstall && self.installed(&hash)?;
        result["reused_apk"] = json!(reuse);
        if !reuse {
            self.install(result, apk)?;
            require(self.installed(&hash)?, "installed APK mismatch")?;
        }
        let name = format!("m1-{}.bin", &nonce()?[..12]);
        let remote = format!("/sdcard/Download/{name}");
        self.shell(&["test", "!", "-e", &remote])?;
        result["stage"] = json!("copy fixture");
        result["staged_file"] = json!(name);
        result["cleanup"] = json!("pending");
        write_result(self.out, result)?;
        let check = self.select_and_observe(result, &remote, &name);
        let persist = if let Ok(Some(reason)) = check {
            result["outcome"] = json!("fail");
            result["failure"] = json!(reason);
            write_result(self.out, result)
        } else {
            Ok(())
        };
        // A failed stop must not prevent the narrowly scoped file cleanup.
        // Never allow a passing check to survive unconfirmed cleanup.
        let stop = self.cleanup(&["am", "force-stop", PACKAGE]);
        self.cleanup(&["rm", "-f", &remote])?;
        stop?;
        result["cleanup"] = json!("complete");
        persist?;
        check?;
        result["stage"] = json!("finished");
        Ok(())
    }

    fn select_and_observe(
        &mut self,
        result: &mut Value,
        remote: &str,
        name: &str,
    ) -> Result<Option<&'static str>> {
        self.adb(&["push", PROGRAM, remote])?;
        let hash = result["program_sha256"].as_str().context("missing hash")?;
        require(
            self.shell(&["sha256sum", remote])?
                .starts_with(&format!("{hash} ")),
            "fixture mismatch",
        )?;
        let since = self.shell(&["date", "+%s.%3N"])?;
        require(
            since.split_once('.').is_some_and(|(s, ms)| {
                [s, ms]
                    .iter()
                    .all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            }),
            "device time unavailable",
        )?;
        result["stage"] = json!("launch and select document");
        self.shell(&[
            "am",
            "start",
            "-S",
            "-W",
            "-n",
            &format!("{PACKAGE}/.MainActivity"),
        ])?;
        self.tap(&[PACKAGE], "OPEN", false)?;
        self.tap(&PICKERS, "Show roots", false)?;
        self.tap(&PICKERS, "Downloads", true)?;
        result["stage"] = json!("select fixture");
        self.tap(&PICKERS, name, true)?;
        std::thread::sleep(Duration::from_secs(1));
        result["stage"] = json!("native load and picture");
        self.observe(result, &since)
    }
}
