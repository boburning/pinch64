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

/// Every crate without a job of its own. The features are those that the player
/// and libretro select in the core and host. Without them, those crates would
/// lose tests or run another combination.
pub fn run() -> Result<()> {
    let mut selection = vec![
        "--workspace",
        "--features",
        "pinch64-host/rdp,pinch64-host/archive-content,\
         pinch64-core/native-rsp,pinch64-core/rdp-output-window",
    ];
    for name in [
        "pinch64-rdp",
        "pinch64-slint",
        "pinch64-player",
        "pinch64-room",
        "pinch64-libretro",
    ]
    .iter()
    .chain(TOOLS)
    {
        selection.extend(["--exclude", name]);
    }
    super::run(&mut test(&selection))?;
    super::run(&mut test(&["-p", "pinch64-slint"]))
}

/// The player service, rooms and libretro. The last two change no feature of the
/// player's own graph, so its tests run as a standalone player builds.
pub fn player() -> Result<()> {
    const PLAYER: &[&str] = &[
        "-p",
        "pinch64-player",
        "-p",
        "pinch64-room",
        "-p",
        "pinch64-libretro",
    ];
    super::run(test(PLAYER).env("PINCH64_PARALLEL_ROOM_TESTS", "1"))?;
    // The same selection reuses the executables. Name the player's library so
    // that filters cannot match elsewhere.
    let library = |filters: &[&str]| {
        let mut cmd = test(PLAYER);
        cmd.args(["--lib", "--"]).args(filters);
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
