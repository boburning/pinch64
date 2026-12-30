// SPDX-License-Identifier: GPL-3.0-or-later

use super::{passed, test};
use anyhow::Result;

fn check(selection: &[&str], filters: &[&str], cases: &[&str]) -> Result<()> {
    let mut cmd = test(selection);
    cmd.args(["--", "--format", "pretty", "--color", "never"])
        .args(filters);
    passed(cmd, cases)
}

pub fn slint() -> Result<()> {
    check(
        &[
            "-p",
            "pinch64-slint",
            "--features",
            "player",
            "--bin",
            "pinch64",
        ],
        &[],
        &[
            "surface_tests::desktop_controls_on_the_semantic_backend",
            "surface_tests::visibility_tests::compact_games_folder_reveals_each_action",
            "app::drop_site::ole::tests::move_only_never_opens_and_copy_is_the_only_success_reply",
            "app::drop_site::ole::tests::replacing_the_target_keeps_legacy_file_drops_off_across_style_changes",
            "open_with::windows::tests::windows_lists_it_and_keeps_the_default",
            "app::room::tests::closing_a_room_waits_for_a_save_or_confirmation",
        ],
    )
}

pub fn bench() -> Result<()> {
    // Only a dedicated Windows runner should take the real global mutex.
    // The ordinary tests use a distinct kernel object even on Windows.
    check(
        &[
            "--profile",
            "dev",
            "-p",
            "pinch64-bench",
            "--bin",
            "pinch64-bench",
            "--test",
            "player",
        ],
        &["--include-ignored", "windows::", "player::", "player_cli_"],
        &[
            "windows::desktop::tests::windows_clocks_follow_the_held_child_through_exit",
            "windows::desktop::tests::both_filetime_halves_count_for_kernel_and_user",
            "windows::lease::tests::two_processes_contend_and_an_abandoned_owner_is_recoverable",
            "windows::measurement::tests::only_two_actions_are_invoked_and_cpu_never_substitutes_for_qpc",
            "player_cli_holds_the_host_lease_and_forwards_arguments_and_status",
            "player_cli_accepts_historical_reports_and_keeps_failures_private",
        ],
    )
}

pub fn storage() -> Result<()> {
    check(
        &[
            "-p",
            "pinch64-core",
            "-p",
            "pinch64-host",
            "--features",
            "pinch64-core/native-rsp,pinch64-host/native-rsp",
            "--lib",
        ],
        &[],
        &[
            "storage::tests::a_reader_without_delete_sharing_holds_the_previous_save",
            "storage::tests::publication_reservation_preserves_existing_names_and_excludes_imports",
            "storage::tests::exit_during_first_publication",
        ],
    )
}

pub fn writers() -> Result<()> {
    let case = "cartridge::tests::overlapping_save_writers_preserve_the_first_publication";
    check(
        &["-p", "pinch64-desktop", "--bin", "pinch64-desktop"],
        &["--exact", case],
        &[case],
    )
}

pub fn link() -> Result<()> {
    let case = "a_contested_save_rechecks_the_winning_bytes_before_retrying";
    check(
        &["-p", "pinch64-desktop", "--test", "control"],
        &["--ignored", "--exact", case],
        &[case],
    )
}

pub fn service() -> Result<()> {
    check(
        &["-p", "pinch64-player", "--lib"],
        &[],
        &[
            "progress::tests::conflicts::desktop_first_publication_excludes_card_import_and_autosave",
            "progress::tests::conflicts::desktop_publication_keeps_a_reverted_profile_save_pending",
            "progress::tests::card_recovery::numbered_restore_keeps_its_slot_and_cold_loads_the_selected_raw_card",
        ],
    )
}
