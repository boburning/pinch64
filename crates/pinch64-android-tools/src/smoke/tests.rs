// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::PACKAGE;
use command::Transport;
use phone::Phone;
use std::sync::atomic::AtomicBool;

#[test]
fn busy_lease_is_unavailable_and_does_not_require_a_serial() -> Result<()> {
    let home = tempfile::tempdir()?;
    let state = home.path().join(".local/state/pinch64");
    fs::create_dir_all(&state)?;
    let held = lease(&state)?;
    let opts = Options {
        revision: "a".repeat(40),
        port: 5037,
        reinstall: false,
    };
    assert_eq!(opts.session(home.path().to_owned())?, ExitCode::from(2));
    let output = fs::read_dir(&state)?
        .find_map(|e| e.ok().map(|f| f.path()).filter(|p| p.is_dir()))
        .unwrap();
    assert_eq!(output.metadata()?.permissions().mode() & 0o777, 0o700);
    let data: Value = serde_json::from_slice(&fs::read(output.join("result.json"))?)?;
    assert_eq!(data["outcome"], "unavailable");
    assert_eq!(data["reason"], "device lease unavailable");
    drop(held);
    lease(&state)?;
    Ok(())
}

#[test]
fn stalled_upload_and_interruption_are_private_and_bounded() {
    let secret = "private synthetic serial";
    let err = command::capture(
        Command::new("sh").args(["-c", "sleep 10", secret]),
        &vec![0u8; 512 * 1024],
        Duration::from_millis(100),
        None,
        true,
    )
    .unwrap_err();
    assert_eq!(err.to_string(), "command timed out");
    let err = command::capture(
        &mut Command::new(secret),
        &[],
        Duration::from_secs(1),
        Some(&AtomicBool::new(true)),
        true,
    )
    .unwrap_err();
    assert_eq!(err.to_string(), "interrupted");
}

#[test]
fn select_only_a_unique_enabled_drawer_title() -> Result<()> {
    let nodes=["","picker:id/breadcrumb_text","android:id/title"].map(|resource|
        format!(r#"<node enabled="true" text="Downloads" package="com.android.documentsui" bounds="[10,20][30,40]" resource-id="{resource}"/>"#));
    let dump = format!(
        "<hierarchy>{}</hierarchy>UI hierarchy dumped",
        nodes.join("")
    );
    let tree = ui::tree(dump.as_bytes())?;
    let package = "com.android.documentsui";
    assert_eq!(
        ui::target(&tree, &[package], "Downloads", true)?,
        (package, 20, 30)
    );
    assert!(ui::target(&tree, &[package], "Downloads", false).is_err());
    assert!(ui::target(&tree, &[PACKAGE], "Downloads", true).is_err());
    Ok(())
}

#[derive(Default)]
struct Device {
    calls: Vec<Vec<String>>,
    bytes: Vec<u8>,
    staged_mismatch: bool,
    installed_mismatch: bool,
    cleanup_error: bool,
    picker_missing: bool,
    loaded: String,
    title: String,
    picker: usize,
    name: String,
}

impl Transport for &mut Device {
    fn execute(
        &mut self,
        args: &[&str],
        data: &[u8],
        timeout: Duration,
        cleanup: bool,
    ) -> Result<Vec<u8>> {
        self.calls
            .push(args.iter().map(|s| s.to_string()).collect());
        if cleanup {
            assert!(matches!(
                args,
                ["shell", "rm", "-f", _] | ["shell", "am", "force-stop", _]
            ));
            if self.cleanup_error {
                anyhow::bail!("private error");
            }
        }
        let reply = match args {
            ["shell", "pm", "list", "packages", _] => format!("package:{PACKAGE}"),
            ["shell", "pm", "path", _] => "package:/data/app/test/base.apk".into(),
            ["shell", "sha256sum", path] if path.starts_with("/data/app/") => {
                if self.installed_mismatch {
                    "wrong  path".into()
                } else {
                    "apk  path".into()
                }
            }
            ["shell", "sha256sum", path] if path.starts_with("/data/local/tmp/") => {
                if self.staged_mismatch {
                    "wrong  staged".into()
                } else {
                    "apk  staged".into()
                }
            }
            ["shell", "sha256sum", _] => "program  bin".into(),
            ["shell", "-T", cmd] => {
                assert!(cmd.starts_with("cat >> /data/local/tmp/pinch64-"));
                assert!(timeout <= Duration::from_secs(20) && data.len() <= 48 * 1024);
                self.bytes.extend(data);
                String::new()
            }
            ["shell", "pm", "install", "-r", _] => "Success".into(),
            ["shell", "date", _] => "1234567890.000".into(),
            ["shell", "pidof", _] => "42".into(),
            ["shell", "logcat", ..] => self.loaded.clone(),
            ["push", _, dest] => {
                self.name = dest.rsplit('/').next().unwrap().into();
                String::new()
            }
            ["shell", "dumpsys window | grep mCurrentFocus"] => format!(
                "mCurrentFocus=Window{{test u0 {}/.Activity}}",
                if self.picker == 1 {
                    PACKAGE
                } else {
                    "com.android.documentsui"
                }
            ),
            ["exec-out", "uiautomator", ..] => {
                if self.picker_missing {
                    return Ok(b"<hierarchy/>".to_vec());
                }
                let (package, label) = match self.picker {
                    0 => (PACKAGE, "OPEN"),
                    1 => ("com.android.documentsui", "Show roots"),
                    2 => ("com.android.documentsui", "Downloads"),
                    3 => ("com.android.documentsui", &*self.name),
                    _ => (PACKAGE, &*self.title),
                };
                self.picker += 1;
                format!(
                    r#"<hierarchy><node package="{package}" text="{label}" enabled="true" bounds="[0,0][8,8]" resource-id="android:id/title"/></hierarchy>"#
                )
            }
            ["shell", "test", "!", "-e", _]
            | ["shell", "input", "tap", ..]
            | ["shell", "rm", "-f", _]
            | ["shell", "am", ..] => String::new(),
            _ => panic!("Unexpected device call {args:?}"),
        };
        Ok(reply.into_bytes())
    }
}

fn receipt() -> Value {
    json!({"outcome":"unavailable","apk_sha256":"apk","program_sha256":"program"})
}

#[test]
fn bounded_bytes_verified_before_install_then_rechecked_and_removed() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("app.apk");
    let bytes = vec![37; 70_000];
    fs::write(&path, &bytes)?;
    for mismatch in [true, false] {
        let mut dev = Device {
            staged_mismatch: mismatch,
            ..Device::default()
        };
        let mut record = receipt();
        let install = Phone::new(&mut dev, dir.path()).install(&mut record, &path);
        assert_eq!(install.is_err(), mismatch);
        assert_eq!(dev.bytes, bytes);
        assert_eq!(dev.calls.iter().filter(|c| c[1] == "-T").count(), 2);
        assert_eq!(dev.calls.iter().any(|c| c[1] == "pm"), !mismatch);
        assert_eq!(
            dev.calls.last().unwrap().last().unwrap(),
            record["staged_apk"].as_str().unwrap()
        );
        assert_eq!(record["apk_cleanup"], "complete");
    }
    let mut dev = Device {
        installed_mismatch: true,
        ..Device::default()
    };
    let error = Phone::new(&mut dev, dir.path())
        .exercise(&mut receipt(), &path, false)
        .unwrap_err();
    assert_eq!(error.to_string(), "installed APK mismatch");
    assert_eq!(
        dev.calls
            .iter()
            .filter(|c| c[1] == "pm" && c[2] == "path")
            .count(),
        2
    );
    Ok(())
}

#[test]
fn picker_failure_stops_and_removes_only_the_new_fixture() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut dev = Device {
        picker_missing: true,
        ..Device::default()
    };
    let mut record = receipt();
    assert!(
        Phone::new(&mut dev, dir.path())
            .exercise(&mut record, Path::new("unused"), false)
            .is_err()
    );
    assert_eq!(record["cleanup"], "complete");
    assert_eq!(record["outcome"], "unavailable");
    let push = dev.calls.iter().find(|a| a[0] == "push").unwrap();
    assert_eq!(
        push[2],
        format!(
            "/sdcard/Download/{}",
            record["staged_file"].as_str().unwrap()
        )
    );
    assert_eq!(dev.calls.last().unwrap(), &["shell", "rm", "-f", &push[2]]);
    Ok(())
}

#[test]
fn a_confirmed_failure_survives_interrupted_cleanup() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut dev = Device {
        cleanup_error: true,
        loaded: "Load base.apk!/lib/arm64-v8a/libpinch64_android.so using loader: ok".into(),
        title: "The guest stopped: halt".into(),
        ..Device::default()
    };
    let mut record = receipt();
    assert!(
        Phone::new(&mut dev, dir.path())
            .exercise(&mut record, Path::new("unused"), false)
            .is_err()
    );
    assert_eq!(record["outcome"], "fail", "{record} {:?}", dev.calls);
    assert_eq!(record["failure"], "guest stopped");
    assert_eq!(record["cleanup"], "pending");
    let pending: Value = serde_json::from_slice(&fs::read(dir.path().join("result.json"))?)?;
    assert_eq!(pending["outcome"], "fail");
    assert_eq!(pending["staged_file"], record["staged_file"]);
    assert_eq!(pending["cleanup"], "pending");
    assert_eq!(dev.calls.last().unwrap()[1], "rm");
    Ok(())
}

#[test]
fn require_positive_loader_evidence_and_distinguish_contradictions() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let loaded = "Load base.apk!/lib/arm64-v8a/libpinch64_android.so using loader: ok";
    for (log, label, expected) in [
        (loaded.replace(": ok", " failed"), "", None),
        (
            loaded.replace("arm64-v8a", "x86_64"),
            "",
            Some("unexpected ABI"),
        ),
        (
            loaded.into(),
            "The scanout is outside the diagnostic subset",
            Some("scanout rejected"),
        ),
    ] {
        let mut dev = Device {
            loaded: log,
            title: label.into(),
            picker: 4,
            ..Device::default()
        };
        let observed = Phone::new(&mut dev, dir.path()).observe(&mut receipt(), "1234567890.000");
        if expected.is_some() {
            assert_eq!(observed?, expected);
        } else {
            assert_eq!(observed.unwrap_err().to_string(), "native load unconfirmed");
        }
    }
    Ok(())
}
