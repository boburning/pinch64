// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use slint::Model;

#[test]
fn saving_disables_old_commands_and_handles_hotplug_before_completion() {
    let profile = std::env::temp_dir().join(format!("pinch64-pad-save-{}", std::process::id()));
    assert!(!profile.exists());
    let (mut player, settings) = Player::connect(&profile, || {}).unwrap();
    let mut view = player.observe(false);
    view.phase = Phase::Paused;
    let mut editor = Editor::new(&settings);
    assert!(editor.open(&view));
    let seats = editor.observe(&mut player, &view, true).unwrap();
    editor.request(
        &mut player,
        &view,
        &profile,
        command(&seats, Action::Edit, 2),
    );
    let controls = editor.observe(&mut player, &view, true).unwrap();
    let old = command(&controls, Action::DeadZone, 2);
    editor.dirty = true;
    editor.submitted(true, Status::RangeSaved);
    view.revision.request += 1;
    view.pending = Pending::SavingSettings;
    let saving = editor.observe(&mut player, &view, false).unwrap();
    assert!(saving.key.is_empty());
    assert_eq!(saving.status, Status::Saving);
    editor.request(&mut player, &view, &profile, old.clone());
    assert!(editor.showing());
    assert!(editor.observe(&mut player, &view, true).is_none());
    view.gamepad_revision += 1;
    view.pending = Pending::None;
    view.edit_result = Some(EditResult::Unsynced);
    let updated = editor.observe(&mut player, &view, true).unwrap();
    assert_eq!(updated.page, Page::Assignments);
    assert_eq!(updated.status, Status::Unconfirmed);
    assert_ne!(old.key, updated.key);
    assert!(!editor.accepts(Observed::read(&view).unwrap(), &old));

    // A passive refresh or delayed click must not erase the warning.
    view.edit_result = None;
    view.gamepad_revision += 1;
    let refreshed = editor.observe(&mut player, &view, true).unwrap();
    assert_eq!(refreshed.status, Status::Unconfirmed);
    editor.request(&mut player, &view, &profile, old);
    assert!(editor.observe(&mut player, &view, false).is_none());

    // The worker wake can arrive just before the next SDL poll.
    editor.request(
        &mut player,
        &view,
        &profile,
        command(&refreshed, Action::Edit, 2),
    );
    let controls = editor.observe(&mut player, &view, false).unwrap();
    assert_eq!(controls.status, Status::Idle);
    editor.submitted(true, Status::RangeSaved);
    view.revision.request += 1;
    view.edit_result = Some(EditResult::Failed);
    let failed = editor.observe(&mut player, &view, false).unwrap();
    assert_eq!(failed.status, Status::Unchanged);
    assert_eq!(failed.page, Page::Controls);
    view.edit_result = None;
    view.gamepad_revision += 1;
    let polled = editor.observe(&mut player, &view, true).unwrap();
    assert_eq!(polled.page, Page::Assignments);
    assert_eq!(polled.status, Status::Unchanged);
    player.finish().unwrap();
    assert!(!profile.exists());
}

#[test]
fn identical_names_never_choose_a_device_or_consume_a_reservation() {
    let mut seats = std::array::from_fn(|i| GamepadDevice {
        connected: i < 2,
        name: if i < 2 {
            "Identical".into()
        } else {
            SharedString::default()
        },
        missing: i == 2,
        empty: i == 3,
        ..GamepadDevice::default()
    });
    assert_eq!(assignment(&seats, 0, None, None), Some(Action::Select));
    assert_eq!(assignment(&seats, 1, Some(0), None), Some(Action::Swap));
    assert_eq!(assignment(&seats, 0, Some(0), None), Some(Action::Deselect));
    assert_eq!(assignment(&seats, 2, None, None), Some(Action::Reconnect));
    assert_eq!(
        assignment(&seats, 2, None, Some(2)),
        Some(Action::CancelReconnect)
    );
    assert_eq!(assignment(&seats, 2, Some(0), None), Some(Action::Replace));
    assert_eq!(assignment(&seats, 3, Some(1), None), None);

    // An occupied Empty port can swap, but cannot accept a new assignment.
    seats[3].connected = true;
    assert_eq!(assignment(&seats, 3, Some(0), None), Some(Action::Swap));
    seats[3].connected = false;
    seats[2].missing = false;
    assert_eq!(assignment(&seats, 2, Some(0), None), Some(Action::Move));
    seats[1].connected = false;
    seats[1].empty = true;
    seats[2].empty = true;
    assert_eq!(assignment(&seats, 0, None, None), None);
}

#[test]
fn home_offers_to_move_a_connected_gamepad() {
    let devices = std::array::from_fn(|i| GamepadDevice {
        connected: i == 1,
        empty: i == 3,
        ..GamepadDevice::default()
    });
    assert_eq!(
        home_rows(&devices, None),
        [(Action::Edit, 0), (Action::Edit, 1), (Action::Select, 1)]
    );
    // Game setup empties controller 4.
    assert_eq!(
        home_rows(&devices, Some(1)),
        [
            (Action::Edit, 0),
            (Action::Move, 0),
            (Action::Edit, 1),
            (Action::Deselect, 1),
            (Action::Move, 2),
        ]
    );
}

#[test]
fn stick_cycles_preserve_the_other_limit_and_report_only_confirmed_saves() {
    let mut pair = [12, 127];
    for expected in [[24, 127], [0, 127], [12, 127]] {
        pair = limits(Action::DeadZone, pair).unwrap();
        assert_eq!(pair, expected);
    }
    pair = [24, 127];
    for expected in [[24, 111], [24, 95], [24, 127]] {
        pair = limits(Action::FullTravel, pair).unwrap();
        assert_eq!(pair, expected);
    }
    assert_eq!(limits(Action::ResetStick, [0, 95]), Some([12, 127]));
    assert_eq!(limits(Action::DeadZone, [13, 127]), None);
    assert_eq!(limits(Action::FullTravel, [0, 96]), None);
    for saved in [
        Status::Bound,
        Status::Restored,
        Status::RangeSaved,
        Status::ShortcutSaved,
    ] {
        assert_eq!(edit_status(EditResult::Saved, saved), saved);
        assert_eq!(edit_status(EditResult::Invalid, saved), Status::Unavailable);
        assert_eq!(edit_status(EditResult::Failed, saved), Status::Unchanged);
        assert_eq!(
            edit_status(EditResult::Unsynced, saved),
            Status::Unconfirmed
        );
    }
}

fn command(ui: &GamepadView, action: Action, index: i32) -> GamepadCommand {
    ui.commands
        .iter()
        .find(|c| c.action == action && c.index == index)
        .unwrap()
}

#[test]
fn home_edits_the_live_disconnect_preference_and_rejects_replay() {
    let profile = std::env::temp_dir().join(format!("pinch64-pad-home-{}", std::process::id()));
    assert!(!profile.exists());
    let (mut player, settings) = Player::connect(&profile, || {}).unwrap();
    let mut editor = Editor::new(&settings);
    let mut view = player.observe(false);
    assert!(editor.observe(&mut player, &view, true).is_none());
    assert!(editor.open(&view));
    let ui = editor.observe(&mut player, &view, true).unwrap();
    assert_eq!(ui.page, Page::Home);
    assert_eq!(ui.commands.row_count(), 2);
    assert!(!ui.pause_on_disconnect);
    assert_eq!(ui.devices.row_count(), PORTS);
    // A tilted stick shows its controller. A hotplug forgets it, because the
    // port can have another gamepad now, and redraws the page.
    view.moving_gamepad_sticks = 0b0010;
    let tilted = editor.observe(&mut player, &view, true).unwrap();
    assert_eq!((tilted.moved_count, &*tilted.moved_ports), (1, "2"));
    view.moving_gamepad_sticks = 0;
    view.gamepad_revision += 1;
    let ui = editor.observe(&mut player, &view, true).unwrap();
    assert_eq!((ui.page, ui.moved_count), (Page::Home, 0));
    assert_ne!(ui.key, tilted.key);
    view = player.observe(false);
    let ui = editor.observe(&mut player, &view, true).unwrap();
    let toggle = command(&ui, Action::TogglePause, 0);
    editor.request(&mut player, &view, &profile, toggle.clone());
    view = player.observe(false);
    assert!(
        editor
            .observe(&mut player, &view, true)
            .unwrap()
            .pause_on_disconnect
    );
    editor.close(&mut player);
    assert!(!editor.observe(&mut player, &view, true).unwrap().showing);
    assert!(editor.open(&view));
    let reopened = editor.observe(&mut player, &view, true).unwrap();
    assert_ne!(toggle.key, reopened.key);
    editor.request(&mut player, &view, &profile, toggle);
    assert!(player.observe(false).pause_on_disconnect);
    assert_eq!(
        editor.observe(&mut player, &view, true).unwrap().status,
        Status::Unavailable
    );
    player.finish().unwrap();
    assert!(!profile.exists());
}

#[test]
fn an_unusable_controller_is_named_without_disturbing_other_pages() {
    let profile = std::env::temp_dir().join(format!("pinch64-pad-unknown-{}", std::process::id()));
    assert!(!profile.exists());
    let (mut player, settings) = Player::connect(&profile, || {}).unwrap();
    let names = |view: &GamepadView| view.unknown.iter().collect::<Vec<_>>();
    for phase in [Phase::Home, Phase::Paused] {
        let mut editor = Editor::new(&settings);
        let mut view = player.observe(false);
        view.phase = phase;
        assert!(editor.open(&view));
        let first = editor.observe(&mut player, &view, true).unwrap();
        assert_eq!(names(&first), Vec::<SharedString>::new());
        view.unknown_controllers = ["Plain adapter".to_owned(), String::new()].into();
        let named = editor.observe(&mut player, &view, true).unwrap();
        assert_eq!(names(&named), ["Plain adapter", ""]);
        assert_eq!((named.page, named.status), (first.page, Status::Idle));
        assert!(editor.observe(&mut player, &view, true).is_none());
        if phase == Phase::Paused {
            // Controls stay open as they are, and the list is right on return.
            let edit = command(&named, Action::Edit, 2);
            editor.request(&mut player, &view, &profile, edit);
            let controls = editor.observe(&mut player, &view, true).unwrap();
            assert_eq!(controls.page, Page::Controls);
            view.unknown_controllers = Default::default();
            assert!(editor.observe(&mut player, &view, true).is_none());
            let back = GamepadCommand {
                action: Action::Back,
                index: 0,
                key: controls.key.clone(),
            };
            editor.request(&mut player, &view, &profile, back);
            let seats = editor.observe(&mut player, &view, true).unwrap();
            assert_eq!(seats.page, Page::Assignments);
            assert_eq!(names(&seats), Vec::<SharedString>::new());
        }
    }
    player.finish().unwrap();
    assert!(!profile.exists());
}

/// Another save that nobody collects, so the service refuses the next one.
fn occupy(player: &mut Player, profile: &Path) {
    assert!(player.change_speed(profile, player.speed()));
}

#[test]
fn home_edits_the_buttons_for_every_game() {
    let profile =
        std::env::temp_dir().join(format!("pinch64-pad-home-edit-{}", std::process::id()));
    assert!(!profile.exists());
    let (mut player, settings) = Player::connect(&profile, || {}).unwrap();
    let mut editor = Editor::new(&settings);
    let mut view = player.observe(false);
    assert!(editor.open(&view));
    let home = editor.observe(&mut player, &view, true).unwrap();
    assert!(home.home);
    // Without a gamepad, only controller 1 has something to edit.
    let edits = home
        .commands
        .iter()
        .filter(|cmd| cmd.action == Action::Edit);
    assert_eq!(edits.map(|cmd| cmd.index).collect::<Vec<_>>(), [0]);
    let edit = command(&home, Action::Edit, 0);
    editor.request(&mut player, &view, &profile, edit);
    let first = editor.observe(&mut player, &view, true).unwrap();
    let focused = first.commands.row_data(first.focus_row as usize).unwrap();
    assert_eq!(
        (first.page, focused.action),
        (Page::Controls, Action::DeadZone)
    );
    editor.port = 1;
    editor.view.page = Page::Controls;
    editor.dirty = true;
    let controls = editor.observe(&mut player, &view, true).unwrap();
    let offers = |page: &GamepadView, action| page.commands.iter().any(|cmd| cmd.action == action);
    for action in [
        Action::Choose,
        Action::DeadZone,
        Action::OpenToggles,
        Action::AskReset,
    ] {
        assert!(offers(&controls, action));
    }
    // Choices for one game, or that end with it, need a game.
    for action in [
        Action::ButtonScope,
        Action::CaptureCenter,
        Action::BeginTravel,
    ] {
        assert!(!offers(&controls, action));
    }
    let choose = command(&controls, Action::Choose, 0);
    editor.request(&mut player, &view, &profile, choose);
    let sources = editor.observe(&mut player, &view, true).unwrap();
    let bind = command(&sources, Action::Bind, 1);
    editor.request(&mut player, &view, &profile, bind);
    assert_eq!(editor.view.status, Status::Saving);
    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while view.edit_result.is_none() {
        assert!(std::time::Instant::now() < end);
        view = player.observe(false);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let bound = editor.observe(&mut player, &view, true).unwrap();
    assert_eq!((bound.page, bound.status), (Page::Controls, Status::Bound));
    assert_eq!(player.pad_source(1, 0), Some(1));

    // Unplugging a gamepad leads back to Home's list.
    view.edit_result = None;
    view.gamepad_revision += 1;
    let list = editor.observe(&mut player, &view, true).unwrap();
    assert_eq!((list.page, list.status), (Page::Home, Status::Changed));
    // So does one that goes while another is chosen, and a move's result
    // doesn't outlast the next change.
    for (selected, before, after) in [
        (Some(0), Status::Idle, Status::Changed),
        (None, Status::Moved, Status::Idle),
        (None, Status::SetUp, Status::SetUp),
    ] {
        editor.selected = selected;
        editor.view.status = before;
        view.gamepad_revision += 1;
        let list = editor.observe(&mut player, &view, true).unwrap();
        assert_eq!((list.status, list.selected), (after, -1));
    }
    // A save that ends after that says nothing, but a setup's result shows.
    for (saved, status) in [
        (Status::Bound, Status::Changed),
        (Status::SetUp, Status::SetUp),
    ] {
        editor.view.status = Status::Changed;
        editor.saving = Some(saved);
        view.edit_result = Some(EditResult::Saved);
        let list = editor.observe(&mut player, &view, true).unwrap();
        assert_eq!(
            (list.page, list.status, list.showing),
            (Page::Home, status, true)
        );
    }
    view.edit_result = None;
    editor.view.page = Page::Controls;
    editor.back(&mut player);
    assert_eq!(editor.view.page, Page::Home);
    player.finish().unwrap();
    let (player, _) = Player::connect(&profile, || {}).unwrap();
    assert_eq!(player.pad_source(1, 0), Some(1), "kept for the next start");
    player.finish().unwrap();
    std::fs::remove_dir_all(profile).unwrap();
}

#[test]
fn an_unusable_controller_can_be_set_up_on_home_only() {
    let profile = std::env::temp_dir().join(format!("pinch64-pad-set-up-{}", std::process::id()));
    assert!(!profile.exists());
    let (mut player, mut settings) = Player::connect(&profile, || {}).unwrap();
    let rows = |view: &GamepadView| {
        view.commands
            .iter()
            .filter(|command| command.action == Action::SetUp)
            .map(|command| command.index)
            .collect::<Vec<_>>()
    };
    let mut view = player.observe(false);
    view.unknown_controllers = ["Plain adapter".to_owned(), String::new()].into();
    for (phase, usable, expected) in [
        (Phase::Home, true, vec![0, 1]),
        (Phase::Home, false, vec![]),
        (Phase::Paused, true, vec![]),
    ] {
        view.phase = phase;
        settings.layouts = usable;
        let mut editor = Editor::new(&settings);
        assert!(editor.open(&view));
        let mut page = editor.observe(&mut player, &view, true).unwrap();
        if rows(&page).is_empty() {
            // The names can come with the first refresh.
            page = editor.observe(&mut player, &view, true).unwrap_or(page);
        }
        assert_eq!(rows(&page), expected);
        assert_eq!(page.layout_warning, !usable);
        if !expected.is_empty() {
            // The controller went before the choice. A setup can last, so it
            // also ends the choice of a gamepad to move.
            editor.selected = Some(0);
            let set_up = command(&page, Action::SetUp, 1);
            editor.request(&mut player, &view, &profile, set_up);
            let page = editor.observe(&mut player, &view, true).unwrap();
            assert_eq!((page.page, page.status), (Page::Home, Status::SetupLost));
            assert_eq!(page.selected, -1);

            // The steps of one setup share a key, so the focus stays.
            let now = Observed::read(&view).unwrap();
            let mut keys = Vec::new();
            for control in [Control::A, Control::B] {
                editor.setup = Some(SetupStep {
                    name: String::new(),
                    control: Some(control),
                    held: false,
                    heard: Heard::Released,
                });
                editor.project(&player, now);
                keys.push(editor.view.key.clone());
            }
            assert_ne!(keys[0], page.key);
            assert_eq!(keys[0], keys[1]);

            // It goes during the setup.
            editor.view.page = Page::Setup;
            let page = editor.observe(&mut player, &view, true).unwrap();
            assert_eq!((page.page, page.status), (Page::Home, Status::SetupLost));
        }
    }
    player.finish().unwrap();
    assert!(!profile.exists());
}

#[test]
fn paused_menu_uses_the_reviewed_port_and_rejects_stale_actions() {
    // Exercise navigation with a synthetic paused observation. The live
    // service stays at Home, so it must refuse any attempted profile write.
    let profile = std::env::temp_dir().join(format!("pinch64-pad-menu-{}", std::process::id()));
    assert!(!profile.exists());
    let (mut player, settings) = Player::connect(&profile, || {}).unwrap();
    let mut editor = Editor::new(&settings);
    let mut view = player.observe(false);
    view.phase = Phase::Paused;
    view.revision.request = 1 << 55;
    view.gamepad_revision = u32::MAX - 1;
    view.missing_gamepads = 0b0010;
    assert!(editor.open(&view));
    let initial = editor.observe(&mut player, &view, true).unwrap();
    view.gamepad_revision += 1;
    let seats = editor.observe(&mut player, &view, true).unwrap();
    assert_ne!(initial.key, seats.key);
    assert_eq!(seats.status, Status::Idle);
    assert_eq!(seats.devices.row_count(), 4);
    assert_eq!(seats.commands.row_count(), 5);
    assert_eq!(command(&seats, Action::Reconnect, 1).key, seats.key);
    assert!(editor.observe(&mut player, &view, true).is_none());
    view.moving_gamepad_sticks = 0b1001;
    let moved = editor.observe(&mut player, &view, true).unwrap();
    assert_eq!(moved.moved_ports.as_str(), "1, 4");
    assert_eq!(moved.moved_count, 2);
    assert_eq!(moved.key, seats.key);
    view.moving_gamepad_sticks = 0;
    assert!(editor.observe(&mut player, &view, true).is_none());

    editor.request(
        &mut player,
        &view,
        &profile,
        command(&seats, Action::Edit, 3),
    );
    let controls = editor.observe(&mut player, &view, true).unwrap();
    assert_eq!(controls.port, 3);
    assert_eq!(controls.sources.row_count(), 14);
    assert_eq!(controls.dead_zone, 12);
    assert_eq!(controls.full_travel, 127);
    assert_eq!(
        controls.commands.row_data(0).unwrap().action,
        Action::DeadZone
    );
    editor.request(
        &mut player,
        &view,
        &profile,
        command(&controls, Action::Choose, 13),
    );
    let source = editor.observe(&mut player, &view, true).unwrap();
    assert_eq!(source.page, Page::Source);
    assert_eq!(source.focus_row, 13);
    assert_eq!(source.commands.row_count(), 17);
    assert_eq!(source.used_by.row_data(13), Some(13));
    assert_eq!(source.used_by.row_data(16), Some(-1));
    let bind = command(&source, Action::Bind, 16);
    let now = Observed::read(&view).unwrap();
    assert!(editor.accepts(now, &bind));
    for index in [-1, 17, 256] {
        assert!(!editor.accepts(
            now,
            &GamepadCommand {
                index,
                ..bind.clone()
            }
        ));
    }
    assert!(!editor.accepts(
        now,
        &GamepadCommand {
            action: Action::ConfirmReset,
            ..bind.clone()
        }
    ));
    occupy(&mut player, &profile);
    editor.request(&mut player, &view, &profile, bind);
    let refused = editor.observe(&mut player, &view, true).unwrap();
    assert_eq!(refused.status, Status::Unavailable);
    assert_eq!(refused.page, Page::Source);
    assert_eq!(player.pad_source(3, 13), Some(13));

    let stale = command(&refused, Action::Bind, 1);
    view.gamepad_revision = 0;
    view.moving_gamepad_sticks = 0b1001;
    assert!(!editor.accepts(Observed::read(&view).unwrap(), &stale));
    let updated = editor.observe(&mut player, &view, false).unwrap();
    assert_eq!(updated.page, Page::Assignments);
    assert_eq!(updated.status, Status::Changed);
    assert_eq!(updated.moved_count, 0);
    assert_ne!(updated.key, stale.key);
    assert!(editor.observe(&mut player, &view, false).is_none());
    view.moving_gamepad_sticks = 0;
    assert!(editor.observe(&mut player, &view, true).is_none());
    view.moving_gamepad_sticks = 0b0010;
    let moved = editor.observe(&mut player, &view, true).unwrap();
    assert_eq!(moved.moved_ports.as_str(), "2");
    view.revision.request += 1;
    assert!(!editor.observe(&mut player, &view, true).unwrap().showing);
    view.pending = Pending::Resuming;
    assert!(!editor.open(&view));
    view.pending = Pending::None;
    view.phase = Phase::Playing;
    assert!(!editor.open(&view));
    player.finish().unwrap();
    std::fs::remove_dir_all(profile).unwrap();
}

#[test]
fn reset_needs_the_current_confirmation_and_back_restores_focus() {
    let profile = std::env::temp_dir().join(format!("pinch64-pad-reset-{}", std::process::id()));
    assert!(!profile.exists());
    let (mut player, mut settings) = Player::connect(&profile, || {}).unwrap();
    let mut view = player.observe(false);
    view.phase = Phase::Paused;
    settings.pads = false;
    settings.sticks = false;
    let mut editor = Editor::new(&settings);
    assert!(editor.open(&view));
    let seats = editor.observe(&mut player, &view, true).unwrap();
    assert!(seats.pad_warning && seats.stick_warning);

    let mut press = |cmd| {
        editor.request(&mut player, &view, &profile, cmd);
        editor.observe(&mut player, &view, true).unwrap()
    };
    let controls = press(command(&seats, Action::Edit, 2));
    let question = press(command(&controls, Action::AskReset, 2));
    assert_eq!(question.page, Page::Reset);
    assert_eq!(question.focus_row, -1);
    let old = command(&question, Action::ConfirmReset, 2);
    let controls = press(GamepadCommand {
        key: question.key,
        action: Action::Back,
        index: 0,
    });
    assert_eq!(controls.page, Page::Controls);
    assert_eq!(
        controls
            .commands
            .row_data(controls.focus_row as usize)
            .unwrap()
            .action,
        Action::AskReset
    );
    let again = press(command(&controls, Action::AskReset, 2));
    assert_ne!(old.key, again.key);
    assert!(!editor.accepts(Observed::read(&view).unwrap(), &old));
    assert!(editor.accepts(
        Observed::read(&view).unwrap(),
        &command(&again, Action::ConfirmReset, 2)
    ));
    view.phase = Phase::Interrupted;
    assert!(!editor.observe(&mut player, &view, true).unwrap().showing);
    player.finish().unwrap();
    assert!(!profile.exists());
}

#[test]
fn controller_1_lists_its_back_shortcuts() {
    let profile = std::env::temp_dir().join(format!("pinch64-pad-chord-{}", std::process::id()));
    assert!(!profile.exists());
    let (mut player, mut settings) = Player::connect(&profile, || {}).unwrap();
    let mut view = player.observe(false);
    view.phase = Phase::Paused;
    settings.pads = false;
    let mut editor = Editor::new(&settings);
    assert!(editor.open(&view));
    let press = |editor: &mut Editor, player: &mut Player, view: &Observation, cmd| {
        editor.request(player, view, &profile, cmd);
        editor.observe(player, view, true).unwrap()
    };
    let seats = editor.observe(&mut player, &view, true).unwrap();
    let controls = press(
        &mut editor,
        &mut player,
        &view,
        command(&seats, Action::Edit, 0),
    );
    // The ten shortcuts follow the game controls, with their sources.
    assert_eq!(controls.sources.row_count(), 24);
    assert_eq!(
        (14..24)
            .map(|row| controls.sources.row_data(row).unwrap())
            .collect::<Vec<_>>(),
        Shortcut::DEFAULTS.map(i32::from)
    );
    let advance = press(
        &mut editor,
        &mut player,
        &view,
        command(&controls, Action::Choose, 23),
    );
    let focused = advance
        .commands
        .row_data(advance.focus_row as usize)
        .unwrap();
    assert_eq!((focused.action, focused.index), (Action::Bind, 255));
    assert_eq!(advance.commands.row_count(), 14);
    let controls = press(
        &mut editor,
        &mut player,
        &view,
        GamepadCommand {
            key: advance.key,
            action: Action::Back,
            index: 0,
        },
    );
    // Fast-forward offers buttons and triggers, but not the right stick,
    // and shows which shortcut uses each source.
    let source = press(
        &mut editor,
        &mut player,
        &view,
        command(&controls, Action::Choose, 14),
    );
    assert_eq!(source.page, Page::Source);
    assert_eq!(source.binding, 14);
    assert_eq!(source.commands.row_count(), 13);
    for stick in 10..14 {
        assert!(
            source
                .commands
                .iter()
                .all(|cmd| cmd.action != Action::Bind || cmd.index != stick)
        );
    }
    let focused = source.commands.row_data(source.focus_row as usize).unwrap();
    assert_eq!((focused.action, focused.index), (Action::Bind, 16));
    assert_eq!(source.used_by.row_data(16), Some(14));
    assert_eq!(source.used_by.row_data(15), Some(18));
    assert_eq!(source.used_by.row_data(0), Some(-1));
    // The service saves the change.
    let saving = press(
        &mut editor,
        &mut player,
        &view,
        command(&source, Action::Bind, 15),
    );
    assert_eq!(saving.status, Status::Saving);
    // A completed save returns to the shortcut's row. It says nothing about
    // gamepads.bin, so its warning stays. The test's own view follows it,
    // because the live one is at Home.
    editor.dirty = true;
    editor.submitted(true, Status::ShortcutSaved);
    view.revision.request += 1;
    view.pending = Pending::SavingSettings;
    assert_eq!(
        editor.observe(&mut player, &view, false).unwrap().status,
        Status::Saving
    );
    view.pending = Pending::None;
    view.edit_result = Some(EditResult::Saved);
    let back = editor.observe(&mut player, &view, true).unwrap();
    assert_eq!(back.page, Page::Controls);
    assert_eq!(back.status, Status::ShortcutSaved);
    assert!(back.pad_warning);
    let row = back.commands.row_data(back.focus_row as usize).unwrap();
    assert_eq!((row.action, row.index), (Action::Choose, 14));
    view.edit_result = None;
    // Other controllers have no shortcuts.
    let seats = press(
        &mut editor,
        &mut player,
        &view,
        GamepadCommand {
            key: back.key,
            action: Action::Back,
            index: 0,
        },
    );
    let other = press(
        &mut editor,
        &mut player,
        &view,
        command(&seats, Action::Edit, 1),
    );
    assert_eq!(other.sources.row_count(), 14);
    editor.close(&mut player);

    // An unreadable speed.bin hides them and says so.
    settings.speed = false;
    let mut editor = Editor::new(&settings);
    assert!(editor.open(&view));
    let seats = editor.observe(&mut player, &view, true).unwrap();
    let controls = press(
        &mut editor,
        &mut player,
        &view,
        command(&seats, Action::Edit, 0),
    );
    assert!(controls.speed_warning);
    assert_eq!(controls.sources.row_count(), 14);
    player.finish().unwrap();
    assert!(profile.join("speed.bin").exists());
    std::fs::remove_dir_all(profile).unwrap();
}

#[test]
fn a_game_can_have_its_own_buttons() {
    let profile = std::env::temp_dir().join(format!("pinch64-pad-own-{}", std::process::id()));
    let (mut player, mut settings) = Player::connect(&profile, || {}).unwrap();
    settings.pads = false;
    let mut view = player.observe(false);
    view.phase = Phase::Paused;
    view.own_buttons = Some(false);
    let mut editor = Editor::new(&settings);
    assert!(editor.open(&view));
    let seats = editor.observe(&mut player, &view, true).unwrap();
    editor.request(
        &mut player,
        &view,
        &profile,
        command(&seats, Action::Edit, 2),
    );
    let controls = editor.observe(&mut player, &view, true).unwrap();
    assert!(!controls.own_buttons);
    assert_eq!(controls.buttons_problem, ButtonsProblem::None);
    // The row stands before the first button.
    let rows = controls.commands.iter().collect::<Vec<_>>();
    let scope = rows
        .iter()
        .position(|cmd| cmd.action == Action::ButtonScope)
        .unwrap();
    assert_eq!(rows[scope + 1].action, Action::Choose);
    // The live service is at Home and refuses the change.
    let switch = command(&controls, Action::ButtonScope, 2);
    editor.request(&mut player, &view, &profile, switch);
    let refused = editor.observe(&mut player, &view, true).unwrap();
    assert_eq!(refused.status, Status::Unavailable);

    // A save stays on the row. It says nothing about gamepads.bin, and
    // neither does a button of the game's own.
    for (saved, own, page) in [
        (Status::OwnButtons, true, Page::Controls),
        (Status::Bound, true, Page::Controls),
        (Status::SharedButtons, false, Page::Controls),
    ] {
        editor.focus = Some((Action::ButtonScope, 2));
        if saved == Status::Bound {
            editor.view.page = Page::Source;
        }
        editor.dirty = true;
        editor.submitted(true, saved);
        view.revision.request += 1;
        view.own_buttons = Some(own);
        view.own_buttons_kept = !own;
        view.edit_result = Some(EditResult::Saved);
        let done = editor.observe(&mut player, &view, true).unwrap();
        assert_eq!((done.page, done.status), (page, saved));
        assert_eq!(done.own_buttons, own);
        // The row after the scope deletes its own, in use or kept.
        let rows = done.commands.iter().map(|cmd| cmd.action);
        let mut rows = rows.skip_while(|&action| action != Action::ButtonScope);
        assert_eq!(rows.nth(1), Some(Action::AskDelete));
        assert!(done.pad_warning, "{saved:?}");
        let row = done.commands.row_data(done.focus_row as usize).unwrap();
        let expected = if saved == Status::Bound {
            Action::Choose
        } else {
            Action::ButtonScope
        };
        assert_eq!(row.action, expected);
    }

    // While its own can't be used, no button changes, not even for every
    // game. The rest of the page still works.
    view.edit_result = None;
    view.own_buttons = None;
    view.own_buttons_kept = false;
    for (problem, shown, repairs) in [
        (Unusable::Unread, ButtonsProblem::Unreadable, false),
        (Unusable::Newer, ButtonsProblem::Newer, true),
        (Unusable::Damaged, ButtonsProblem::Damaged, true),
    ] {
        view.buttons_problem = Some(problem);
        let without = editor.observe(&mut player, &view, true).unwrap();
        assert_eq!(
            (without.own_buttons, without.buttons_problem),
            (false, shown)
        );
        let offered = |action| without.commands.iter().any(|cmd| cmd.action == action);
        for gone in [
            Action::ButtonScope,
            Action::Choose,
            Action::AskReset,
            Action::AskDelete,
        ] {
            assert!(!offered(gone), "{gone:?}");
        }
        assert!(offered(Action::DeadZone) && offered(Action::OpenToggles));
        assert_eq!(offered(Action::AskRepair), repairs);
    }

    // The question starts on Cancel, which returns to the row.
    let mut press = |editor: &mut Editor, view: &Observation, action, index| {
        let shown = editor.view.clone();
        editor.request(&mut player, view, &profile, command(&shown, action, index));
        editor.observe(&mut player, view, true).unwrap()
    };
    let asked = press(&mut editor, &view, Action::AskRepair, 2);
    assert_eq!((asked.page, asked.focus_row), (Page::Repair, -1));
    let back = GamepadCommand {
        action: Action::Back,
        index: 0,
        key: asked.key.clone(),
    };
    editor.request(&mut player, &view, &profile, back);
    let canceled = editor.observe(&mut player, &view, true).unwrap();
    let row = canceled
        .commands
        .row_data(canceled.focus_row as usize)
        .unwrap();
    assert_eq!(
        (canceled.page, row.action),
        (Page::Controls, Action::AskRepair)
    );

    // A failed one stays with the question. A repaired game has its row for
    // the scope again, even if storage couldn't confirm the change.
    for (result, status) in [
        (EditResult::Failed, Status::NotRepaired),
        (EditResult::Unsynced, Status::Unconfirmed),
        (EditResult::Saved, Status::Repaired),
    ] {
        view.edit_result = None;
        view.own_buttons = None;
        view.buttons_problem = Some(Unusable::Damaged);
        editor.view.page = Page::Repair;
        editor.dirty = true;
        editor.observe(&mut player, &view, true).unwrap();
        editor.submitted(true, Status::Repaired);
        view.revision.request += 1;
        view.edit_result = Some(result);
        let failed = result == EditResult::Failed;
        if !failed {
            view.own_buttons = Some(false);
            view.buttons_problem = None;
        }
        let done = editor.observe(&mut player, &view, true).unwrap();
        let page = if failed { Page::Repair } else { Page::Controls };
        assert_eq!((done.page, done.status), (page, status));
        if !failed {
            let row = done.commands.row_data(done.focus_row as usize).unwrap();
            assert_eq!(row.action, Action::ButtonScope);
        }
        assert!(done.pad_warning, "{result:?}");
    }

    // The deletion asks the same way. Its row goes once there is nothing to
    // delete.
    for (result, status) in [
        (EditResult::Failed, Status::Unchanged),
        (EditResult::Unsynced, Status::Unconfirmed),
        (EditResult::Saved, Status::DeletedOwn),
    ] {
        view.edit_result = None;
        view.own_buttons = Some(false);
        view.own_buttons_kept = true;
        editor.view.page = Page::Controls;
        editor.dirty = true;
        editor.observe(&mut player, &view, true).unwrap();
        let mut press = |editor: &mut Editor, action, index| {
            let shown = editor.view.clone();
            let cmd = GamepadCommand {
                action,
                index,
                key: shown.key.clone(),
            };
            editor.request(&mut player, &view, &profile, cmd);
            editor.observe(&mut player, &view, true).unwrap()
        };
        let asked = press(&mut editor, Action::AskDelete, 2);
        assert_eq!((asked.page, asked.focus_row), (Page::DeleteOwn, -1));
        let canceled = press(&mut editor, Action::Back, 0);
        let row = canceled.commands.row_data(canceled.focus_row as usize);
        assert_eq!(row.unwrap().action, Action::AskDelete);
        press(&mut editor, Action::AskDelete, 2);
        editor.submitted(true, Status::DeletedOwn);
        view.revision.request += 1;
        view.edit_result = Some(result);
        view.own_buttons_kept = result == EditResult::Failed;
        let done = editor.observe(&mut player, &view, true).unwrap();
        if view.own_buttons_kept {
            assert_eq!((done.page, done.status), (Page::DeleteOwn, status));
            continue;
        }
        assert_eq!((done.page, done.status), (Page::Controls, status));
        let row = done.commands.row_data(done.focus_row as usize).unwrap();
        assert_eq!(row.action, Action::ButtonScope);
        assert!(done.commands.iter().all(|c| c.action != Action::AskDelete));
    }
    player.finish().unwrap();
    assert!(!profile.exists());
}

#[test]
fn toggle_buttons_change_in_place_and_back_returns_to_their_row() {
    let profile = std::env::temp_dir().join(format!("pinch64-pad-toggle-{}", std::process::id()));
    assert!(!profile.exists());
    // Controller 4 already toggles A and repeats L.
    std::fs::create_dir_all(&profile).unwrap();
    let mut file = b"P64TGL\x02".to_vec();
    for mask in [0u16, 0, 0, 0x8000, 0, 0, 0, 0x0020] {
        file.extend(mask.to_le_bytes());
    }
    std::fs::write(profile.join("toggles.bin"), &file).unwrap();
    let (mut player, settings) = Player::connect(&profile, || {}).unwrap();
    assert!(settings.toggles);
    let mut view = player.observe(false);
    view.phase = Phase::Paused;
    let mut editor = Editor::new(&settings);
    assert!(editor.open(&view));
    let press = |editor: &mut Editor, player: &mut Player, view: &Observation, cmd| {
        editor.request(player, view, &profile, cmd);
        editor.observe(player, view, true).unwrap()
    };
    let seats = editor.observe(&mut player, &view, true).unwrap();
    let controls = press(
        &mut editor,
        &mut player,
        &view,
        command(&seats, Action::Edit, 3),
    );
    assert!(!controls.toggle_warning);
    assert_eq!(controls.assisted_count, 2);
    let page = press(
        &mut editor,
        &mut player,
        &view,
        command(&controls, Action::OpenToggles, 3),
    );
    assert_eq!(page.page, Page::Toggles);
    // All 14 buttons, then a way to clear both.
    assert_eq!(
        page.commands
            .iter()
            .map(|cmd| (cmd.action, cmd.index))
            .collect::<Vec<_>>(),
        (0..14)
            .map(|i| (Action::Toggle, i))
            .chain([(Action::ClearToggles, 3)])
            .collect::<Vec<_>>()
    );
    let mut modes = [PressMode::Hold; 14];
    modes[0] = PressMode::Toggle;
    modes[8] = PressMode::Repeat;
    assert_eq!(page.press_modes.iter().collect::<Vec<_>>(), modes);
    let focused = page.commands.row_data(page.focus_row as usize).unwrap();
    assert_eq!((focused.action, focused.index), (Action::Toggle, 0));
    // The busy service refuses the change, and focus stays on the row.
    occupy(&mut player, &profile);
    let refused = press(
        &mut editor,
        &mut player,
        &view,
        command(&page, Action::ClearToggles, 3),
    );
    assert_eq!(refused.status, Status::Unavailable);
    assert_eq!(presses(&player, 3), Some([0x8000, 0x0020]));
    let row = refused
        .commands
        .row_data(refused.focus_row as usize)
        .unwrap();
    assert_eq!((row.action, row.index), (Action::ClearToggles, 3));
    // A completed save stays on the page, on the row that was used.
    editor.focus = Some((Action::Toggle, 2));
    editor.dirty = true;
    editor.submitted(true, Status::TogglesSaved);
    view.revision.request += 1;
    view.pending = Pending::SavingSettings;
    let saving = editor.observe(&mut player, &view, false).unwrap();
    assert_eq!(saving.status, Status::Saving);
    view.pending = Pending::None;
    view.edit_result = Some(EditResult::Saved);
    let saved = editor.observe(&mut player, &view, true).unwrap();
    assert_eq!(saved.page, Page::Toggles);
    assert_eq!(saved.status, Status::TogglesSaved);
    let row = saved.commands.row_data(saved.focus_row as usize).unwrap();
    assert_eq!((row.action, row.index), (Action::Toggle, 2));
    view.edit_result = None;
    let back = press(
        &mut editor,
        &mut player,
        &view,
        GamepadCommand {
            key: saved.key,
            action: Action::Back,
            index: 0,
        },
    );
    assert_eq!(back.page, Page::Controls);
    let row = back.commands.row_data(back.focus_row as usize).unwrap();
    assert_eq!((row.action, row.index), (Action::OpenToggles, 3));
    player.finish().unwrap();

    // An unreadable toggles.bin is reported until a toggle saves.
    std::fs::write(profile.join("toggles.bin"), b"P64TGL\x01\0").unwrap();
    let (mut player, settings) = Player::connect(&profile, || {}).unwrap();
    assert!(!settings.toggles);
    let mut view = player.observe(false);
    view.phase = Phase::Paused;
    let mut editor = Editor::new(&settings);
    assert!(editor.open(&view));
    let seats = editor.observe(&mut player, &view, true).unwrap();
    let controls = press(
        &mut editor,
        &mut player,
        &view,
        command(&seats, Action::Edit, 3),
    );
    assert!(controls.toggle_warning);
    assert_eq!(controls.assisted_count, 0);
    editor.dirty = true;
    editor.submitted(true, Status::TogglesSaved);
    view.revision.request += 1;
    view.pending = Pending::None;
    view.edit_result = Some(EditResult::Saved);
    assert!(
        !editor
            .observe(&mut player, &view, true)
            .unwrap()
            .toggle_warning
    );
    player.finish().unwrap();
    std::fs::remove_dir_all(&profile).unwrap();
}

#[test]
fn a_move_stays_on_screen_while_its_order_is_saved() {
    let profile = std::env::temp_dir().join(format!("pinch64-pad-moved-{}", std::process::id()));
    let (mut player, settings) = Player::connect(&profile, || {}).unwrap();
    for (result, expected) in [
        (EditResult::Saved, Status::Swapped),
        (EditResult::Unsynced, Status::Unconfirmed),
        (EditResult::Failed, Status::OrderUnsaved),
    ] {
        let mut view = player.observe(false);
        let mut editor = Editor::new(&settings);
        editor.view.pad_warning = true;
        editor.view.order_warning = true;
        assert!(editor.open(&view));
        editor.observe(&mut player, &view, true).unwrap();
        // What an accepted swap leaves behind.
        editor.view.status = Status::Swapped;
        editor.saving = Some(Status::Swapped);
        editor.dirty = true;
        view.gamepad_revision += 1;
        view.revision.request += 1;
        view.pending = Pending::SavingSettings;
        let page = editor.observe(&mut player, &view, true).unwrap();
        assert_eq!(page.status, Status::Swapped);
        view.pending = Pending::None;
        view.edit_result = Some(result);
        let page = editor.observe(&mut player, &view, true).unwrap();
        assert_eq!((page.page, page.status), (Page::Home, expected));
        assert!(page.pad_warning, "that is about another file");
        assert_eq!(page.order_warning, result == EditResult::Failed);
        view.edit_result = None;
        view.gamepad_revision += 1;
        let page = editor.observe(&mut player, &view, true).unwrap();
        let after = if result == EditResult::Saved {
            Status::Idle
        } else {
            expected
        };
        assert_eq!(page.status, after);
    }
    player.finish().unwrap();
}

#[test]
fn a_button_goes_from_hold_to_toggle_to_repeat_and_back() {
    let a = |masks| next_presses(masks, Action::Toggle, 0);
    // L stays a toggle and C-right stays a repeat all along.
    assert_eq!(a([0x0020, 0x0001]), Some([0x8020, 0x0001]));
    assert_eq!(a([0x8020, 0x0001]), Some([0x0020, 0x8001]));
    assert_eq!(a([0x0020, 0x8001]), Some([0x0020, 0x0001]));
    assert_eq!(next_presses([0, 0], Action::Toggle, 13), Some([0x0001, 0]));
    // Clearing ignores the index, which is the port.
    assert_eq!(
        next_presses([0x8020, 0x0001], Action::ClearToggles, 3),
        Some([0, 0])
    );
    assert_eq!(next_presses([0, 0], Action::Toggle, 14), None);
    assert_eq!(next_presses([0x8020, 0], Action::Bind, 0), None);
}

#[test]
fn every_n64_button_has_its_own_toggle_bit() {
    use pinch64_player::ACTION_BUTTONS;
    let all = ACTION_BUTTONS.iter().fold(0, |mask, &bit| {
        assert_eq!(mask & bit, 0, "{bit:#06x} repeats");
        mask | bit
    });
    // Every controller button except reset and the reserved bit.
    assert_eq!(all, 0xFF3F);
}
