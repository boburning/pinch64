// SPDX-License-Identifier: GPL-3.0-or-later

use super::{passed, test};
use anyhow::Result;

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

// The player's own graph. The host tests run here with the dependencies that
// the player ships. Rooms and libretro change no feature of that graph.
const PLAYER: &[&str] = &[
    "pinch64-player",
    "pinch64-host",
    "pinch64-room",
    "pinch64-libretro",
];

// What only the crates in `PLAYER` select in the host and, through it, the core.
// Without it, the core would lose tests and the adapters would run another
// combination.
const SHARED: &str = "pinch64-host/rdp";

fn without_own_job(excluded: &[&'static str]) -> Vec<&'static str> {
    let mut selection = vec!["--workspace"];
    for name in ["pinch64-rdp", "pinch64-slint"]
        .iter()
        .chain(TOOLS)
        .chain(excluded)
    {
        selection.extend(["--exclude", *name]);
    }
    selection
}

fn player_selection() -> Vec<&'static str> {
    PLAYER.iter().flat_map(|name| ["-p", *name]).collect()
}

/// Every crate without a job of its own.
pub fn run() -> Result<()> {
    let mut command = test(&without_own_job(PLAYER));
    command.args(["--features", SHARED]);
    super::run(&mut command)?;
    super::run(&mut test(&["-p", "pinch64-slint"]))
}

/// The player service, host, rooms and libretro.
pub fn player() -> Result<()> {
    super::run(test(&player_selection()).env("PINCH64_PARALLEL_ROOM_TESTS", "1"))?;
    // The same features reuse the player's executable.
    let library = |filters: &[&str]| {
        let mut cmd = test(&["-p", "pinch64-player", "--lib", "--"]);
        cmd.args(filters);
        cmd
    };
    let mut accurate = library(&["player::progress_tests"]);
    accurate.env("PINCH64_ENGINE", "accurate");
    passed(accurate, &[])?;
    // A room on the engine that only a developer can choose for it.
    let mut fast_room = library(&[
        "a_room_runs_on_the_exact_engine",
        "each_player_draws_the_game",
    ]);
    fast_room.env("PINCH64_ENGINE", "fast");
    passed(
        fast_room,
        &[
            "player::room::tests::a_room_runs_on_the_exact_engine_unless_a_developer_forces_the_other",
            "player::room_tests::each_player_draws_the_game_with_its_own_settings",
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::BTreeMap, process::Command};

    /// The features of every package in a selection, from Cargo's resolver.
    fn features(selection: &[&str]) -> BTreeMap<String, String> {
        let output = Command::new(env!("CARGO"))
            .args(["tree", "--locked", "--target", "x86_64-unknown-linux-gnu"])
            .args(["--edges", "normal,build,dev", "--prefix", "none"])
            .args(["--no-dedupe", "--format", "{p}|{f}"])
            .args(selection)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let mut packages = BTreeMap::<String, String>::new();
        // Cargo can build one package twice, for the target and for build scripts.
        let mut lines: Vec<_> = str::from_utf8(&output.stdout)
            .unwrap()
            .lines()
            .filter(|line| !line.is_empty())
            .collect();
        lines.sort_unstable();
        lines.dedup();
        for line in lines {
            let (package, features) = line.split_once('|').unwrap();
            let all = packages.entry(package.to_owned()).or_default();
            all.push_str(features);
            all.push(';');
        }
        packages
    }

    fn own(packages: &BTreeMap<String, String>) -> BTreeMap<&str, &str> {
        packages
            .iter()
            .filter(|(name, _)| name.starts_with("pinch64-"))
            .map(|(name, features)| (name.as_str(), features.as_str()))
            .collect()
    }

    #[test]
    fn separate_test_jobs_keep_the_features_of_the_whole_workspace() {
        let whole = features(&without_own_job(&[]));
        let mut rest = without_own_job(PLAYER);
        rest.extend(["--features", SHARED]);
        let (rest, player) = (features(&rest), features(&player_selection()));
        let whole = own(&whole);
        for (name, features) in own(&rest).into_iter().chain(own(&player)) {
            assert_eq!(whole.get(name), Some(&features), "{name}");
        }
    }

    #[test]
    fn the_player_job_tests_what_a_standalone_player_builds() {
        let together = features(&player_selection());
        for (name, features) in features(&["-p", "pinch64-player"]) {
            assert_eq!(together.get(&name), Some(&features), "{name}");
        }
    }
}
