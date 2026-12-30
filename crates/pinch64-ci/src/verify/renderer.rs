// SPDX-License-Identifier: GPL-3.0-or-later

use super::{observe, passed, run, test};
use anyhow::{Result, ensure};
use std::{env, fs, path::PathBuf, process::Command};

#[derive(Default)]
struct Mapping {
    imported: usize,
    mirrored: usize,
}

impl Mapping {
    fn collect(&mut self, cmd: Command) -> Result<()> {
        observe(cmd, true, |line| {
            self.imported += usize::from(line.contains("RDRAM imported"));
            self.mirrored += usize::from(line.contains("RDRAM mirrored"));
        })
    }

    fn require_mirror(&self, expected: Option<usize>) -> Result<()> {
        ensure!(
            self.imported == 0 && self.mirrored > 0 && expected.is_none_or(|n| n == self.mirrored),
            "Expected mirrored RDRAM, observed {} mirrored and {} imported lines",
            self.mirrored,
            self.imported
        );
        Ok(())
    }
}

pub fn import() -> Result<()> {
    let mut mapping = Mapping::default();
    mapping.collect(test(&["-p", "pinch64-rdp", "--", "--nocapture"]))?;
    ensure!(mapping.imported != 0, "No imported RDRAM fixture");
    Ok(())
}

fn destroyed(line: &str, slot: usize) -> bool {
    line.strip_prefix(&format!("scoped instance {slot} destroyed after "))
        .and_then(|s| s.strip_suffix(" format queries"))
        .is_some_and(|s| {
            !s.is_empty() && !s.starts_with('0') && s.bytes().all(|b| b.is_ascii_digit())
        })
}

pub fn dispatch() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let loader = temp.path().join("loader.so");
    run(Command::new("c++")
        .args([
            "-std=c++17",
            "-Wall",
            "-Wextra",
            "-Werror",
            "-fPIC",
            "-shared",
            "-pthread",
            "-Ithird_party/parallel-rdp-standalone/vulkan-headers/include",
            "crates/pinch64-rdp/tests/support/vulkan-instance-loader.cpp",
            "-ldl",
            "-o",
        ])
        .arg(&loader))?;
    let mut cmd = test(&[
        "-p",
        "pinch64-rdp",
        "--test",
        "vi_scanout",
        "independent_vulkan_contexts",
        "--",
        "--test-threads=1",
        "--nocapture",
    ]);
    cmd.env("GRANITE_VULKAN_LIBRARY", loader);
    // Granite falls back to the system loader if our scoped loader cannot open.
    let mut queried = [false; 2];
    observe(cmd, true, |line| {
        for (i, seen) in queried.iter_mut().enumerate() {
            *seen |= destroyed(line, i);
        }
    })?;
    ensure!(
        queried == [true, true],
        "Missing scoped format queries from one or both Vulkan instances"
    );
    Ok(())
}

fn manifest() -> PathBuf {
    if let Some(files) = env::var_os("VK_DRIVER_FILES") {
        let mut paths = env::split_paths(&files);
        if let (Some(one), None) = (paths.next(), paths.next()) {
            return one;
        }
    }
    let dir = PathBuf::from("/usr/share/vulkan/icd.d");
    let arch = dir.join(format!("lvp_icd.{}.json", env::consts::ARCH));
    if arch.is_file() {
        arch
    } else {
        dir.join("lvp_icd.json")
    }
}

pub fn selection() -> Result<()> {
    // Exercise fallback and an explicit override with two enumerations of
    // the same driver. A second physical device is unnecessary.
    let icd = manifest();
    let temp = tempfile::tempdir()?;
    let paths = ["first.json", "second.json"].map(|name| temp.path().join(name));
    for path in &paths {
        fs::copy(&icd, path)?;
    }
    let files = env::join_paths(paths)?;
    for force in [false, true] {
        let mut cmd = test(&["-p", "pinch64-rdp", "--test", "device_selection"]);
        cmd.env("VK_DRIVER_FILES", &files)
            .env("PINCH64_REQUIRE_TWO_DEVICES", "1")
            .env_remove("GRANITE_VULKAN_DEVICE_INDEX");
        if force {
            cmd.env("GRANITE_VULKAN_DEVICE_INDEX", "1")
                .args(["--", "--ignored"]);
        }
        passed(cmd, &[])?;
    }
    Ok(())
}

fn host() -> Command {
    test(&["-p", "pinch64-host", "--features", "rdp"])
}

pub fn host_import() -> Result<()> {
    run(&mut test(&[
        "-p",
        "pinch64-core",
        "--features",
        "rdp-output-window",
        "--lib",
    ]))?;
    let mut cmd = host();
    cmd.args(["--", "--nocapture"]);
    let mut mapping = Mapping::default();
    mapping.collect(cmd)?;
    ensure!(
        mapping.imported != 0 && mapping.mirrored == 0,
        "Expected only imported host RDRAM"
    );
    Ok(())
}

fn mirror(mut cmd: Command, args: &[&str], immediate: bool) -> Command {
    cmd.env("PARALLEL_RDP_ALLOW_EXTERNAL_HOST", "0").args(args);
    if immediate {
        cmd.env("PINCH64_RDP_DEFER", "0");
    }
    cmd
}

pub fn host_mirror() -> Result<()> {
    let lib = [
        "--lib",
        "--",
        "render::",
        "cartridge::restore_tests",
        "cartridge::frontend_tests",
        "--nocapture",
    ];
    let cart = ["--test", "cartridge", "--", "rendered::", "--nocapture"];
    let mut mapping = Mapping::default();
    mapping.collect(mirror(host(), &lib, false))?;
    mapping.collect(mirror(host(), &cart, false))?;
    mapping.require_mirror(None)?;

    let mut immediate = Mapping::default();
    immediate.collect(mirror(host(), &cart, true))?;
    immediate.require_mirror(None)
}

pub fn scenes() -> Result<()> {
    let scenes = || {
        test(&[
            "-p",
            "pinch64-headless",
            "--features",
            "rdp",
            "--test",
            "cartridge_run",
            "--",
            "scene",
            "coverage_restore",
            "--nocapture",
        ])
    };
    // The authored scene, libdragon and CVR1 must all exercise the fallback.
    for immediate in [false, true] {
        if immediate {
            run(scenes().env("PINCH64_RDP_DEFER", "0"))?;
        }
        let mut mapping = Mapping::default();
        mapping.collect(mirror(scenes(), &[], immediate))?;
        mapping.require_mirror(Some(3))?;
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn the_fallback_and_both_dispatch_slots_must_really_run() {
    let mut mapping = Mapping::default();
    assert!(mapping.require_mirror(None).is_err());
    mapping.mirrored = 2;
    assert!(mapping.require_mirror(Some(3)).is_err());
    mapping.mirrored = 3;
    mapping.require_mirror(Some(3)).unwrap();
    mapping.imported = 1;
    assert!(mapping.require_mirror(None).is_err());
    let line = "scoped instance 1 destroyed after 20 format queries";
    assert!(destroyed(line, 1));
    assert!(!destroyed(line, 0));
    assert!(!destroyed(&line.replace("20", "0"), 1));
    assert!(!destroyed(&format!("{line}x"), 1));
}
