// SPDX-License-Identifier: GPL-3.0-or-later

use super::{passed, test};
use anyhow::Result;

const SLINT: &[&str] = &[
    "-p",
    "pinch64-slint",
    "--features",
    "player",
    "--bin",
    "pinch64",
    "--",
    "--format",
    "pretty",
    "--color",
    "never",
];

pub fn player() -> Result<()> {
    passed(
        test(SLINT),
        &[
            "surface_tests::desktop_controls_on_the_semantic_backend",
            "dbus_tests::desktop_replies_keep_their_serial_across_extension_fields",
            "dbus_tests::registration::a_screen_reader_gets_answers_while_the_player_registers",
            "dbus_tests::reserved_and_mistyped_fields_still_fail_validation",
        ],
    )
}

pub fn x11() -> Result<()> {
    let cases = [
        "app::drop_site::x11::tests::replacing_a_submitted_drop_finishes_only_its_source",
        "awake::linux::tests::wakes_the_x_screen_and_can_hold_it_during_play",
    ];
    let mut cmd = test(SLINT);
    cmd.env_remove("WAYLAND_DISPLAY")
        .env_remove("WAYLAND_SOCKET")
        .env("PINCH64_TEST_XVFB", "1")
        .args(["--ignored", "--exact", "--test-threads=1"])
        .args(cases);
    passed(cmd, &cases)
}
