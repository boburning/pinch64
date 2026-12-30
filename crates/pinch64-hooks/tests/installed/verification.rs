// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use rustix::process::{Pid, Signal, kill_process};
use std::process::Child;
use std::time::{Duration, Instant};

const DIRECT: &str = "cargo test test_private";
const SCRIPT: &str = r#"
if test "$WAIT" = yes; then
    touch "$HOME/started"
    count=0
    until test -f "$HOME/release"; do
        count=$((count+1))
        test "$count" -lt 1000 || exit 86
        sleep 0.01
    done
fi
if test "$1" != test; then exec "$@"; fi
test "$2" = 'test_private' || exit 87
echo PRIVATE-OUTPUT
echo 'private report' >&2
exit "$CODE"
"#;

fn runs(state: &Value) -> &serde_json::Map<String, Value> {
    state["runs"].as_object().unwrap()
}

fn only_run(state: &Value) -> &Value {
    assert_eq!(runs(state).len(), 1);
    runs(state).values().next().unwrap()
}

impl Clone {
    fn with_runner() -> Self {
        let repo = Self::installed();
        command_file(&repo.bin.join("cargo"), SCRIPT);
        command_file(&repo.bin.join("delay"), SCRIPT);
        repo
    }

    fn observe(&self, event: &str, command: &str, turn: &str, response: Value) {
        let payload = json!({"tool_name":"Bash","tool_input":{"command":command},"turn_id":turn,"tool_response":response});
        assert_eq!(self.fire(event, payload), json!({}));
    }

    fn runner(&self, code: u8) -> Command {
        let mut cmd = self.launcher();
        cmd.arg("run").env("CODE", code.to_string());
        cmd
    }

    fn hold(&self, cwd: &Path, id: &str, code: u8, delayed: bool) -> Child {
        let started = self.home.join("started");
        let release = self.home.join("release");
        for path in [&started, &release] {
            if path.exists() {
                fs::remove_file(path).unwrap();
            }
        }
        let mut cmd = if delayed {
            let mut cmd = self.cmd(self.bin.join("delay"));
            cmd.arg(self.root.join(".git/pinch64-hooks"))
                .arg("run")
                .env("CODE", code.to_string());
            cmd
        } else {
            self.runner(code)
        };
        let mut child = cmd
            .current_dir(cwd)
            .args(["--", "cargo", "test", "test_private"])
            .env("CODEX_THREAD_ID", id)
            .env("WAIT", "yes")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        while !started.exists() {
            assert!(
                child.try_wait().unwrap().is_none(),
                "child exited before reaching barrier"
            );
            assert!(Instant::now() < deadline, "child did not reach barrier");
            std::thread::sleep(Duration::from_millis(5));
        }
        child
    }

    fn resume(&self, child: Child, code: i32) {
        write(self.home.join("release"), "");
        check_output(child.wait_with_output().unwrap(), code);
    }

    fn single_run(&self, code: u8) {
        check_output(
            self.runner(code)
                .args(["--", "cargo", "test", "test_private"])
                .output()
                .unwrap(),
            i32::from(code),
        );
    }
}

fn check_output(output: Output, code: i32) {
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    assert_eq!(output.stdout, b"PRIVATE-OUTPUT\n");
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains("private report")
    );
}

#[test]
fn direct_commands_never_prove_success_and_replayed_posts_do_not_erase_warnings() {
    let repo = Clone::installed();
    repo.observe("PreToolUse", DIRECT, "turn", Value::Null);
    for response in [
        json!(r#"{"exit_code":0}"#),
        json!({"output":"Exit code 0"}),
        json!({"exit_code":0}),
        json!({"session_id":321,"exit_code":null,"metadata":{"exit_code":0}}),
        json!({"exitCode":false}),
        json!({"exitCode":0,"metadata":{"exit_code":1}}),
        json!({"session_id":{}}),
        json!({"exit_code":0,"sessionId":2}),
        json!({"exit_code":null,"exitCode":0}),
        json!({"exit_code":0,"signal":9}),
        json!({"exit_code":0,"status":"running"}),
        json!({"exit_code":0,"timeout":true}),
        json!({"exit_code":0,"cancelled":true}),
    ] {
        repo.observe("PostToolUse", DIRECT, "turn", response);
        let result = repo.fire("Stop", json!({}));
        let message = result["systemMessage"].as_str().unwrap();
        assert!(message.contains("unknown") && !message.contains("passed"));
        assert!(message.contains(r#"git-common-dir)/pinch64-hooks" run -- COMMAND"#));
    }
    assert!(
        repo.fire("Stop", json!({}))
            .to_string()
            .contains("interruption")
    );
    // Record enough distinct turns to evict older observations, then replay a delayed success.
    for n in 0..49 {
        repo.observe("PreToolUse", DIRECT, &n.to_string(), Value::Null);
    }
    assert_eq!(repo.checkpoint()["retired"], true);
    assert_eq!(repo.fire("Stop", json!({})), json!({}));
    repo.observe(
        "PostToolUse",
        DIRECT,
        "new",
        json!({"metadata":{"exit_code":1}}),
    );
    for turn in ["turn", "new", "new"] {
        repo.observe("PostToolUse", DIRECT, turn, json!({"exitCode":0}));
    }
    assert!(
        repo.fire("Stop", json!({"turn_id":"new"}))
            .to_string()
            .contains("failure")
    );
    assert!(repo.checkpoint().get("runs").is_none());
}

#[test]
fn recognized_explicit_checks_exclude_dry_runs_and_keep_negative_control_distinct() {
    let repo = Clone::installed();
    for cmd in [
        "cargo test --no-run",
        "python3 -m unittest --help",
        "cargo xtask skills --write",
        "cargo xtask ci verify --help",
        "cargo xtask ci verify",
    ] {
        repo.observe("PreToolUse", cmd, "turn", Value::Null);
        repo.observe("PostToolUse", cmd, "turn", json!({"exit_code":0}));
    }
    assert_eq!(repo.checkpoint(), json!({}));
    failed(repo.launcher().args(["run", "--", "unsupported"]));
    failed(
        repo.launcher()
            .args(["run", "--", "cargo", "test", "--help"]),
    );
    for cmd in [
        "cargo xtask skills",
        "cargo xtask ci wait 10",
        "cargo xtask ci verify tools",
        "cargo xtask ci verify hybrid",
        "cargo fmt --all -- --check",
        "cargo clippy",
        "python3 -IB -m unittest",
    ] {
        repo.observe("PreToolUse", cmd, cmd, Value::Null);
        assert!(
            repo.fire("Stop", json!({"turn_id":cmd}))
                .to_string()
                .contains("unknown")
        );
    }
    repo.observe(
        "PreToolUse",
        "pinch64 case run mismatch-control.json",
        "turn",
        Value::Null,
    );
    assert!(
        repo.fire("Stop", json!({}))
            .to_string()
            .contains("inspect expected mismatch")
    );
}

#[test]
fn runner_streams_output_and_records_overlapping_exits_by_id_without_attribution() {
    let repo = Clone::with_runner();
    let first = repo.hold(&repo.root, "one", 17, false);
    repo.single_run(0);
    let active = repo.checkpoint();
    assert!(runs(&active).values().any(|r| r["status"] == "running"));
    repo.resume(first, 17);
    let state = repo.checkpoint();
    let mut results = Vec::new();
    for (id, run) in runs(&state) {
        assert_eq!(id.len(), 32);
        assert_eq!(run["status"], "finished");
        assert!(run.get("turn").is_none() && run.get("wrapper").is_none());
        results.push(run["exit_code"].as_i64().unwrap());
    }
    results.sort();
    assert_eq!(results, [0, 17]);
    assert!(
        repo.fire("SessionStart", json!({}))
            .to_string()
            .contains("No turn attribution")
    );
}

#[test]
fn negative_or_failed_verification_is_advisory_and_never_continues_the_turn() {
    let repo = Clone::with_runner();
    let command = r#""$hooks" run --continue-once -- cargo test test_private"#;
    repo.observe("PreToolUse", command, "turn", Value::Null);
    let output = repo
        .runner(1)
        .args(["--continue-once", "--", "cargo", "test", "test_private"])
        .output()
        .unwrap();
    check_output(output, 1);
    repo.observe("PostToolUse", command, "turn", Value::Null);
    let stop = repo.fire("Stop", json!({}));
    assert!(stop.to_string().contains("failed") && stop.get("decision").is_none());
    for extra in [
        json!({"permission_mode":"plan"}),
        json!({"stop_hook_active":true}),
        json!({"turn_id":"another"}),
    ] {
        assert_eq!(repo.fire("Stop", extra), json!({}));
    }
}

#[test]
fn candidate_changes_during_or_after_execution_stay_stale_after_revert() {
    let repo = Clone::with_runner();
    let pending = repo.hold(&repo.root, "one", 0, false);
    repo.write("change", "new");
    repo.resume(pending, 0);
    assert_eq!(only_run(&repo.checkpoint())["status"], "stale");
    fs::remove_file(repo.root.join("change")).unwrap();
    assert_eq!(only_run(&repo.checkpoint())["status"], "stale");
    for event in ["PreCompact", "Stop", "SessionStart", "checkpoint"] {
        repo.manage(&["checkpoint", "--clear"]);
        repo.single_run(0);
        repo.observe("PreToolUse", DIRECT, "turn", Value::Null);
        repo.write("change", "new");
        if event == "checkpoint" {
            repo.checkpoint();
        } else {
            repo.fire(event, json!({}));
        }
        fs::remove_file(repo.root.join("change")).unwrap();
        assert_eq!(only_run(&repo.checkpoint())["status"], "stale", "{event}");
    }
}

#[test]
fn retention_never_evicts_in_flight_invocations() {
    let repo = Clone::with_runner();
    let pending = repo.hold(&repo.root, "one", 1, false);
    let path = repo.record();
    let mut state = read_json(&path);
    let key = runs(&state).keys().next().unwrap().clone();
    let mut completed = only_run(&state).clone();
    completed["status"] = json!("finished");
    completed["exit_code"] = json!(0);
    completed["ended"] = completed["started"].clone();
    for n in 0..48 {
        state["runs"][format!("{n:032x}")] = completed.clone();
    }
    write(&path, state.to_string());
    repo.single_run(0);
    let state = repo.checkpoint();
    assert_eq!(runs(&state).len(), 49);
    assert_eq!(state["runs"][&key]["status"], "running");
    assert_eq!(state["retired"], true);
    repo.resume(pending, 1);
    let state = repo.checkpoint();
    assert_eq!(runs(&state).len(), 48);
    assert_eq!(state["runs"][&key]["exit_code"], 1);
    assert!(
        repo.fire("SessionStart", json!({}))
            .to_string()
            .contains("failed")
    );
}

#[test]
fn cancellations_apply_to_all_worktrees_before_and_after_registration() {
    let repo = Clone::with_runner();
    let linked = repo.linked();
    for (origin, worker) in [(&repo.root, &linked), (&linked, &repo.root)] {
        for event in ["Interrupt", "SessionEnd"] {
            for delayed in [false, true] {
                let id = format!("{}-{event}-{delayed}", origin.display());
                let code = u8::from(event == "SessionEnd");
                repo.put(origin, &id, &json!({"next":"ORIGIN"}));
                repo.put(worker, &id, &json!({"next":"WORKER"}));
                let child = repo.hold(worker, &id, code, delayed);
                assert_eq!(
                    repo.fire_at(origin, event, json!({"session_id":id})),
                    json!({})
                );
                if delayed {
                    invoke(
                        repo.launcher().current_dir(origin).args([
                            "checkpoint",
                            "--session",
                            &id,
                            "--clear",
                        ]),
                        "",
                    );
                } else {
                    assert_eq!(only_run(&repo.show(worker, &id))["status"], "interrupted");
                }
                repo.resume(child, i32::from(code));
                let state = repo.show(worker, &id);
                let run = only_run(&state);
                assert_eq!(run["exit_code"], code);
                assert_eq!(state["cancelled"], event);
                if delayed {
                    assert_eq!(run["after_cancel"], event);
                } else {
                    assert_eq!(run["status"], "interrupted");
                }
                assert_eq!(state["notes"]["next"], "WORKER");
                assert_ne!(repo.show(origin, &id)["notes"]["next"], "WORKER");
                let resumed = repo.fire_at(
                    worker,
                    "SessionStart",
                    json!({"session_id":id,"source":"resume"}),
                );
                assert!(!resumed.to_string().contains("exit 0"));
            }
        }
    }
    repo.single_run(0);
    assert!(repo.checkpoint().get("cancelled").is_none());
}

#[test]
fn clear_does_not_hide_live_runs_or_another_interrupt() {
    let repo = Clone::with_runner();
    let linked = repo.linked();
    repo.fire_at(&linked, "Interrupt", json!({}));
    let pending = repo.hold(&repo.root, "one", 0, false);
    assert_eq!(only_run(&repo.checkpoint())["status"], "running");
    repo.manage(&["checkpoint", "--clear"]);
    repo.fire_at(&linked, "Interrupt", json!({}));
    repo.resume(pending, 0);
    let state = repo.checkpoint();
    assert_eq!(only_run(&state)["status"], "interrupted");
    assert_eq!(only_run(&state)["exit_code"], 0);
}

#[test]
fn malformed_cancellation_never_clears_an_active_barrier() {
    let repo = Clone::with_runner();
    repo.fire("Interrupt", json!({}));
    repo.single_run(0);
    repo.fire("PreCompact", json!({}));
    let path = repo.record();
    let mut state = read_json(&path);
    state.as_object_mut().unwrap().remove("cancelled");
    for value in [None, Some("invalid")] {
        if let Some(value) = value {
            state["cancelled"] = json!(value);
        }
        write(&path, state.to_string());
        assert!(
            repo.fire("SessionStart", json!({"source":"resume"}))
                .to_string()
                .contains("unavailable")
        );
        repo.refuse(&["checkpoint", "--show"]);
        assert_eq!(read_json(&path), state);
    }
}

#[test]
fn broken_origin_checkpoint_does_not_prevent_cancellation_elsewhere() {
    let repo = Clone::with_runner();
    let linked = repo.linked();
    repo.put(&linked, "one", &json!({"next":"task"}));
    let path = repo.record();
    write(&path, "{broken");
    assert!(
        repo.fire_at(&linked, "SessionEnd", json!({}))
            .to_string()
            .contains("checkpoint unavailable")
    );
    repo.single_run(0);
    assert_eq!(only_run(&repo.checkpoint())["after_cancel"], "SessionEnd");
    assert_eq!(fs::read_to_string(&path).unwrap(), "{broken");
}

#[test]
fn terminal_signal_forwarded_to_the_child_and_reported_as_interrupted() {
    let repo = Clone::with_runner();
    let child = repo.hold(&repo.root, "one", 0, false);
    kill_process(Pid::from_child(&child), Signal::TERM).unwrap();
    assert_eq!(child.wait_with_output().unwrap().status.code(), Some(143));
    let state = repo.checkpoint();
    assert_eq!(only_run(&state)["status"], "interrupted");
    assert_eq!(only_run(&state)["exit_code"], -15);
}

#[test]
fn stop_suggestions_follow_changed_and_untracked_paths_without_exposing_filenames() {
    let repo = Clone::installed();
    let source = "crates/pinch64-slint/ui/home.slint";
    let service = "crates/pinch64-player/src/lib.rs";
    let core = "crates/pinch64-core/src/lib.rs";
    let app = "android/app/build.gradle.kts";
    repo.write(service, "");
    repo.write(app, "");
    repo.write("README.md", "");
    repo.git(&["add", "."]);
    repo.git(&["commit", "-qm", "fixture"]);
    let advice = || {
        repo.fire(
            "PostToolUse",
            json!({"tool_name":"apply_patch","tool_input":{"command":"patch"}}),
        );
        repo.fire("Stop", json!({}))["systemMessage"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    repo.write("README.md", "Player guide");
    assert_eq!(advice(), "Check documentation links and whitespace.");
    repo.write(app, "// Updated");
    let message = advice();
    assert!(message.contains("cargo xtask android check") && !message.contains("documentation"));
    repo.git(&["checkout", "--", app]);
    repo.write(core, "");
    assert!(advice().contains("conformance"));
    fs::remove_file(repo.root.join(core)).unwrap();
    repo.write(source, "");
    let message = advice();
    assert!(
        message.contains("Slint controls") && !message.contains("standalone player service tests")
    );
    repo.git(&["add", "--", source]);
    repo.git(&["commit", "-qm", "Track the UI", "--", source]);
    repo.write(service, "// Updated");
    let message = advice();
    assert!(
        message.contains("standalone player service tests") && !message.contains("Slint controls")
    );
    repo.write(source, "// Updated");
    let message = advice();
    assert!(
        message.contains("standalone player service tests") && message.contains("Slint controls")
    );
    assert!(!message.contains("home.slint") && !message.contains("passed"));
    assert!(repo.checkpoint().get("runs").is_none());
}

#[test]
fn final_checkpoint_errors_never_mask_the_completed_command_exit() {
    let repo = Clone::with_runner();
    let child = repo.hold(&repo.root, "one", 19, false);
    let path = repo.record();
    write(&path, "{broken");
    write(repo.home.join("release"), "");
    let result = child.wait_with_output().unwrap();
    assert_eq!(result.status.code(), Some(19));
    assert!(
        String::from_utf8(result.stderr)
            .unwrap()
            .contains("checkpoint unavailable")
    );
    assert_eq!(fs::read_to_string(path).unwrap(), "{broken");
}
