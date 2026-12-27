// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::app::{Desktop, menu, progress::Page};
use crate::startup::Startup;
use crate::{Intent, ReportAction, ReportStep};
use i_slint_backend_testing::ElementHandle;
use pinch64_player::{MenuCommand, Pending, Phase, Problem, WriteStatus};

#[test]
fn save_details_distinguish_the_clock_from_blocking_progress() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    let profile = tempfile::tempdir().unwrap();
    let state = Desktop::connect(
        &ui,
        Startup {
            profile: profile.path().to_owned(),
            game: None,
            brand: None,
            portable: false,
            exit_after_game: false,
            fullscreen: false,
            add_on: None,
        },
    )
    .unwrap();
    // Project explicit worker observations without a running game.
    ui.on_observe(|_| {});
    ui.window().set_size(slint::LogicalSize::new(420., 400.));
    ui.show().unwrap();
    let visible = |label| {
        ElementHandle::find_by_accessible_label(&ui, label)
            .next()
            .is_some()
    };
    {
        let mut app = state.borrow_mut();
        // A failed read of the dedicated card owner holds the session
        // open without establishing that any progress bytes changed.
        app.view.phase = Phase::Playing;
        app.view.save_blocked = true;
        app.view.conflicts = 1 << 7;
        app.project(&ui);
        assert!(visible("Saving needs attention. Pause for recovery steps."));
        assert!(!visible(
            "Progress changed outside Pinch64. Pause for recovery steps."
        ));
        app.view.phase = Phase::Paused;
        app.project(&ui);
        assert!(ui.get_screen().status.contains("Couldn’t save progress"));
        assert!(visible("Retry save and end"));
        app.view.save_blocked = false;

        app.view.phase = Phase::Playing;
        app.view.conflicts = 1 << 5;
        app.view.save_digest = [0xad; 32];
        app.view.audio_unavailable = true;
        app.project(&ui);
        assert!(!ui.get_screen().conflict);
        assert!(visible("No sound. Check your system’s playback device."));
        app.view.phase = Phase::Paused;
        app.project(&ui);
        let silent =
            "No sound. Check your system’s playback device. Sound starts by itself once one works.";
        assert!(visible(silent));
        app.view.audio_unavailable = false;
        app.project(&ui);
        assert!(!visible(silent));
        app.view.phase = Phase::Playing;
        app.project(&ui);
        assert!(!visible("No sound. Check your system’s playback device."));
        app.view.phase = Phase::Paused;
        app.project(&ui);
        assert!(visible("Paused · Check clock"));
        assert!(visible("Cartridge clock problem…"));
        assert_eq!(ui.get_progress().focus, Intent::SaveDetails);
        assert!(visible("End game"));
        assert!(!visible("Retry save and end"));

        app.progress.page = Page::SaveDetails;
        app.project(&ui);
        let note = ui.get_progress().details;
        assert!(note.contains("won’t prevent you"));
        assert!(note.contains("The file changed outside Pinch64"));
        assert!(note.contains("Copies of saves don’t include the clock"));
        assert!(note.contains(&format!("{}.rtc", "ad".repeat(32))));
        assert!(!visible("Resume"));
        assert!(!visible("End game"));
    }
    for stale in [
        Intent::Resume,
        Intent::EndGame,
        Intent::Progress,
        Intent::StateSlot,
        Intent::Capture,
    ] {
        ui.invoke_request(stale);
        assert_eq!(state.borrow().progress.page, Page::SaveDetails);
    }
    ui.invoke_report_action(ReportAction::Show, "".into());
    assert_eq!(ui.get_report().step, ReportStep::Closed);
    {
        let mut app = state.borrow_mut();
        app.view.save_blocked = true;
        app.view.problem = Problem::WriteSave;
        app.view.writes.full = 1;
        app.project(&ui);
        // The clock conflict cannot change a full disk into a save conflict.
        assert!(!ui.get_screen().conflict);
        assert!(ui.get_screen().status.contains("Couldn’t save progress"));
        let note = ui.get_progress().details;
        assert!(note.contains("Not enough space"));
        assert!(note.contains("Cartridge clock"));
        assert!(!note.contains("won’t prevent you"));
        assert!(!note.contains("Copy saves and end"));

        app.view.installed_paks[0] = pinch64_player::PakChoice::Controller;
        app.view.cards[0] = 4;
        app.view.conflicts |= (1 << 4) | (1 << 7);
        app.view.writes.unconfirmed = 1 << 6;
        app.view.writes.other = 1 << 2;
        app.project(&ui);
        assert!(ui.get_screen().conflict);
        let message = ui.get_progress().details;
        let lines: Vec<_> = message.lines().collect();
        let expected = [
            (
                "Cartridge save",
                "Not enough space",
                "saves",
                format!("{}.sav", "ad".repeat(32)),
            ),
            ("Card 2", "Save failed", "paks", "controller-2.mpk".into()),
            (
                "Card 4",
                "The file changed",
                "paks",
                "controller-4.mpk".into(),
            ),
            (
                "Cartridge clock",
                "The file changed",
                "saves",
                format!("{}.rtc", "ad".repeat(32)),
            ),
            (
                "This game’s card",
                "The file was replaced",
                "paks",
                format!("{}.mpk", "ad".repeat(32)),
            ),
            (
                "This game’s card owner file",
                "Pinch64 couldn’t verify the owner file",
                "paks",
                format!("{}.owner", "ad".repeat(32)),
            ),
        ];
        for (name, reason, folder, file) in expected {
            let index = lines.iter().position(|&s| s == name).unwrap();
            assert!(lines[index + 1].starts_with(reason));
            assert_eq!(
                lines[index + 2],
                profile.path().join(folder).join(file).to_str().unwrap()
            );
        }
        assert!(!message.contains("controller-1"));
        assert!(message.contains("Copy saves and end"));
        assert!(app.progress.copy_key(&app.view).is_empty());
    }

    let commands = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = commands.clone();
    ui.on_request(move |intent| seen.borrow_mut().push(intent));
    let text = ElementHandle::find_by_accessible_label(&ui, ui.get_progress().details.as_str())
        .next()
        .unwrap();
    let top = text.absolute_position().y;
    menu::navigate(
        &ui,
        Phase::Paused,
        Pending::None,
        vec![MenuCommand::ScrollDown],
    );
    assert!(text.absolute_position().y < top);
    assert!(commands.borrow().is_empty());
    menu::navigate(
        &ui,
        Phase::Paused,
        Pending::None,
        vec![MenuCommand::Activate, MenuCommand::Activate],
    );
    assert_eq!(commands.take(), [Intent::Back]);
    {
        let mut app = state.borrow_mut();
        app.view.conflicts = 0;
        app.view.writes = WriteStatus::default();
        app.view.problem = Problem::None;
        app.view.save_blocked = false;
        app.project(&ui);
        assert_eq!(ui.get_progress().details, "No current save problem.");
        // Let the scroll view lay out the shorter message after reading down.
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(350));
        let item = |label| {
            ElementHandle::find_by_accessible_label(&ui, label)
                .next()
                .unwrap()
        };
        let title = item("Save details");
        let cleared = item("No current save problem.");
        let back = item("Back");
        assert!(cleared.absolute_position().y >= title.absolute_position().y + title.size().height);
        assert!(
            cleared.absolute_position().y + cleared.size().height <= back.absolute_position().y
        );
        assert!(app.progress.back());
        app.project(&ui);
        assert!(!visible("Review save problem…"));
        assert!(ui.get_progress().details.is_empty());
        assert_eq!(ui.get_progress().focus, Intent::Progress);
    }
    ui.hide().unwrap();
    Desktop::finish(state).unwrap();
}

#[test]
fn save_details_translate_advice_and_keep_the_path() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    let profile = tempfile::tempdir().unwrap();
    let state = Desktop::connect(
        &ui,
        Startup {
            profile: profile.path().to_owned(),
            game: None,
            brand: None,
            portable: false,
            exit_after_game: false,
            fullscreen: false,
            add_on: None,
        },
    )
    .unwrap();
    {
        let mut app = state.borrow_mut();
        app.view.phase = Phase::Paused;
        app.view.save_digest = [0xfe; 32];
        app.view.writes.other = 1 << 5;
        let file = profile
            .path()
            .join("saves")
            .join(format!("{}.rtc", "fe".repeat(32)));
        for mode in ["long", "rtl"] {
            crate::pseudolocale(&ui, mode).unwrap();
            let text = ui.global::<crate::PlayerMessages>();
            for explanation in [
                text.get_action_unavailable(),
                text.get_could_not_end(),
                text.get_still_open(),
                text.get_invalid_picture(),
            ] {
                assert!(explanation.contains('⟦'));
            }
            let message = details(&ui, profile.path(), &app.view);
            let lines: Vec<_> = message.lines().filter(|s| !s.is_empty()).collect();
            assert_eq!(lines.len(), 5);
            assert_eq!(lines[3], recovery::display(&file).as_str());
            for line in [lines[0], lines[1], lines[2], lines[4]] {
                assert!(line.contains('⟦'));
            }
        }
        slint::select_bundled_translation("").unwrap();
    }
    Desktop::finish(state).unwrap();
}
