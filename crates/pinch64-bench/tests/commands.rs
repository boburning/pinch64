// SPDX-License-Identifier: GPL-3.0-or-later

#[path = "../../pinch64-artifacts/tests/support/mod.rs"]
mod support;

use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const BENCH: &str = env!("CARGO_BIN_EXE_pinch64-bench");

fn command(root: &Path, task: &str) -> Command {
    // Cache keys include the checker. Pin its inode where the build and
    // scratch directory share a filesystem. Never open an executable for
    // writing in parallel with other tests spawning children (ETXTBSY).
    let driver = root.join(format!("bench driver{}", std::env::consts::EXE_SUFFIX));
    let mut command = if driver.exists() || fs::hard_link(BENCH, &driver).is_ok() {
        Command::new(driver)
    } else {
        Command::new(BENCH)
    };
    command
        .current_dir(root)
        .env_remove("PINCH64_NATIVE_RSP")
        .arg(task);
    command
}

fn check(mut command: Command, expected: i32) -> Output {
    let out = command.output().unwrap();
    assert_eq!(out.status.code(), Some(expected), "{command:?}\n{out:?}");
    assert!(
        !String::from_utf8_lossy(&out.stderr).contains("panicked"),
        "{out:?}"
    );
    out
}

fn headless(root: &Path, name: &str, report: &Value) -> PathBuf {
    let path = support::binary(root, "headless.rs", name);
    fs::write(
        path.with_extension("json"),
        serde_json::to_vec(report).unwrap(),
    )
    .unwrap();
    path
}

fn report() -> Value {
    json!({"format":"pinch64-cartridge-run","version":2,"requested_fields":2,"halt":null,
        "fields":[{"index":1,"outcome":"field","ticks":100},{"index":2,"outcome":"field","ticks":200}]})
}

#[test]
fn sdl_profile_patch_still_applies_to_current_sources() {
    assert!(
        Command::new("git")
            .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
            .args([
                "apply",
                "--check",
                "--whitespace=error-all",
                "tools/bench/sdl-pgo-observations.patch"
            ])
            .status()
            .unwrap()
            .success()
    );
}

#[test]
fn timed_children_use_local_paths_and_fail_without_a_summary() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let build = headless(root, "local executable", &report());
    let build = build.file_name().unwrap();
    let prepare = || {
        let mut cmd = command(root, "run");
        cmd.env("PATH", root.join("unused"))
            .args([
                "--format",
                "json",
                "--fields",
                "2",
                "--runs",
                "1",
                "--arg=--input",
                "--arg=two words",
                "guest file.z64",
            ])
            .arg(build);
        cmd
    };
    let mut cmd = prepare();
    cmd.arg(build).args(["--baseline", "2", "--timeout", "20"]);
    let valid = check(cmd, 0);
    let result: Value = serde_json::from_slice(&valid.stdout).unwrap();
    assert_eq!(result["completed_vi_fields"], 2);
    assert_eq!(result["paired_comparisons"][0]["baseline_build_index"], 2);
    let calls = fs::read_to_string(root.join("calls")).unwrap();
    assert_eq!(calls.lines().count(), 2);
    assert!(
        calls.contains(r#""--fields", "2", "--input", "two words", "guest file.z64""#),
        "{calls}"
    );

    for (action, limit, error) in [
        ("fail", "10", "failed with status 7: authored failure"),
        ("hang", "0.05", "exceeded the 0.05 s timeout in round 1"),
    ] {
        let mut cmd = prepare();
        cmd.env("TEST_ACTION", action).args(["--timeout", limit]);
        let result = check(cmd, 1);
        assert!(result.stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&result.stderr).contains(error),
            "{result:?}"
        );
    }
}

#[test]
fn invalid_options_are_usage_errors_before_fingerprinting() {
    for options in [
        &["--baseline", "0"][..],
        &["--baseline", "-1"],
        &["--baseline", "3"],
        &["--baseline", "1.5"],
        &["--runs", "0"],
        &["--timeout", "NaN"],
        &["--timeout", "0"],
        &["--timeout", "1e99"],
        &["--rsp-blocks", "on"],
        &[
            "--rsp-blocks",
            "on",
            "--rsp-blocks",
            "off",
            "--arg=--require-rsp-segment",
        ],
    ] {
        let mut cmd = Command::new(BENCH);
        cmd.arg("run")
            .args(options)
            .args(["guest", "missing", "missing"]);
        let result = check(cmd, 2);
        assert!(result.stdout.is_empty());
    }
}

fn sweep_case(root: &Path) -> (Command, PathBuf, PathBuf) {
    use pinch64_artifacts::digest;
    let mut rom = [0u8; 4096];
    rom[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    let path = root.join("private game.z64");
    fs::write(&path, rom).unwrap();
    let mut sample = report();
    for row in sample["fields"].as_array_mut().unwrap() {
        row["polls"] = json!([null, null, null, null]);
        row["audio"] = Value::Null;
        row["scanout"] = Value::Null;
    }
    sample.as_object_mut().unwrap().extend(
        json!({"cartridge_sha256":digest(&rom),
        "expansion_pak":false,"renderer":null,"save":null,"eeprom_activity":null,
        "input_sha256":"a".repeat(64),"state_digest":"b".repeat(64),
        "audio":{"frames":0,"incomplete":false,"pcm_sha256":"c".repeat(64)}})
        .as_object()
        .unwrap()
        .clone(),
    );
    let base = headless(root, "first", &sample);
    let second = headless(root, "second", &sample);
    let mut cmd = command(root, "sweep");
    cmd.args(["--fields", "2", "--timeout", "10", "--cache", "matches"])
        .arg(base)
        .arg(&second)
        .arg(&path);
    (cmd, path, second.with_extension("json"))
}

#[test]
fn cached_matches_bind_both_identities_the_input_and_renderer_settings() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let (mut cmd, rom, _) = sweep_case(root);
    let script = root.join("local controls");
    fs::write(&script, b"first").unwrap();
    cmd.arg("--input").arg(&script);
    let check_once = |cmd: &mut Command, expected: &str| {
        let out = cmd.output().unwrap();
        assert!(out.status.success(), "{out:?}");
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(
            text.contains(expected) && !text.contains("private") && !text.contains("wall"),
            "{text}"
        );
    };
    check_once(&mut cmd, "matched 1, reused 0");
    check_once(&mut cmd, "matched 0, reused 1");
    assert_eq!(
        fs::read_to_string(root.join("calls"))
            .unwrap()
            .lines()
            .count(),
        2
    );
    fs::write(&script, b"second").unwrap();
    check_once(&mut cmd, "matched 1, reused 0");
    cmd.env("PINCH64_RDP_DEFER", "unique");
    check_once(&mut cmd, "matched 1, reused 0");
    let mut bytes = fs::read(&rom).unwrap();
    for pair in bytes.as_chunks_mut::<2>().0 {
        pair.swap(0, 1);
    }
    fs::write(&rom, &bytes).unwrap();
    check_once(&mut cmd, "matched 1, reused 0");
    let mut count = 0;
    for entry in fs::read_dir(root.join("matches")).unwrap() {
        let path = entry.unwrap().path();
        let marker = fs::read_to_string(&path).unwrap();
        assert_eq!(
            marker,
            format!(
                "pinch64-sweep matched {}\n",
                path.file_stem().unwrap().to_str().unwrap()
            )
        );
        count += 1;
    }
    assert_eq!(count, 4);
}

#[test]
fn no_checkpoint_for_mismatches_mutation_or_untrusted_prior_output() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let (mut cmd, rom, second) = sweep_case(root);
    let cache = root.join("matches");
    let expected = fs::read(&second).unwrap();
    let mut sample: Value = serde_json::from_slice(&expected).unwrap();
    sample["fields"][1]["polls"][0] = json!({"guest_ticks":115,"bytes":[1,0,0,0]});
    fs::write(&second, serde_json::to_vec(&sample).unwrap()).unwrap();
    let failed = |cmd: &mut Command, reason: &str| {
        let out = cmd.output().unwrap();
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(reason),
            "{out:?}"
        );
    };
    failed(&mut cmd, "/fields/1/polls/0");
    assert_eq!(fs::read_dir(&cache).unwrap().count(), 0);
    sample["fields"][1]["polls"][0] = Value::Null;
    sample["wider_view"] = json!(true);
    let first = second.with_file_name("first.json");
    for file in [&first, &second] {
        fs::write(file, serde_json::to_vec(&sample).unwrap()).unwrap();
    }
    failed(&mut cmd, "unexpected cartridge observations");
    fs::write(&first, &expected).unwrap();
    assert_eq!(fs::read_dir(&cache).unwrap().count(), 0);
    fs::write(&second, expected).unwrap();
    let before = fs::read(&rom).unwrap();
    failed(
        cmd.env("TEST_ACTION", "change"),
        "changed during comparison",
    );
    failed(cmd.env_remove("TEST_ACTION"), "length");
    assert_eq!(fs::read_dir(&cache).unwrap().count(), 0);
    fs::write(&rom, before).unwrap();
    assert!(cmd.output().unwrap().status.success());
    let marker = fs::read_dir(&cache)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    fs::write(&marker, "damaged").unwrap();
    fs::remove_file(root.join("calls")).unwrap();
    failed(&mut cmd, "invalid checkpoint");
    assert_eq!(fs::read_to_string(&marker).unwrap(), "damaged");
    #[cfg(unix)]
    {
        fs::remove_file(&marker).unwrap();
        std::os::unix::fs::symlink(&rom, &marker).unwrap();
        failed(&mut cmd, "symlink");
    }
    assert!(!root.join("calls").exists());
}

#[test]
fn m64_inspection_uses_sample_indices_and_only_the_pinned_movie_can_drive_the_sm64_runner() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut data = vec![0; 1024];
    data[..8].copy_from_slice(b"M64\x1a\x03\0\0\0");
    data[20] = 60;
    data[21] = 1;
    data[24] = 3;
    data[28] = 2;
    data[32] = 1;
    let plugin = b"TAS Input Plugin 0.6";
    data[418..418 + plugin.len()].copy_from_slice(plugin);
    data.extend([0; 8]);
    data.extend([32, 26, 128, 127]);
    let name = "private name.m64";
    fs::write(root.join(name), &data).unwrap();
    let mut inspect = command(root, "m64");
    inspect.args([
        name,
        "--changes",
        "--sha256",
        &pinch64_artifacts::digest(&data),
    ]);
    let result: Value = serde_json::from_slice(&check(inspect, 0).stdout).unwrap();
    assert_eq!(result["result"], "source_only");
    assert_eq!(
        result["changes"],
        json!([[0, "0x0000", 0, 0], [2, "0x201a", -128, 127]])
    );
    let mut run = command(root, "sm64-m64");
    run.args([
        name,
        "--run",
        "no executable",
        "no rom",
        "no results",
        "--castle",
    ]);
    let failed = check(run, 2);
    assert!(failed.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&failed.stderr).contains(name));
    assert!(!root.join("no results").exists());
}

#[path = "support/survey.rs"]
mod survey;

#[test]
fn survey_retries_inconclusive_routes_and_resumes_only_settled_records_for_the_same_setup() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    let mut bytes = [0u8; 4096];
    bytes[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    bytes[0x20..0x24].copy_from_slice(b"TEST");
    bytes[0x3b..0x3f].copy_from_slice(b"NXXE");
    let digest = pinch64_artifacts::digest(&bytes);
    let name = "private name.z64";
    fs::write(root.join(name), bytes).unwrap();
    let build = headless(root, "test host", &json!({"wrong":"format"}));
    fs::write(
        root.join("varied.json"),
        serde_json::to_vec(&survey::report(&digest, true)).unwrap(),
    )
    .unwrap();
    let setup = |out: &str, host: &str, date: &str| {
        let mut cmd = command(root, "survey");
        for (key, _) in std::env::vars_os() {
            if key.as_encoded_bytes().starts_with(b"PINCH64_") {
                cmd.env_remove(key);
            }
        }
        cmd.args([
            "run",
            "--build",
            "0123456789abcdef0123456789abcdef01234567",
            "--host",
            host,
            "--renderer",
            "test",
            "--date",
            date,
            "--fields",
            "120",
            "--jobs",
            "2",
            "--timeout",
            "10",
            "--cache",
            "checkpoints",
            "--out",
            out,
        ])
        .arg(&build)
        .arg(name);
        cmd
    };
    let observe = |out: &str| -> Value {
        let doc = fs::read_to_string(root.join(out)).unwrap();
        assert!(!doc.contains(name));
        serde_json::from_str(&doc).unwrap()
    };
    let calls = || {
        fs::read_to_string(root.join("calls"))
            .unwrap()
            .lines()
            .count()
    };
    let date = "2026-12-15";
    let next = "2026-12-16";
    let mut ambient = setup("ambient", "initial", date);
    ambient.env("PINCH64_RDP_DEFER", "0");
    check(ambient, 1);
    check(setup("impossible", "initial", "2026-13-01"), 1);
    assert!(!root.join("calls").exists());
    let mut first = setup("first", "initial", date);
    first.arg("private missing.z64");
    let skipped = check(first, 1);
    assert!(!String::from_utf8_lossy(&skipped.stderr).contains("private"));
    assert_eq!(calls(), 2);
    let arguments = fs::read_to_string(root.join("calls")).unwrap();
    let mut routes = arguments.lines();
    assert!(routes.next().unwrap().contains("--no-pak"));
    let varied = routes.next().unwrap();
    assert!(varied.contains("--controller-pak") && !varied.contains("--no-pak"));
    let first = observe("first");
    let row = &first["revisions"][0];
    assert_eq!(row["sha256"], digest);
    assert_eq!(row["save_board"], "EEPROM 4 Kibit");
    let observation = &row["observations"][0];
    assert_eq!(observation["outcome"], "passed");
    assert_eq!(observation["level"], "Boots");
    assert!(
        observation["result"]
            .as_str()
            .unwrap()
            .contains("harness error")
    );
    let resume = check(setup("resumed", "initial", next), 0);
    assert!(String::from_utf8_lossy(&resume.stdout).contains("(reused)"));
    assert_eq!(observe("resumed"), first);
    assert_eq!(calls(), 2);
    check(setup("first", "initial", next), 1);
    let mut duplicate = setup("second", "another", next);
    duplicate.arg(name);
    check(duplicate, 0);
    let second = observe("second");
    assert_eq!(second["revisions"].as_array().unwrap().len(), 1);
    assert_eq!(second["revisions"][0]["observations"][0]["tested_at"], next);
    let entries: Vec<_> = fs::read_dir(root.join("checkpoints"))
        .unwrap()
        .map(|p| p.unwrap().path())
        .collect();
    assert_eq!(entries.len(), 2);
    let count = calls();
    // Swapping two well-formed checkpoints for the same cartridge must
    // not silently attach another host's result to this setup.
    let old = fs::read(&entries[0]).unwrap();
    fs::copy(&entries[1], &entries[0]).unwrap();
    fs::write(&entries[1], old).unwrap();
    let bad = check(setup("damaged", "initial", next), 1);
    assert!(String::from_utf8_lossy(&bad.stderr).contains("damaged checkpoint"));
    assert_eq!(calls(), count);
    assert_eq!(observe("damaged")["revisions"], json!([]));

    let mut identify = command(root, "survey");
    identify.args(["identify", name]);
    let result = check(identify, 1);
    assert!(result.stdout.is_empty());
    assert!(String::from_utf8_lossy(&result.stderr).contains("no matching cartridge"));
}
