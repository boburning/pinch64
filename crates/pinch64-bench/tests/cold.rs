// SPDX-License-Identifier: GPL-3.0-or-later

#[path = "../../pinch64-artifacts/tests/support/mod.rs"]
mod support;

use pinch64_artifacts::digest;
use serde_json::{Value, json};
use std::{fs, process::Command};

struct Probe {
    dir: tempfile::TempDir,
    command: Command,
}

impl Probe {
    fn new(unchanged: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let build = support::binary(root, "headless.rs", "test player");
        let rom = root.join("private image.z64");
        fs::write(&rom, b"authored image").unwrap();
        let blank = [0xffu8; 512];
        let mut earned = blank;
        earned[0] = 0x20;
        let mut resumed = earned;
        if !unchanged {
            resumed[0] = 0x21;
        }
        for (phase, initial, final_save) in [("earn", blank, earned), ("resume", earned, resumed)] {
            let report = json!({"version":2,"format":"pinch64-cartridge-run","requested_fields":1,
                "expansion_pak":false,"renderer":unchanged.then_some("test"),"halt":null,
                "cartridge_sha256":digest(b"authored image"), "save_written":true,
                "save":{"busy":false,"kind":"eeprom","bytes":512,"changed":initial!=final_save,
                    "initial_sha256":digest(&initial),"final_sha256":digest(&final_save)},
                "fields":[{"index":1,"outcome":"field","ticks":100,"polls":[
                    {"count":1,"guest_ticks":50,"bytes":[64,0,0,0]},null,null,null],
                    "scanout":unchanged.then(|| json!({"rgb_sha256":"a".repeat(64)}))}]});
            fs::write(
                root.join(format!("{phase}.json")),
                serde_json::to_vec(&report).unwrap(),
            )
            .unwrap();
            fs::write(root.join(format!("{phase}.sav")), final_save).unwrap();
        }
        let mut command = Command::new(env!("CARGO_BIN_EXE_pinch64-bench"));
        command
            .arg("cold-return")
            .arg(build)
            .arg(rom)
            .args([
                "--timeout",
                "30",
                "--earn",
                "start",
                "1",
                &digest(&earned),
                "--resume",
                "continue",
                "1",
                &digest(&resumed),
                "--poll",
                "1",
                "40000000",
            ])
            .env("TMPDIR", root)
            .env("TEMP", root)
            .env("TMP", root);
        Self { dir, command }
    }

    fn verify(&mut self, status: i32, expected: &str) {
        let root = self.dir.path();
        let _ = fs::remove_file(root.join("calls"));
        let out = self.command.output().unwrap();
        assert_eq!(out.status.code(), Some(status), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(expected),
            "{out:?}"
        );
        assert!(!String::from_utf8_lossy(&out.stdout).contains("private"));
        if status == 0 {
            let result: Value = serde_json::from_slice(&out.stdout).unwrap();
            assert_eq!(result["resume"]["save_bytes"], 512);
            let calls = fs::read_to_string(root.join("calls")).unwrap();
            let rows: Vec<_> = calls.lines().collect();
            assert_eq!(rows.len(), 2);
            assert!(rows.iter().all(|s| s.contains("--controller-polls")));
            assert!(!rows[0].contains(r#""--save""#) && rows[1].contains(r#""--save""#));
        } else {
            assert!(out.stdout.is_empty());
        }
        assert!(
            fs::read_dir(root)
                .unwrap()
                .all(|e| !e.unwrap().path().is_dir())
        );
    }
}

#[test]
fn only_the_committed_save_crosses_the_two_processes() {
    let mut probe = Probe::new(false);
    probe.verify(0, "");
    probe.command.env("TEST_REPLACE", "1");
    probe.verify(1, "save or board changed on disk");
    probe.command.env_remove("TEST_REPLACE");
    fs::write(probe.dir.path().join("earn.sav"), [0u8; 512]).unwrap();
    probe.verify(1, "earn: committed progress");
    assert_eq!(
        fs::read_to_string(probe.dir.path().join("calls"))
            .unwrap()
            .lines()
            .count(),
        1
    );
}

#[test]
fn unchanged_progress_needs_a_rendered_objective_and_resumed_reply() {
    let mut probe = Probe::new(true);
    probe.verify(2, "rendered continuation");
    assert!(!probe.dir.path().join("calls").exists());
    probe
        .command
        .args(["--render", "--resume-rgb", &"a".repeat(64)]);
    probe.verify(0, "");
    let path = probe.dir.path().join("resume.json");
    let mut report: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    report["wider_view"] = json!(true);
    fs::write(&path, serde_json::to_vec(&report).unwrap()).unwrap();
    probe.verify(1, "unexpected cartridge or launch settings");
    report.as_object_mut().unwrap().remove("wider_view");
    report["fields"][0]["scanout"]["rgb_sha256"] = json!("b".repeat(64));
    fs::write(&path, serde_json::to_vec(&report).unwrap()).unwrap();
    probe.verify(1, "unexpected final resumed frame");
    report["fields"][0]["polls"][0]["guest_ticks"] = json!(101);
    fs::write(path, serde_json::to_vec(&report).unwrap()).unwrap();
    probe.verify(1, "outside the requested interval");
}

#[cfg(unix)]
#[test]
fn interrupted_replay_reaps_the_worker_and_removes_the_private_directory() {
    use rustix::process::{Pid, Signal, kill_process};
    use std::{
        thread,
        time::{Duration, Instant},
    };
    let mut probe = Probe::new(false);
    let root = probe.dir.path();
    let mut child = probe.command.env("TEST_ACTION", "hang").spawn().unwrap();
    let start = Instant::now();
    while !root.join("calls").is_file() {
        assert!(child.try_wait().unwrap().is_none());
        if start.elapsed() > Duration::from_secs(30) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("headless fixture failed to start");
        }
        thread::sleep(Duration::from_millis(10));
    }
    kill_process(Pid::from_raw(child.id() as i32).unwrap(), Signal::INT).unwrap();
    assert_eq!(child.wait().unwrap().code(), Some(1));
    assert!(
        fs::read_dir(root)
            .unwrap()
            .all(|e| !e.unwrap().path().is_dir())
    );
}

#[test]
fn repeated_expected_events_cannot_silently_reuse_the_first_oracle() {
    for extra in [
        &["--poll", "1", "80000000"][..],
        &["--earn", "PRIVATE", "2", "different"],
        &["--resume", "PRIVATE", "2", "different"],
    ] {
        let mut probe = Probe::new(false);
        probe.command.args(extra);
        probe.verify(2, "invalid arguments");
        assert!(!probe.dir.path().join("calls").exists());
    }
}
