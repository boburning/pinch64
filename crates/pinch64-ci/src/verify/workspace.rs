// SPDX-License-Identifier: GPL-3.0-or-later

use super::{passed, test};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::process::Stdio;

// The renderer and Slint have their own steps. The tooling runs in the
// unconditional repository job, also on PRs that skip the native suite.
const TOOLS: &[&str] = &[
    "pinch64-xtask",
    "pinch64-repo",
    "pinch64-fixtures",
    "pinch64-ci",
    "pinch64-hooks",
    "pinch64-project",
    "pinch64-package",
    "pinch64-windows",
    "pinch64-android-tools",
    "pinch64-artifacts",
    "pinch64-bench",
    "pinch64-catalog",
    "pinch64-catalog-check",
    "pinch64-conformance",
    "pinch64-control",
    "pinch64-program",
    "pinch64-route",
    "pinch64-site",
];

pub fn tools() -> Result<()> {
    // Compile shared dependencies once. Keep expensive native packages and
    // optional platform tests out of this always-on job.
    let mut command = test(&["--profile", "dev"]);
    for name in TOOLS {
        command.args(["-p", name]);
    }
    // Keep the trial controls mandatory when the native suite is skipped.
    passed(
        command,
        &[
            "rounding_cannot_admit_a_near_miss",
            "one_workload_with_fresh_code_and_no_inherited_options",
            "require_recorded_timing_and_untimed_replay_of_the_same_log",
            "faulty_controls_never_change_the_verdict",
        ],
    )
}

fn workspace() -> Vec<&'static str> {
    let mut selection = vec![
        "--workspace",
        "--exclude",
        "pinch64-rdp",
        "--exclude",
        "pinch64-slint",
    ];
    for name in TOOLS {
        selection.extend(["--exclude", name]);
    }
    selection
}

const PLAYER: &[&str] = &["-p", "pinch64-player", "--lib"];

fn artifact(stdout: &[u8]) -> Result<Option<String>> {
    let mut found = None;
    for result in serde_json::Deserializer::from_slice(stdout).into_iter::<Value>() {
        let record = result?;
        if record["reason"] == "compiler-artifact"
            && record["profile"]["test"] == true
            && record["target"]["name"] == "pinch64_player"
            && record["target"]["kind"] == serde_json::json!(["lib"])
        {
            ensure!(found.is_none(), "Multiple player library test executables");
            let name = record["executable"]
                .as_str()
                .filter(|s| !s.is_empty())
                .context("No player test executable")?;
            found = Some((record["fresh"] == true).then(|| name.to_owned()));
        }
    }
    found.context("Missing player library test artifact")
}

fn executable(selection: &[&str]) -> Result<Option<String>> {
    let output = test(selection)
        .args(["--no-run", "--message-format=json-render-diagnostics"])
        .stderr(Stdio::inherit())
        .output()?;
    ensure!(
        output.status.success(),
        "Cargo could not resolve the player tests"
    );
    artifact(&output.stdout)
}

pub fn run() -> Result<()> {
    let selection = workspace();
    super::run(test(&selection).env("PINCH64_PARALLEL_ROOM_TESTS", "1"))?;
    // Only Cargo can tell whether the combined and standalone feature sets
    // produced the same executable without either probe rebuilding it.
    let combined = executable(&selection)?;
    let standalone = executable(PLAYER)?;
    match (combined, standalone) {
        (Some(a), Some(b)) if a == b => {
            println!("Workspace ran the standalone player tests at {a}")
        }
        _ => super::run(&mut test(PLAYER))?,
    }
    let mut accurate = test(PLAYER);
    accurate
        .env("PINCH64_ENGINE", "accurate")
        .args(["--", "player::progress_tests"]);
    passed(accurate, &[])?;
    // A room on the engine that only a developer can choose for it.
    let mut fast_room = test(PLAYER);
    fast_room.env("PINCH64_ENGINE", "fast").args([
        "--",
        "a_room_runs_on_the_exact_engine",
        "each_player_draws_the_game",
    ]);
    passed(
        fast_room,
        &[
            "player::room::tests::a_room_runs_on_the_exact_engine_unless_a_developer_forces_the_other",
            "player::room_tests::each_player_draws_the_game_with_its_own_settings",
        ],
    )?;
    super::run(&mut test(&["-p", "pinch64-slint"]))
}

#[cfg(test)]
#[test]
fn an_ambiguous_artifact_cannot_skip_the_player_suite() {
    let record = r#"{"reason":"compiler-artifact","executable":"player tests","target":{"name":"pinch64_player","kind":["lib"]},"profile":{"test":true},"fresh":true}"#;
    assert_eq!(
        artifact(record.as_bytes()).unwrap().as_deref(),
        Some("player tests")
    );
    assert_eq!(
        artifact(
            record
                .replace("\"fresh\":true", "\"fresh\":false")
                .as_bytes()
        )
        .unwrap(),
        None
    );
    assert!(artifact(record.replace("lib", "bin").as_bytes()).is_err());
    assert!(artifact(record.replace("\"player tests\"", "null").as_bytes()).is_err());
    assert!(artifact(format!("{record}\n{record}").as_bytes()).is_err());
    assert!(artifact(format!("{record}\ntruncated").as_bytes()).is_err());
}
