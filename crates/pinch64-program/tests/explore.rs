// SPDX-License-Identifier: GPL-3.0-or-later

//! Exercise the journal and worker contract with an authored headless
//! stand-in. Real guest replay lives in pinch64-headless's cartridge tests.

#[path = "../../pinch64-artifacts/tests/support/mod.rs"]
mod support;
use pinch64_program::digest;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const PROGRAM: &str = env!("CARGO_BIN_EXE_pinch64-program");

struct Test {
    root: tempfile::TempDir,
    worker: PathBuf,
    image: PathBuf,
    start: PathBuf,
}

fn success(mut command: Command) -> Value {
    let output = command.output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    assert!(!String::from_utf8_lossy(&output.stdout).contains("PRIVATE"));
    serde_json::from_slice(&output.stdout).unwrap()
}

fn rejected(output: &Output, phrase: &str) {
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty());
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(!message.contains("PRIVATE"), "{message}");
    assert!(message.contains(phrase), "{message}");
}

fn refused(mut command: Command, phrase: &str) {
    rejected(&command.output().unwrap(), phrase);
}

fn data(path: impl AsRef<Path>) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

fn change(path: &Path, update: impl FnOnce(&mut Value)) {
    let mut value = data(path);
    update(&mut value);
    fs::write(path, serde_json::to_vec(&value).unwrap()).unwrap();
}

fn state(request: u32, scale: &str, payload: &str) -> String {
    let bytes = format!("request {request}\nrender-scale {scale}\n{payload}");
    format!(
        "pinch64-cartridge-state 1\nsha256 {}\n{bytes}",
        digest(bytes.as_bytes())
    )
}

impl Test {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let worker = support::binary(root.path(), "explorer.rs", "PRIVATE worker");
        let image = root.path().join("PRIVATE cartridge.z64");
        let start = root.path().join("PRIVATE start.script");
        let mut bytes = vec![0; 64];
        bytes[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
        fs::write(&image, &bytes).unwrap();
        fs::write(root.path().join("cartridge"), digest(&bytes)).unwrap();
        fs::write(&start, "2 0x1000 0 0\n").unwrap();
        Self {
            root,
            worker,
            image,
            start,
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn command(&self, action: &str, work: &Path) -> Command {
        let mut command = Command::new(PROGRAM);
        command
            .env("PINCH64_NATIVE_RSP", "0")
            .env("PINCH64_RDP_DEFER", "0")
            .args(["explore", action, "--binary"])
            .arg(&self.worker)
            .arg("--work")
            .arg(work);
        command
    }

    fn run(&self, work: &Path, extra: &[&str]) -> Command {
        let mut command = self.command("run", work);
        command
            .args([
                "--fields",
                "10",
                "--start-fields",
                "10",
                "--keep",
                "100",
                "--rounds",
                "7",
                "--tries",
                "3",
                "--last",
                "3",
                "--seed",
                "5",
                "--start-script",
            ])
            .arg(&self.start)
            .args(extra)
            .arg(&self.image);
        command
    }

    fn image(&self, work: &Path, name: &str) -> Command {
        let mut command = self.command("image", work);
        command.arg("--out").arg(self.path(name)).arg(&self.image);
        command
    }

    fn fault(&self, ordinal: usize, action: &str) {
        fs::write(self.path("fault"), format!("{ordinal}:{action}")).unwrap();
    }

    fn calls(&self) -> Vec<String> {
        fs::read_to_string(self.path("calls"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn checkpoint(&self) -> PathBuf {
        let payload = "authored checkpoint 180";
        for n in 180..=270 {
            fs::write(
                self.path(&format!("checkpoint-{n}")),
                state(n, "1", payload),
            )
            .unwrap();
        }
        fs::write(self.path("other-scale"), state(198, "2", payload)).unwrap();
        fs::write(&self.start, "182 0x1000 0 0\n").unwrap();
        self.path("checkpoint-180")
    }
}

fn no_pending(work: &Path) {
    assert!(fs::read_dir(work).unwrap().all(|entry| {
        !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".pending-")
    }));
}

#[test]
fn legacy_multitry_trace_and_kept_scripts_are_unchanged() {
    let game = Test::new();
    fs::write(game.path("check-environment"), []).unwrap();
    let work = game.path("PRIVATE work");
    let manifest = success(game.run(&work, &[]));
    assert_eq!(manifest, data(work.join("manifest.json")));
    assert_eq!(manifest["generator"], "mt19937-v1");
    assert_eq!(manifest["version"], 1);
    assert_eq!(manifest["options"]["launch"], json!(["--render"]));
    assert_eq!(manifest["trials"], 21);
    assert_eq!(manifest["pairs"], 800);
    assert_eq!(manifest["fields_run"], 220);
    // Pinned with the original generator, before resume existed.
    let starts = [
        0, 9, 9, 9, 18, 18, 9, 27, 18, 27, 36, 27, 18, 45, 45, 27, 36, 45, 54, 45, 54, 63,
    ];
    let expected = starts.map(|start| format!("{start} {} {}", start + 10, start != 0));
    assert_eq!(game.calls(), expected);
    assert_eq!(
        digest(&fs::read(game.path("trace")).unwrap()),
        "fa9a85c34fbd787f2e60a92d40222cafad908fbcb846c4dff0f435b90d29f4b4"
    );
    let signatures = [
        "39ae58eec45ab5e2",
        "35a9158a776a7cd2",
        "352ed931fb1d3ce9",
        "f0748dd646645c81",
        "19e4194e68f9b810",
        "2e57e3f673164c28",
        "c88c17fca6a164e0",
        "3644f77394cdf99e",
    ];
    let nodes = manifest["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 8);
    for (n, (node, hash)) in nodes.iter().zip(signatures).enumerate() {
        assert_eq!(node["id"], n);
        assert_eq!(node["parent"], json!(n.checked_sub(1)));
        assert_eq!(node["start"], 9 * n);
        assert_eq!(node["end"], 9 * n + 9);
        assert_eq!(node["new"], 100);
        assert!(node.get("state_sha256").is_none());
        let folder = work.join(format!("nodes/{n:04}"));
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 4);
        let script = fs::read(folder.join("input.script")).unwrap();
        assert!(script.starts_with(b"2 0x1000 0 0\n"));
        assert_eq!(node["script_sha256"], digest(&script));
        assert_eq!(&digest(&script)[..16], hash);
        assert_eq!(
            node["record_sha256"],
            digest(&fs::read(folder.join("retire.json")).unwrap())
        );
    }
    let trials = work.join("trials");
    assert_eq!(fs::read_dir(&trials).unwrap().count(), 14);
    for folder in fs::read_dir(trials).unwrap() {
        let folder = folder.unwrap().path();
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 2);
        assert!(folder.join("input.script").is_file() && folder.join("receipt.json").is_file());
    }
    let layout = success(game.image(&work, "result.z64"));
    assert_eq!(layout["memory_pairs"], 800);
    assert_eq!(layout["memory_pairs_in_no_part"], 0);
    assert_eq!(layout["parts"].as_array().unwrap().len(), 1);
    assert_eq!(layout["parts"][0]["node"], 7);
    assert_eq!(
        layout["sha256"],
        digest(&fs::read(game.path("result.z64")).unwrap())
    );
    let mut build = Command::new(PROGRAM);
    build
        .args(["map-build", "--derived-image", "--no-sweep", "--out"])
        .arg(game.path("map.toml"))
        .arg(game.path("result.z64"));
    for n in 0..8 {
        build.arg(work.join(format!("nodes/{n:04}/retire.json")));
    }
    assert!(success(build)["functions"]["mapped"].as_u64().unwrap() > 0);
    assert_eq!(success(game.run(&work, &["--resume"])), manifest);
    assert_eq!(game.calls(), expected);
    no_pending(&work);
}

#[test]
fn rejected_work_never_commits_and_zero_exit_is_insufficient() {
    let game = Test::new();
    // Start, kept continuation, then a rejected trial from the same
    // parent. The worker is still obliged to write a complete record.
    for (number, fault, message) in [
        (1, "receipt", "unexpected files"),
        (2, "extra", "unexpected files"),
        (3, "empty", "incomplete files"),
        (1, "script", "changed its input"),
        (2, "record", "readable retire record"),
        (1, "error", "status 13"),
    ] {
        let work = game.path(fault);
        let before = game.calls().len();
        game.fault(before + number, fault);
        refused(game.run(&work, &["--rounds", "1"]), message);
        assert_eq!(game.calls().len(), before + number);
        assert!(!work.join("manifest.json").exists());
        assert_eq!(data(work.join("progress.json"))["committed"], number - 1);
        no_pending(&work);
        if number == 3 {
            let result = success(game.run(&work, &["--rounds", "1", "--resume"]));
            assert_eq!(game.calls().len(), before + 5);
            assert_eq!(result["nodes"].as_array().unwrap().len(), 2);
        }
    }
    let work = game.path("seed only");
    let result = success(game.run(&work, &["--keep", "101", "--rounds", "1"]));
    assert_eq!(result["nodes"].as_array().unwrap().len(), 1);
    refused(game.run(&work, &[]), "must be new");
    refused(game.run(&game.path("render"), &["--no-render"]), "status 3");
    refused(
        game.run(&game.path("expansion"), &["--expansion-pak"]),
        "status 1",
    );
}

#[test]
fn resume_verifies_the_whole_prefix_before_any_more_guest_execution() {
    let game = Test::new();
    let work = game.path("PRIVATE work");
    game.fault(4, "error");
    refused(game.run(&work, &[]), "status 13");
    let before = game.calls();
    let resume = || game.run(&work, &["--resume"]);
    assert_eq!(before.len(), 4);
    for (flag, value) in [
        ("--seed", "6"),
        ("--tries", "1"),
        ("--start-fields", "11"),
        ("--keep", "101"),
    ] {
        refused(
            game.run(&work, &["--resume", flag, value]),
            "recipe does not match",
        );
    }
    for (path, bad) in [
        (game.start.clone(), "2 0x1000 0 0 \n"),
        (game.image.clone(), "other"),
        (work.join("nodes/0001/retire.json"), "{}"),
        (work.join("nodes/0001/state"), "other"),
        (work.join("trials/00002/input.script"), "1 0x9000 0 0\n"),
        (work.join("nodes/0001/receipt.json"), "{"),
        (
            work.join("progress.json"),
            r#"{"committed":0,"committed":3}"#,
        ),
    ] {
        let prior = fs::read(&path).unwrap();
        fs::write(&path, bad).unwrap();
        refused(resume(), "");
        fs::write(&path, prior).unwrap();
    }
    let marker = work.join("nodes/0001/receipt.json");
    let old = fs::read(&marker).unwrap();
    for (field, value) in [("parent", 8), ("new", 101)] {
        change(&marker, |sealed| {
            sealed["receipt"][field] = value.into();
            sealed["sha256"] = digest(&serde_json::to_vec(&sealed["receipt"]).unwrap()).into();
        });
        refused(resume(), "");
        fs::write(&marker, &old).unwrap();
    }
    let moved = work.join("misplaced");
    for missing in [
        "nodes/0001",
        "trials/00002",
        "progress.json",
        "nodes/0001/state",
    ] {
        fs::rename(work.join(missing), &moved).unwrap();
        refused(resume(), "");
        fs::rename(&moved, work.join(missing)).unwrap();
    }
    assert_eq!(game.calls(), before);
    // The rename of trial 2 succeeded but its progress update was
    // interrupted. Preserve this attempt and only retry attempt 3.
    let last = data(&marker);
    change(&work.join("progress.json"), |progress| {
        progress["committed"] = 2.into();
        progress["last_receipt_sha256"] = last["sha256"].clone();
    });
    let abandoned = work.join(".pending-torn");
    fs::create_dir(&abandoned).unwrap();
    fs::write(abandoned.join("input.script"), "uncommitted").unwrap();
    let complete = success(resume());
    assert_eq!(game.calls().len(), 23);
    assert_eq!(complete["pairs"], 800);
    no_pending(&work);
    fs::write(work.join("manifest.json"), "{}").unwrap();
    refused(resume(), "completed manifest");
    assert_eq!(game.calls().len(), 23);
}

#[test]
fn published_tail_with_a_lagging_progress_marker_is_never_run_twice() {
    let game = Test::new();
    let work = game.path("run");
    let args = ["--rounds", "1"];
    let expected = success(game.run(&work, &args));
    let calls = game.calls();
    fs::remove_file(work.join("manifest.json")).unwrap();
    let prior = data(work.join("trials/00002/receipt.json"));
    change(&work.join("progress.json"), |progress| {
        progress["committed"] = 3.into();
        progress["last_receipt_sha256"] = prior["sha256"].clone();
    });
    let moved = game.path("renamed");
    fs::rename(work, &moved).unwrap();
    assert_eq!(
        success(game.run(&moved, &["--rounds", "1", "--resume"])),
        expected
    );
    assert_eq!(game.calls(), calls);
    assert_eq!(data(moved.join("progress.json"))["committed"], 4);
}

#[test]
fn deep_start_checks_absolute_boundaries_on_every_attempt_and_before_dumping() {
    let game = Test::new();
    let checkpoint = game.checkpoint();
    let start = checkpoint.to_str().unwrap();
    let run = |work: &Path| game.run(work, &["--rounds", "1", "--start-state", start]);
    for (ordinal, fault, message) in [
        (1, "short", "post-start span"),
        (2, "wrong-scale", "render options"),
        (1, "wrong-request", "expected request"),
        (3, "wrong-request", "expected request"),
    ] {
        let work = game.path(&format!("{ordinal}-{fault}"));
        game.fault(game.calls().len() + ordinal, fault);
        refused(run(&work), message);
        assert_eq!(data(work.join("progress.json"))["committed"], ordinal - 1);
        assert!(!work.join("manifest.json").exists());
        no_pending(&work);
    }
    let work = game.path("deep");
    let manifest = success(run(&work));
    assert_eq!(manifest["version"], 2);
    assert_eq!(
        manifest["start_state"],
        json!({
            "request":180,"render_scale":1,"sha256":digest(&fs::read(&checkpoint).unwrap())
        })
    );
    assert_eq!(manifest["fields_run"], 40);
    assert_eq!(manifest["nodes"][0]["start"], 180);
    assert_eq!(manifest["nodes"][1]["end"], 198);
    for n in 0..2 {
        let state = work.join(format!("nodes/{n:04}/state"));
        assert_eq!(
            manifest["nodes"][n]["state_sha256"],
            digest(&fs::read(state).unwrap())
        );
    }
    let saved = work.join("nodes/0001/state");
    fs::copy(game.path("checkpoint-197"), &saved).unwrap();
    refused(game.image(&work, "bad.z64"), "expected request");
    refused(
        game.run(
            &work,
            &["--rounds", "1", "--start-state", start, "--resume"],
        ),
        "expected request",
    );
    assert!(!game.path("dumps").exists());
    fs::copy(game.path("checkpoint-198"), &saved).unwrap();
    fs::remove_file(checkpoint).unwrap();
    let layout = success(game.image(&work, "deep.z64"));
    assert_eq!(layout["start_state"], manifest["start_state"]);
    assert_eq!(layout["parts"][0]["fields"], 199);
    let dump = work.join("nodes/0001/memory-400000.bin");
    fs::write(&dump, "stale").unwrap();
    assert_eq!(success(game.image(&work, "again.z64")), layout);
    assert_eq!(fs::metadata(dump).unwrap().len(), 0x400000);
}

#[test]
fn reject_bad_checkpoint_or_script_before_creating_work_and_keep_the_semantic_check_in_headless() {
    let game = Test::new();
    let checkpoint = game.checkpoint();
    let work = game.path("PRIVATE deep");
    let run = || game.run(&work, &["--start-state", checkpoint.to_str().unwrap()]);
    for (content, message) in [
        ("bad".to_owned(), "start state"),
        (state(180, "2", "wrong"), "render options"),
        (state(180, "none", "wrong"), "render options"),
        (state(u32::MAX - 2, "1", "overflow"), "request count"),
        (
            state(180, "1", "valid").replace("request 180", "request 181"),
            "start state",
        ),
    ] {
        fs::write(&checkpoint, content).unwrap();
        refused(run(), message);
        assert!(!work.exists());
    }
    fs::write(&checkpoint, state(180, "1", "wrong cartridge")).unwrap();
    for invalid in ["179 0x0000 0 0\n", "190 0x0000 0 0\n"] {
        fs::write(&game.start, invalid).unwrap();
        refused(run(), "out of order or out of range");
        assert!(!work.exists());
    }
    assert!(game.calls().is_empty());
    fs::write(&game.start, "").unwrap();
    refused(run(), "status 24");
    assert_eq!(data(work.join("progress.json"))["committed"], 0);
    let nested = work.join(".pending-copy");
    fs::create_dir(&nested).unwrap();
    let copy = nested.join("checkpoint");
    fs::copy(&checkpoint, &copy).unwrap();
    refused(
        game.run(
            &work,
            &["--start-state", copy.to_str().unwrap(), "--resume"],
        ),
        "outside",
    );
    assert!(copy.is_file());
}

#[test]
fn script_command_reports_its_bytes_and_never_replaces_a_file() {
    let root = tempfile::tempdir().unwrap();
    let script = root.path().join("PRIVATE script");
    let run = |spec: &str| {
        let mut command = Command::new(PROGRAM);
        command
            .args(["explore", "script", "--out"])
            .arg(&script)
            .args(["--fields", "60", spec]);
        command
    };
    refused(run("0:1:2:1000"), "overlap");
    assert!(!script.exists());
    let result = success(run("0:36:2:1000"));
    let bytes = fs::read(&script).unwrap();
    assert_eq!(result["script_sha256"], digest(&bytes));
    assert_eq!(result["lines"], 4);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&script).unwrap().permissions().mode() & 0o077,
            0
        );
    }
    refused(run("0:36:2:8000"), "could not create");
    assert_eq!(fs::read(&script).unwrap(), bytes);
}

#[test]
fn image_rechecks_inputs_and_regenerates_dumps_for_an_older_completed_manifest() {
    let game = Test::new();
    let work = game.path("boot");
    success(game.run(&work, &["--rounds", "0"]));
    // Completed v1 manifests predate Rust and can lack local receipts.
    change(&work.join("manifest.json"), |value| {
        value.as_object_mut().unwrap().remove("generator");
        value["python"] = "3.13.0".into();
    });
    fs::remove_file(work.join("recipe.json")).unwrap();
    fs::remove_file(work.join("nodes/0000/receipt.json")).unwrap();
    let image = || game.image(&work, "derived.z64");
    for path in [
        game.image.clone(),
        work.join("nodes/0000/input.script"),
        work.join("nodes/0000/retire.json"),
    ] {
        let prior = fs::read(&path).unwrap();
        fs::write(&path, "changed").unwrap();
        refused(image(), "");
        fs::write(path, prior).unwrap();
    }
    assert!(!game.path("dumps").exists());
    fs::write(game.path("truncate"), "").unwrap();
    refused(image(), "not whole");
    fs::remove_file(game.path("truncate")).unwrap();
    let layout = success(image());
    assert_eq!(layout["memory_pairs"], 100);
    let prior = fs::read(game.path("derived.z64")).unwrap();
    refused(image(), "could not create");
    assert_eq!(fs::read(game.path("derived.z64")).unwrap(), prior);
}

#[cfg(unix)]
#[test]
fn explicit_dot_paths_and_bare_names_select_the_same_executable_the_recipe_hashes() {
    let game = Test::new();
    let local = game.path("other");
    fs::create_dir(&local).unwrap();
    let decoy = local.join(game.worker.file_name().unwrap());
    fs::copy(&game.worker, &decoy).unwrap();
    // A different (still executable) copy. Explicit selection may run it,
    // but may never resume a recipe based on the PATH version.
    {
        use std::io::Write;
        fs::OpenOptions::new()
            .append(true)
            .open(&decoy)
            .unwrap()
            .write_all(b"changed build")
            .unwrap();
    }
    let work = game.path("bare");
    let name = game.worker.file_name().unwrap().to_str().unwrap();
    let choose = |name: &str, flags: &[&str]| {
        let mut command = game.run(&work, flags);
        command
            .current_dir(&local)
            .env("PATH", game.root.path())
            .args(["--binary", name, "--rounds", "0"]);
        command
    };
    success(choose(name, &[]));
    assert_eq!(game.calls().len(), 1);
    assert_eq!(
        data(work.join("recipe.json"))["binary_sha256"],
        digest(&fs::read(&game.worker).unwrap())
    );
    refused(
        choose(&format!("./{name}"), &["--resume"]),
        "recipe does not match",
    );
    assert_eq!(game.calls().len(), 1);
    assert!(!local.join("calls").exists());
}

#[cfg(unix)]
#[test]
fn a_killed_parent_leaves_the_worker_lock_and_only_the_inflight_attempt_retries() {
    use rustix::process::{Pid, Signal, kill_process};
    use std::{
        process::Stdio,
        thread,
        time::{Duration, Instant},
    };

    struct Release(PathBuf);
    impl Drop for Release {
        fn drop(&mut self) {
            let _ = fs::write(&self.0, "");
        }
    }

    for interrupt in [false, true] {
        let game = Test::new();
        let work = game.path("run");
        game.fault(3, "wait");
        let release = Release(game.path("release"));
        let mut player = game
            .run(&work, &["--rounds", "1"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let resume = || game.run(&work, &["--rounds", "1", "--resume"]);
        let deadline = Instant::now() + Duration::from_secs(60);
        while !game.path("ready").exists() {
            assert!(player.try_wait().unwrap().is_none());
            assert!(Instant::now() < deadline, "worker did not start");
            thread::sleep(Duration::from_millis(10));
        }
        refused(resume(), "another run");
        assert_eq!(data(work.join("progress.json"))["committed"], 2);
        if interrupt {
            kill_process(Pid::from_raw(player.id() as i32).unwrap(), Signal::INT).unwrap();
            rejected(&player.wait_with_output().unwrap(), "run interrupted");
            no_pending(&work);
        } else {
            player.kill().unwrap();
            player.wait().unwrap();
            // No parent remains, but the still-running child has the same
            // open file description. Its unfinished writes are not a commit.
            refused(resume(), "another run");
        }
        assert_eq!(game.calls().len(), 3);
        assert!(!work.join("manifest.json").exists());
        drop(release);
        let lock = fs::File::open(work.join(".run.lock")).unwrap();
        while let Err(std::fs::TryLockError::WouldBlock) = lock.try_lock() {
            assert!(Instant::now() < deadline, "worker did not release the lock");
            thread::sleep(Duration::from_millis(10));
        }
        drop(lock);
        let result = success(resume());
        assert_eq!(result["trials"], 3);
        let calls = game.calls();
        assert_eq!(calls.len(), 5);
        assert_eq!(calls[2], calls[3]);
        no_pending(&work);
    }
}
