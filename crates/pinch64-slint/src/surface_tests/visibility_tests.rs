// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use i_slint_backend_testing::{TestingBackend, TestingBackendOptions};
use pinch64_player::{MenuCommand, Pending, Phase};
use slint::platform::{Key, WindowEvent};
use std::cell::RefCell;
use std::rc::Rc;

fn testing_backend() {
    slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
        mock_time: true,
        threading: false,
        renderer_name: Some("software".into()),
    })))
    .unwrap();
}

fn compact() -> AppWindow {
    testing_backend();
    let ui = AppWindow::new().unwrap();
    ui.set_text_size(35.);
    ui.window().set_size(LogicalSize::new(420., 400.));
    ui
}

fn draw(ui: &AppWindow) {
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(380));
    ui.window().take_snapshot().unwrap();
}

fn wheel(ui: &AppWindow, list: &ElementHandle, over_bar: bool, delta_y: f32) {
    let pos = list.absolute_position();
    let x = if over_bar {
        list.size().width - 7.
    } else {
        22.
    };
    ui.window().dispatch_event(WindowEvent::PointerScrolled {
        position: slint::LogicalPosition::new(pos.x + x, pos.y + 20.),
        delta_x: 0.,
        delta_y,
    });
    draw(ui);
}

#[test]
fn a_step_without_a_field_is_visible_even_when_the_count_stays_zero() {
    let ui = compact();
    ui.show().unwrap();
    // Both requests show zero. An elided notice can change its accessible
    // name without changing a single pixel in the header.
    let ink = |blank, label: &str| {
        ui.set_screen(Screen {
            playing: true,
            holding: true,
            held_blank: blank,
            save_blocked: true,
            conflict: true,
            ..Default::default()
        });
        draw(&ui);
        let status = ElementHandle::find_by_accessible_label(&ui, label)
            .next()
            .unwrap();
        let p = status.absolute_position();
        let size = status.size();
        for action in ["Pause", "Fullscreen"] {
            inside(&ui, action);
            let control = button(&ui, action);
            let start = control.absolute_position();
            let rect = control.size();
            assert!(
                start.y + rect.height <= p.y
                    || start.x + rect.width <= p.x
                    || p.x + size.width <= start.x,
                "{action} covers the frame notice"
            );
        }
        let warning = ElementHandle::find_by_accessible_label(
            &ui,
            "Progress changed outside Pinch64. Pause for recovery steps.",
        )
        .next()
        .unwrap();
        assert!(p.y >= 0. && p.y + size.height < warning.absolute_position().y);
        let image = ui.window().take_snapshot().unwrap();
        assert!(p.x >= 0. && p.x + size.width <= image.width() as f32 + 1.);
        let theme = ui.global::<Theme>();
        // Count pixels closer to the text color than the background.
        let (text, background) = (theme.get_text().red(), theme.get_header().red());
        let mut pixels = 0;
        for y in p.y.ceil() as usize..(p.y + size.height) as usize {
            for x in p.x.ceil() as usize..(p.x + size.width) as usize {
                let pixel = image.as_slice()[y * image.width() as usize + x];
                pixels += usize::from(pixel.r.abs_diff(text) < pixel.r.abs_diff(background));
            }
        }
        pixels
    };
    let ordinary = || {
        ui.set_screen(Screen {
            playing: true,
            ..Default::default()
        });
        draw(&ui);
        inside(&ui, "Pause");
        inside(&ui, "Fullscreen");
        ElementHandle::find_by_element_id(&ui, "AppWindow::stage")
            .next()
            .unwrap()
            .absolute_position()
            .y
    };
    for size in [14., 28., 35.] {
        ui.set_text_size(size);
        let top = ordinary();
        let held = ink(false, "Frame advance: 0 fields. F9 steps, Esc pauses.");
        let notice = "Frame advance: 0 fields. Last step reached no field. F9 steps, Esc pauses.";
        let blank = ink(true, notice);
        assert!(
            held > 0 && blank > held,
            "{size}px: {held} held, {blank} after step"
        );
        assert_eq!(ordinary(), top);
        assert!(
            ElementHandle::find_by_accessible_label(&ui, notice)
                .next()
                .is_none()
        );
    }
    ui.hide().unwrap();
}

#[test]
fn a_disconnected_gamepad_leaves_room_for_a_save_conflict_while_stepping() {
    let ui = compact();
    ui.show().unwrap();
    ui.set_text_size(28.);
    for holding in [false, true] {
        ui.set_screen(Screen {
            playing: true,
            holding,
            save_blocked: true,
            conflict: true,
            pad_missing: true,
            primary_missing: true,
            ..Default::default()
        });
        draw(&ui);
        let stage = ElementHandle::find_by_element_id(&ui, "AppWindow::stage")
            .next()
            .unwrap();
        let notice = |label| {
            ElementHandle::find_by_accessible_label(&ui, label)
                .next()
                .unwrap()
        };
        let save = notice("Progress changed outside Pinch64. Pause for recovery steps.");
        let pad = notice(
            "To reconnect gamepad 1, hold Back and press the bottom face button on the returning gamepad. Press Esc for Gamepads.",
        );
        // The warning background extends 8px above its first line.
        assert!(
            stage.absolute_position().y + 8. < save.absolute_position().y,
            "stage starts at {} and save warning starts at {} (holding {holding})",
            stage.absolute_position().y,
            save.absolute_position().y
        );
        assert!(save.absolute_position().y + save.size().height <= pad.absolute_position().y + 1.);
        assert!(pad.absolute_position().y + pad.size().height <= 400.);
    }
    ui.hide().unwrap();
}

#[test]
fn a_save_warning_does_not_cover_the_missing_picture_message() {
    let ui = compact();
    ui.show().unwrap();
    for (size, stacked) in [(26., false), (14., true), (28., false), (35., true)] {
        ui.set_text_size(size);
        let render = |no_picture| {
            ui.set_screen(Screen {
                playing: true,
                holding: true,
                held_blank: true,
                no_picture,
                save_blocked: true,
                conflict: true,
                pad_missing: stacked,
                primary_missing: stacked,
                memory_conflict: stacked,
                missing_pak: if stacked { 2 } else { 0 },
                ..Default::default()
            });
            draw(&ui);
            ui.window().take_snapshot().unwrap()
        };
        let plain = render(false);
        let waiting = render(true);
        let warning = ElementHandle::find_by_accessible_label(
            &ui,
            "Progress changed outside Pinch64. Pause for recovery steps.",
        )
        .next()
        .unwrap();
        // Only the waiting message changed. Look for bright text above
        // the warning background and no trace of text behind it.
        let top = (warning.absolute_position().y - 8.).round() as usize;
        let split = top * waiting.width() as usize;
        let (picture, banner) = waiting.as_slice().split_at(split);
        let (before, original) = plain.as_slice().split_at(split);
        assert!(
            picture
                .iter()
                .zip(before)
                .any(|(a, b)| a.r.abs_diff(b.r) > 90),
            "{size}px: waiting message is missing"
        );
        assert!(
            banner == original,
            "{size}px: waiting message behind warning"
        );
    }
    ui.hide().unwrap();
}

#[test]
fn compact_reports_keep_the_preview_and_actions_while_reading_the_notice() {
    use MenuCommand::{Activate, Next, ScrollDown, ScrollUp};

    let ui = compact();
    ui.set_text_size(56.);
    ui.set_screen(Screen {
        paused: true,
        ..Default::default()
    });
    let set = |step| {
        ui.set_report(ReportView {
            step,
            content: "{\n  \"schema\": 1\n}".into(),
            ..Default::default()
        })
    };
    let requests = Rc::new(RefCell::new(Vec::new()));
    let seen = requests.clone();
    ui.on_report_action(move |action, text| seen.borrow_mut().push((action, text)));
    set(ReportStep::Preview);
    ui.show().unwrap();
    draw(&ui);
    let check = || {
        inside(&ui, "Close report");
        inside(&ui, "Save report…");
        let notice = ElementHandle::find_by_element_id(&ui, "ReportPanel::notice")
            .next()
            .unwrap();
        let preview = ElementHandle::find_by_accessible_label(&ui, "Report contents")
            .next()
            .unwrap();
        assert!(notice.size().height >= 100., "notice {:?}", notice.size());
        assert!(
            preview.size().height >= 120.,
            "preview {:?}",
            preview.size()
        );
        assert!(
            notice.absolute_position().y + notice.size().height
                <= preview.absolute_position().y + 1.
        );
        assert!(
            preview.absolute_position().y + preview.size().height
                <= button(&ui, "Save report…").absolute_position().y + 1.
        );
        notice
    };
    let notice = check();
    let headings = ElementHandle::find_by_element_id(&ui, "ReportPanel::headings")
        .next()
        .unwrap();
    let top = || headings.absolute_position().y - notice.absolute_position().y;
    assert!(top().abs() <= 1.);
    let route = |command| {
        app::menu::navigate(&ui, Phase::Paused, Pending::None, vec![command]);
        draw(&ui);
    };
    route(ScrollDown);
    assert!(top() < -1.);
    route(ScrollUp);
    assert!(top().abs() <= 1.);
    for _ in 0..20 {
        route(ScrollDown);
        if top() + headings.size().height <= notice.size().height + 1. {
            break;
        }
    }
    assert!(top() + headings.size().height <= notice.size().height + 1.);
    check();
    route(Activate);
    route(Next);
    route(Activate);
    assert_eq!(
        requests.take(),
        [
            (ReportAction::Back, "".into()),
            (ReportAction::Save, ui.get_report().content)
        ]
    );
    set(ReportStep::WriteError);
    draw(&ui);
    check();
    assert!(top().abs() <= 1.);
    ui.hide().unwrap();
}

#[test]
fn wheel_over_the_menu_cannot_end_a_hidden_session() {
    check_end(false);
}

#[test]
fn wheel_over_the_scrollbar_cannot_end_a_hidden_session() {
    check_end(true);
}

fn check_end(over_bar: bool) {
    let ui = compact();
    ui.set_screen(Screen {
        paused: true,
        can_resume: true,
        ..Default::default()
    });
    ui.set_progress(ProgressView {
        focus: Intent::EndGame,
        ready: true,
        ..Default::default()
    });
    let requests = Rc::new(RefCell::new(Vec::new()));
    let seen = requests.clone();
    ui.on_request(move |intent| seen.borrow_mut().push(intent));
    ui.show().unwrap();
    draw(&ui);
    let label = "End game";
    within_scroll(&ui, "SessionPanel", label);
    let row = button(&ui, label);
    let list = ElementHandle::find_by_element_id(&ui, "SessionPanel::scroll")
        .next()
        .unwrap();
    let hide = || {
        wheel(&ui, &list, over_bar, -100_000.);
        let end = row.absolute_position().y + row.size().height - list.absolute_position().y;
        assert!(end <= 0., "still in view at {end}");
    };
    let activate = || {
        app::menu::navigate(
            &ui,
            Phase::Paused,
            Pending::None,
            vec![MenuCommand::Activate],
        );
        draw(&ui);
    };
    hide();
    activate();
    assert!(
        requests.borrow().is_empty(),
        "ended with the action offscreen"
    );
    within_scroll(&ui, "SessionPanel", label);

    ui.window().dispatch_event(WindowEvent::KeyPressed {
        text: Key::Space.into(),
    });
    hide();
    wheel(&ui, &list, over_bar, 100_000.);
    within_scroll(&ui, "SessionPanel", label);
    ui.window().dispatch_event(WindowEvent::KeyReleased {
        text: Key::Space.into(),
    });
    assert!(requests.borrow().is_empty(), "revived a held action");
    activate();
    assert_eq!(requests.take(), [Intent::EndGame]);
    ui.hide().unwrap();
}

#[test]
fn rapid_menu_navigation_keeps_diagnostics_in_view_after_a_full_lap() {
    use MenuCommand::{Next, Previous};

    testing_backend();
    // The thirteenth step wraps to Resume. Give the two groups the same time
    // regardless of how many strokes arrive between updates.
    for (command, first, second) in [(Next, 12, 13), (Next, 13, 12), (Previous, 1, 13)] {
        let ui = AppWindow::new().unwrap();
        ui.window().set_size(LogicalSize::new(1060., 690.));
        ui.set_screen(Screen {
            paused: true,
            can_resume: true,
            ..Default::default()
        });
        ui.set_progress(ProgressView {
            focus: Intent::Resume,
            ready: true,
            ..Default::default()
        });
        let reports = Rc::new(RefCell::new(Vec::new()));
        let seen = reports.clone();
        ui.on_report_action(move |action, _| seen.borrow_mut().push(action));
        ui.show().unwrap();
        draw(&ui);

        for count in [first, second] {
            app::menu::navigate(&ui, Phase::Paused, Pending::None, vec![command; count]);
            i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(65));
        }
        draw(&ui);
        draw(&ui);
        within_scroll(&ui, "SessionPanel", "Diagnostics…");
        ui.window().dispatch_event(WindowEvent::KeyPressed {
            text: Key::Return.into(),
        });
        assert!(reports.borrow().is_empty());
        ui.window().dispatch_event(WindowEvent::KeyReleased {
            text: Key::Return.into(),
        });
        assert_eq!(reports.take(), [ReportAction::Show]);
        ui.hide().unwrap();
    }
}

fn show_save_warning(ui: &AppWindow) -> Rc<RefCell<Vec<Intent>>> {
    ui.set_screen(Screen {
        paused: true,
        can_resume: true,
        save_alert: true,
        save_blocked: true,
        status: "Progress still needs attention. The game is open.".into(),
        ..Default::default()
    });
    ui.set_progress(ProgressView {
        focus: Intent::SaveDetails,
        ready: true,
        ..Default::default()
    });
    let requests = Rc::new(RefCell::new(Vec::new()));
    let seen = requests.clone();
    ui.on_request(move |intent| seen.borrow_mut().push(intent));
    ui.show().unwrap();
    draw(ui);
    requests
}

#[test]
fn enlarging_text_keeps_the_focused_save_action_ready() {
    let ui = compact();
    let requests = show_save_warning(&ui);
    ui.set_text_size(56.);
    draw(&ui);
    draw(&ui);
    // A wrapped button can be taller than the list. Its start must
    // remain visible so the first fresh Return acts on the warning.
    let list = ElementHandle::find_by_element_id(&ui, "SessionPanel::scroll")
        .next()
        .unwrap();
    let review = button(&ui, "Review save problem…");
    let y = review.absolute_position().y - list.absolute_position().y;
    assert!(y >= -1. && y < list.size().height);
    keystroke(&ui, Key::Return);
    assert_eq!(requests.take(), [Intent::SaveDetails]);
    ui.hide().unwrap();
}

#[test]
fn save_warning_leaves_room_to_act_and_stays_named_while_scrolling() {
    let ui = compact();
    ui.set_text_size(56.);
    let requests = show_save_warning(&ui);
    let list = ElementHandle::find_by_element_id(&ui, "SessionPanel::scroll")
        .next()
        .unwrap();
    let label = "Review save problem…";
    let review = button(&ui, label);
    let top = list.absolute_position().y;
    let starts_in_view = || {
        let y = review.absolute_position().y;
        assert!(y >= top - 1. && y < top + list.size().height);
    };
    starts_in_view();

    // Return before Resume's scroll has settled.
    ui.window().dispatch_event(WindowEvent::KeyPressed {
        text: Key::Tab.into(),
    });
    ui.window().dispatch_event(WindowEvent::KeyReleased {
        text: Key::Tab.into(),
    });
    keystroke(&ui, Key::Backtab);
    starts_in_view();
    for next in ["Resume", "Fullscreen", "Retry save and end"] {
        keystroke(&ui, Key::Tab);
        within_scroll(&ui, "SessionPanel", next);
    }
    for previous in ["Fullscreen", "Resume"] {
        keystroke(&ui, Key::Backtab);
        within_scroll(&ui, "SessionPanel", previous);
    }
    keystroke(&ui, Key::Backtab);
    starts_in_view();
    wheel(&ui, &list, false, -100_000.);
    assert!(review.absolute_position().y + review.size().height <= top);
    let alert = ElementHandle::find_by_accessible_label(&ui, "Paused · Check saves")
        .next()
        .unwrap();
    assert!(alert.absolute_position().y + alert.size().height <= top);
    keystroke(&ui, Key::Return);
    starts_in_view();
    assert!(requests.borrow().is_empty());
    keystroke(&ui, Key::Return);
    assert_eq!(requests.take(), [Intent::SaveDetails]);
    ui.hide().unwrap();
}

#[test]
fn restart_keeps_the_resume_instruction_visible_on_a_compact_desktop() {
    let ui = compact();
    ui.set_text_size(16.);
    ui.set_screen(Screen {
        paused: true,
        can_resume: true,
        ..Default::default()
    });
    ui.set_progress(ProgressView {
        showing: true,
        ready: true,
        has_state: true,
        undo: true,
        ..Default::default()
    });
    let requests = Rc::new(RefCell::new(Vec::new()));
    let seen = requests.clone();
    ui.on_request(move |intent| seen.borrow_mut().push(intent));
    ui.show().unwrap();
    for (status, text) in [
        (
            PointStatus::RestartPakBusy,
            "The game didn’t restart. Resume play to finish saving to the Controller Pak.",
        ),
        (
            PointStatus::Restarted,
            "Game restarted. Resume from the pause menu.",
        ),
    ] {
        ui.set_progress(ProgressView {
            question: Question::Restart,
            ..ui.get_progress()
        });
        draw(&ui);
        // The list would scroll the instruction away if Restart regained focus.
        ui.set_progress(ProgressView {
            question: Question::None,
            status,
            undo: status == PointStatus::RestartPakBusy,
            focus: Intent::Back,
            ..ui.get_progress()
        });
        draw(&ui);
        let notice = ElementHandle::find_by_accessible_label(&ui, text)
            .next()
            .unwrap();
        let list = ElementHandle::find_by_element_id(&ui, "SessionPanel::scroll")
            .next()
            .unwrap();
        let y = notice.absolute_position().y - list.absolute_position().y;
        assert!(y >= -1. && y + notice.size().height <= list.size().height + 1.);
        let back = "Back to pause menu";
        inside(&ui, back);
        assert_eq!(button(&ui, back).accessible_description().unwrap(), text);
        keystroke(&ui, Key::Return);
        assert_eq!(requests.take(), [Intent::Back]);
    }
    ui.hide().unwrap();
}

#[test]
fn a_fast_retry_stays_visible_when_the_warning_rewraps() {
    let ui = compact();
    ui.set_text_size(56.);
    let messages = ui.global::<crate::PlayerMessages>();
    ui.set_screen(Screen {
        paused: true,
        can_resume: true,
        save_alert: true,
        save_blocked: true,
        status: messages.get_still_open(),
        ..Default::default()
    });
    ui.set_progress(ProgressView {
        focus: Intent::SaveDetails,
        ..Default::default()
    });
    let requests = Rc::new(RefCell::new(Vec::new()));
    let seen = requests.clone();
    ui.on_request(move |intent| seen.borrow_mut().push(intent));
    ui.show().unwrap();
    draw(&ui);
    for _ in 0..3 {
        keystroke(&ui, Key::Tab);
    }
    let retry = "Retry save and end";
    within_scroll(&ui, "SessionPanel", retry);
    keystroke(&ui, Key::Space);
    assert_eq!(requests.take(), [Intent::EndGame]);
    // A failed return can complete between polls. The next status
    // wraps differently, but the focused action never lost focus.
    ui.set_progress(ProgressView {
        focus: Intent::EndGame,
        ..ui.get_progress()
    });
    ui.set_screen(Screen {
        status: messages.get_save_conflict(),
        ..ui.get_screen()
    });
    draw(&ui);
    within_scroll(&ui, "SessionPanel", retry);
    keystroke(&ui, Key::Return);
    assert_eq!(requests.take(), [Intent::EndGame]);

    // Scrolling away intentionally still requires a press to reveal it.
    let list = ElementHandle::find_by_element_id(&ui, "SessionPanel::scroll")
        .next()
        .unwrap();
    let row = button(&ui, retry);
    wheel(&ui, &list, false, 100_000.);
    assert!(row.absolute_position().y >= list.absolute_position().y + list.size().height);
    keystroke(&ui, Key::Space);
    assert!(requests.borrow().is_empty());
    within_scroll(&ui, "SessionPanel", retry);
    ui.hide().unwrap();
}

#[test]
fn save_details_leave_reading_space_above_back() {
    let ui = compact();
    ui.set_text_size(56.);
    ui.set_screen(Screen {
        paused: true,
        save_alert: true,
        ..Default::default()
    });
    ui.set_progress(ProgressView {
        details: "Cartridge clock\nThe file changed outside Pinch64.".into(),
        ..Default::default()
    });
    ui.show().unwrap();
    draw(&ui);
    inside(&ui, "Back");
    let list = ElementHandle::find_by_element_id(&ui, "SaveDetails::scroll")
        .next()
        .unwrap();
    assert!(list.size().height >= ui.get_text_size());
    assert!(
        list.absolute_position().y + list.size().height
            <= button(&ui, "Back").absolute_position().y
    );
    ui.hide().unwrap();
}

fn keystroke(ui: &AppWindow, key: Key) {
    ui.window()
        .dispatch_event(WindowEvent::KeyPressed { text: key.into() });
    ui.window()
        .dispatch_event(WindowEvent::KeyReleased { text: key.into() });
    draw(ui);
}

#[test]
fn a_controller_can_read_current_bindings_and_return_to_controls() {
    use MenuCommand::{Activate, Next, ScrollDown, ScrollUp, TogglePause};

    let ui = compact();
    ui.global::<Theme>().set_high_contrast(true);
    ui.set_screen(Screen {
        paused: true,
        can_resume: true,
        ..Default::default()
    });
    ui.set_progress(ProgressView {
        focus: Intent::Progress,
        ..Default::default()
    });
    let weak = ui.as_weak();
    ui.on_request(move |intent| {
        assert_eq!(intent, Intent::Controls);
        let keys = "<>v^TGFHCXASZIKJL\rD"
            .chars()
            .map(|c| c.to_string())
            .chain(
                [
                    "F4", "F12", "F2", "F1", "F9", "F6", "F7", "F10", "F3", "F5", "F8", "F11", "`",
                ]
                .map(String::from),
            )
            .map(slint::SharedString::from)
            .collect::<Vec<_>>();
        weak.unwrap().set_keyboard(KeyboardView {
            showing: true,
            controls: true,
            key: "4".into(),
            keys: ModelRc::new(VecModel::from(keys)),
            ..Default::default()
        });
    });
    let weak = ui.as_weak();
    ui.on_keyboard_action(move |action, _, key| {
        assert_eq!(action, KeyboardAction::Back);
        assert_eq!(key, "4");
        weak.unwrap().set_keyboard(KeyboardView {
            return_focus: true,
            controls: true,
            ..Default::default()
        });
    });
    ui.show().unwrap();
    draw(&ui);
    let route = |commands| {
        app::menu::navigate(&ui, Phase::Paused, Pending::None, commands);
        draw(&ui);
    };
    // From Game progress, pass Game setup and Paks to reach Controls.
    route(vec![Next; 3]);
    within_scroll(&ui, "SessionPanel", "Controls…");
    route(vec![Activate, Activate]);
    inside(&ui, "Back");
    let guide = ElementHandle::find_by_element_id(&ui, "ControlsPanel::guide")
        .next()
        .unwrap();
    let top = guide.absolute_position().y;
    route(vec![ScrollDown]);
    assert!(guide.absolute_position().y < top);
    route(vec![ScrollUp]);
    assert!((guide.absolute_position().y - top).abs() < 1.);
    // The current shortcut must be readable in the instructions too.
    let hint = "F6 saves the game picture in your profile’s screenshots folder.";
    let list = ElementHandle::find_by_element_id(&ui, "ControlsPanel::scroll")
        .next()
        .unwrap();
    let mut seen_start = false;
    let mut seen_end = false;
    for _ in 0..128 {
        if let Some(line) = ElementHandle::find_by_accessible_label(&ui, hint).next() {
            let y = line.absolute_position().y - list.absolute_position().y;
            let bottom = y + line.size().height;
            seen_start |= y >= -1. && y < list.size().height;
            seen_end |= bottom > 0. && bottom <= list.size().height + 1.;
            if seen_end {
                break;
            }
        }
        route(vec![ScrollDown]);
    }
    assert!(seen_start && seen_end, "{hint}");
    route(vec![ScrollDown; 128]);
    let last = ElementHandle::find_by_accessible_label(&ui, "Rewind · `")
        .next()
        .unwrap();
    assert!(last.absolute_position().y > 0.);
    assert!(
        last.absolute_position().y + last.size().height
            <= button(&ui, "Back").absolute_position().y
    );
    route(vec![TogglePause, Activate]);
    draw(&ui);
    within_scroll(&ui, "SessionPanel", "Controls…");
    route(vec![Activate]);
    inside(&ui, "Back");
    route(vec![Activate]);
    draw(&ui);
    within_scroll(&ui, "SessionPanel", "Controls…");
    ui.hide().unwrap();
}

#[test]
fn the_embedded_mascot_can_be_filtered_at_display_size() {
    testing_backend();
    let ui = AppWindow::new().unwrap();
    crate::app::brand::connect(&ui, None);
    // The bundled image must support pixel readback on both sides of
    // its original size. A synthetic RGBA buffer alone can't prove that.
    let original = ui.get_mascot();
    assert_eq!((original.size().width, original.size().height), (384, 480));
    for (width, height) in [(224, 280), (448, 560)] {
        let fitted = ui.invoke_fit_mascot(original.clone(), width);
        assert_eq!(
            (fitted.size().width, fitted.size().height),
            (width as u32, height)
        );
    }
}

#[test]
fn home_artwork_yields_to_controls_and_messages() {
    testing_backend();
    let ui = AppWindow::new().unwrap();
    crate::app::brand::connect(&ui, None);
    let home = Screen {
        home: true,
        ..Default::default()
    };
    ui.set_screen(home);
    ui.window().set_size(LogicalSize::new(1060., 690.));
    ui.show().unwrap();
    assert_eq!(ui.get_app_icon().size().width, 256);

    // Sample the rendered header and the space left of the action panel.
    // Neither region contains buttons or game data at this window size.
    let painted = |color: [u8; 3], mascot: bool| {
        draw(&ui);
        inside(&ui, "Open game");
        let image = ui.window().take_snapshot().unwrap();
        let mut mark = 0;
        let mut shell = 0;
        for (y, row) in image.as_slice().chunks(image.width() as usize).enumerate() {
            for pixel in &row[..360] {
                if y < 72 && [pixel.r, pixel.g, pixel.b] == color {
                    mark += 1;
                }
                if y > 120 && pixel.r > 190 && pixel.g < 100 && pixel.b < 100 {
                    shell += 1;
                }
            }
        }
        assert!(mark > 100, "missing header color {color:?}");
        assert_eq!(shell > 500, mascot);
    };
    let theme = ui.global::<Theme>();
    theme.set_dark(false);
    painted([0xe7, 0x35, 0x25], true);
    theme.set_dark(true);
    let dark = [0xff, 0x58, 0x42];
    painted(dark, true);
    ui.set_settings_warning("Check settings".into());
    painted(dark, false);
    ui.set_settings_warning("".into());
    ui.set_recent_games(ModelRc::new(VecModel::from(vec![RecentGame {
        label: "Recent".into(),
        found: true,
        ..Default::default()
    }])));
    painted(dark, false);
    ui.set_recent_games(ModelRc::default());
    theme.set_high_contrast(true);
    painted([255, 255, 255], false);
    theme.set_high_contrast(false);
    ui.window().set_size(LogicalSize::new(420., 400.));
    draw(&ui);
    inside(&ui, "Open game");
    inside(&ui, "Game setup…");
    // Stacked actions need the compact header to leave room for more rows.
    let stage = ElementHandle::find_by_element_id(&ui, "AppWindow::stage")
        .next()
        .unwrap();
    assert!(stage.absolute_position().y <= 62.);
    let action = button(&ui, "Open game");
    assert!(action.size().width > 300. && action.absolute_position().x < 60.);
}

#[test]
fn compact_home_reveals_each_action_including_the_return_from_reports() {
    let ui = compact();
    ui.set_text_size(56.);
    ui.set_report(ReportView {
        step: ReportStep::Preview,
        ..Default::default()
    });
    ui.set_screen(Screen {
        home: true,
        ..Default::default()
    });
    ui.show().unwrap();
    draw(&ui);
    ui.set_report(ReportView {
        return_focus: true,
        ..Default::default()
    });
    draw(&ui);
    let list = ElementHandle::find_by_element_id(&ui, "AppWindow::home")
        .next()
        .unwrap();
    let check = |name| {
        let action = button(&ui, name);
        let offset = slint::LogicalPosition::new(
            action.absolute_position().x - list.absolute_position().x,
            action.absolute_position().y - list.absolute_position().y,
        );
        assert!(
            offset.x >= -1.
                && offset.x + action.size().width <= list.size().width + 1.
                && offset.y >= -1.
                && offset.y + action.size().height <= list.size().height + 1.,
            "{name} at {offset:?} {:?} in {:?}",
            action.size(),
            list.size()
        );
    };
    for name in [
        "Diagnostics…",
        "Check for updates",
        "Open game",
        "Game setup…",
        "Games folder…",
        "Play with another player…",
        "Gamepads…",
        "Controls…",
        "Diagnostics…",
    ] {
        draw(&ui);
        check(name);
        keystroke(&ui, Key::Tab);
    }
    ui.hide().unwrap();
}

#[test]
fn hidden_home_button_in_a_nested_layout_needs_a_second_press() {
    let ui = compact();
    ui.set_screen(Screen {
        home: true,
        status: "Explanation\n".repeat(14).into(),
        ..Default::default()
    });
    let requests = Rc::new(RefCell::new(Vec::new()));
    let seen = requests.clone();
    ui.on_request(move |intent| seen.borrow_mut().push(intent));
    ui.show().unwrap();
    draw(&ui);
    let list = ElementHandle::find_by_element_id(&ui, "AppWindow::home")
        .next()
        .unwrap();
    let action = button(&ui, "Open game");
    wheel(&ui, &list, false, 100_000.);
    let top = || action.absolute_position().y - list.absolute_position().y;
    assert!(top() > list.size().height, "still visible at {}", top());
    keystroke(&ui, Key::Return);
    assert!(requests.borrow().is_empty());
    assert!(
        top() >= -1. && top() + action.size().height <= list.size().height + 1.,
        "after reveal {}",
        top()
    );
    keystroke(&ui, Key::Return);
    assert_eq!(requests.take(), [Intent::OpenGame]);
    ui.hide().unwrap();
}

#[test]
fn a_hidden_key_mapping_cannot_begin_capture() {
    let ui = compact();
    ui.set_text_size(20.);
    ui.set_screen(Screen {
        paused: true,
        ..Default::default()
    });
    ui.set_keyboard(KeyboardView {
        showing: true,
        readable: true,
        key: "keyboard".into(),
        keys: ModelRc::new(VecModel::from(vec![slint::SharedString::from("F"); 19])),
        ..Default::default()
    });
    let requests = Rc::new(RefCell::new(Vec::new()));
    let seen = requests.clone();
    ui.on_keyboard_action(move |action, row, _| seen.borrow_mut().push((action, row)));
    ui.show().unwrap();
    draw(&ui);
    let list = ElementHandle::find_by_element_id(&ui, "KeyboardPanel::scroll")
        .next()
        .unwrap();
    // Past the two one-handed layouts to the first key.
    for _ in 0..3 {
        keystroke(&ui, Key::Tab);
    }
    let label = "Stick left · F";
    within_scroll(&ui, "KeyboardPanel", label);
    let row = button(&ui, label);
    wheel(&ui, &list, true, -100_000.);
    assert!(row.absolute_position().y + row.size().height <= list.absolute_position().y);
    keystroke(&ui, Key::Space);
    assert!(requests.borrow().is_empty());
    within_scroll(&ui, "KeyboardPanel", label);
    keystroke(&ui, Key::Space);
    assert_eq!(requests.take(), [(KeyboardAction::Choose, 0)]);
    ui.hide().unwrap();
}

#[test]
fn a_saved_layout_keeps_focus_on_its_button() {
    let ui = compact();
    ui.set_screen(Screen {
        paused: true,
        ..Default::default()
    });
    let mut view = KeyboardView {
        showing: true,
        readable: true,
        key: "keyboard".into(),
        keys: ModelRc::new(VecModel::from(vec![slint::SharedString::from("F"); 19])),
        ..Default::default()
    };
    ui.set_keyboard(view.clone());
    let requests = Rc::new(RefCell::new(Vec::new()));
    let seen = requests.clone();
    ui.on_keyboard_action(move |action, row, _| seen.borrow_mut().push((action, row)));
    ui.show().unwrap();
    draw(&ui);
    for (tabs, action, layout, status) in [
        (1, KeyboardAction::LeftHand, 1, KeyboardStatus::LeftHand),
        (2, KeyboardAction::RightHand, 2, KeyboardStatus::RightHand),
    ] {
        for _ in 0..tabs {
            keystroke(&ui, Key::Tab);
        }
        keystroke(&ui, Key::Space);
        assert_eq!(requests.take(), [(action, 0)]);
        view.status = KeyboardStatus::Saving;
        view.layout = layout;
        ui.set_keyboard(view.clone());
        draw(&ui);
        view.status = status;
        view.layout = 0;
        ui.set_keyboard(view.clone());
        draw(&ui);
        // A second press repeats the layout, never Reset all keys.
        keystroke(&ui, Key::Space);
        assert_eq!(requests.take(), [(action, 0)]);
        // A screen reader hears the result on the focused button.
        let hand = if layout == 1 {
            "Left-hand keys"
        } else {
            "Right-hand keys"
        };
        assert!(
            button(&ui, hand)
                .accessible_description()
                .unwrap()
                .contains("keys set")
        );
        // A failed save is announced on the same focused row.
        view.status = KeyboardStatus::Failed;
        ui.set_keyboard(view.clone());
        draw(&ui);
        assert!(
            button(&ui, hand)
                .accessible_description()
                .unwrap()
                .contains("Couldn’t save")
        );
        keystroke(&ui, Key::Space);
        assert_eq!(requests.take(), [(action, 0)]);
        // Leave focus at the top of the panel for the next hand.
        view.status = KeyboardStatus::Ready;
        ui.set_keyboard(KeyboardView::default());
        draw(&ui);
        ui.set_keyboard(view.clone());
        draw(&ui);
    }
    ui.hide().unwrap();
}

#[test]
fn scrolling_the_gamepad_list_cannot_activate_a_hidden_assignment() {
    check_gamepad(false);
}

#[test]
fn paging_the_gamepad_list_cannot_activate_a_hidden_assignment() {
    check_gamepad(true);
}

fn assignments(ui: &AppWindow) -> Rc<RefCell<Vec<(GamepadAction, i32)>>> {
    ui.set_screen(Screen {
        paused: true,
        ..Default::default()
    });
    ui.set_gamepads(GamepadView {
        showing: true,
        key: "17".into(),
        page: GamepadPage::Assignments,
        focus_row: -1,
        selected: -1,
        reconnect: -1,
        devices: std::array::from_fn::<_, 4, _>(|_| GamepadDevice::default()).into(),
        commands: ModelRc::new(VecModel::from(
            (0..4)
                .map(|index| GamepadCommand {
                    action: GamepadAction::Edit,
                    index,
                    key: "17".into(),
                })
                .collect::<Vec<_>>(),
        )),
        ..Default::default()
    });
    let requests = Rc::new(RefCell::new(Vec::new()));
    let seen = requests.clone();
    ui.on_gamepad_command(move |command| seen.borrow_mut().push((command.action, command.index)));
    ui.show().unwrap();
    draw(ui);
    requests
}

#[test]
fn gamepad_navigation_and_activation_in_one_batch_uses_the_new_visible_assignment() {
    let ui = compact();
    ui.set_text_size(16.);
    ui.window().set_size(LogicalSize::new(860., 740.));
    let requests = assignments(&ui);
    within_scroll(&ui, "GamepadPanel", "Controller 1 controls");
    app::menu::navigate(
        &ui,
        Phase::Paused,
        Pending::None,
        vec![MenuCommand::Next, MenuCommand::Activate],
    );
    assert_eq!(requests.take(), [(GamepadAction::Edit, 0)]);
    ui.hide().unwrap();
}

fn check_gamepad(paging: bool) {
    let ui = compact();
    ui.set_text_size(24.);
    let requests = assignments(&ui);
    let list = ElementHandle::find_by_element_id(&ui, "GamepadPanel::scroll")
        .next()
        .unwrap();
    keystroke(&ui, Key::Tab);
    draw(&ui);
    let label = "Controller 1 controls";
    let row = button(&ui, label);
    let top = || row.absolute_position().y - list.absolute_position().y;
    assert!(top() >= -1.);
    if paging {
        for _ in 0..4 {
            keystroke(&ui, Key::PageDown);
        }
    } else {
        wheel(&ui, &list, true, -100_000.);
    }
    assert!(
        top() + row.size().height <= 0.,
        "not hidden at {} + {}",
        top(),
        row.size().height
    );
    let activate = || {
        app::menu::navigate(
            &ui,
            Phase::Paused,
            Pending::None,
            vec![MenuCommand::Activate],
        );
        draw(&ui);
    };
    activate();
    assert!(
        requests.borrow().is_empty(),
        "activated a hidden gamepad command"
    );
    assert!(top() >= -1. && top() < list.size().height);

    // Returning to the same assignment cannot revive a previous press.
    let start = top();
    ui.window().dispatch_event(WindowEvent::KeyPressed {
        text: Key::Space.into(),
    });
    wheel(&ui, &list, false, -100_000.);
    assert!(top() + row.size().height <= 0.);
    wheel(&ui, &list, false, start - top());
    assert!(
        (top() - start).abs() <= 1.,
        "expected {start}, got {}",
        top()
    );
    ui.window().dispatch_event(WindowEvent::KeyReleased {
        text: Key::Space.into(),
    });
    assert!(requests.borrow().is_empty());
    activate();
    assert_eq!(requests.take(), [(GamepadAction::Edit, 0)]);
    ui.hide().unwrap();
}

#[test]
fn a_hotkey_result_is_announced_once_and_the_menu_keeps_focus() {
    use i_slint_backend_testing::{AccessibleLiveness, ElementRoot};

    testing_backend();
    let ui = AppWindow::new().unwrap();
    ui.window().set_size(LogicalSize::new(1060., 690.));
    let paused = Screen {
        paused: true,
        can_resume: true,
        ..Default::default()
    };
    ui.set_screen(paused.clone());
    let menu = ProgressView {
        focus: Intent::Resume,
        ready: true,
        ..Default::default()
    };
    ui.set_progress(menu.clone());
    let requests = Rc::new(RefCell::new(Vec::new()));
    let seen = requests.clone();
    ui.on_request(move |intent| seen.borrow_mut().push(intent));
    ui.show().unwrap();
    draw(&ui);
    let announcers = |ui: &AppWindow, text: &str| {
        ElementHandle::find_by_accessible_label(ui, text)
            .filter(|e| e.accessible_live_region() == Some(AccessibleLiveness::Polite))
            .collect::<Vec<_>>()
    };
    keystroke(&ui, Key::Tab);
    keystroke(&ui, Key::Space);
    assert_eq!(requests.take(), [Intent::Fullscreen]);
    assert!(announcers(&ui, "State saved").is_empty());

    // A quick save from the menu: the rows wait, then the result arrives.
    let result = |odd| Screen {
        told: "State saved".into(),
        told_odd: odd,
        ..paused.clone()
    };
    for (focus, kept) in [
        (Intent::QuickSave, Intent::Fullscreen),
        (Intent::Resume, Intent::Resume),
    ] {
        ui.set_progress(ProgressView {
            focus,
            ..menu.clone()
        });
        ui.set_screen(Screen {
            waiting: true,
            ..result(false)
        });
        draw(&ui);
        ui.set_screen(result(false));
        draw(&ui);
        keystroke(&ui, Key::Space);
        // Only the Resume preference moves focus back to Resume.
        assert_eq!(requests.take(), [kept]);
        if kept == Intent::Resume {
            keystroke(&ui, Key::Tab);
        }
    }

    // One announcer speaks the result. Repeating it replaces the announcer,
    // so a screen reader hears it again; an unchanged screen says nothing.
    let first = announcers(&ui, "State saved");
    assert_eq!(first.len(), 1);
    ui.set_screen(result(false));
    draw(&ui);
    assert!(first[0].is_valid());
    ui.set_screen(result(true));
    draw(&ui);
    let second = announcers(&ui, "State saved");
    assert_eq!(second.len(), 1);
    assert!(!first[0].is_valid());
    // The result over the game is the same announcer, not a second voice.
    ui.set_screen(Screen {
        playing: true,
        notice: "State saved".into(),
        told: "State saved".into(),
        told_odd: true,
        ..Default::default()
    });
    draw(&ui);
    assert!(second[0].is_valid());
    assert_eq!(announcers(&ui, "State saved").len(), 1);
    // The notice over the game is drawn text, never a second live region.
    let live = ui
        .root_element()
        .query_descendants()
        .match_predicate(|e| {
            e.accessible_live_region()
                .is_some_and(|live| live != AccessibleLiveness::Off)
        })
        .find_all();
    assert_eq!(live.len(), 1);
}

#[test]
fn compact_games_folder_reveals_each_action() {
    testing_backend();
    for size in [22., 35., 56.] {
        let ui = AppWindow::new().unwrap();
        ui.window().set_size(LogicalSize::new(420., 400.));
        ui.set_text_size(size);
        ui.set_screen(Screen {
            home: true,
            ..Default::default()
        });
        ui.set_library_games(ModelRc::new(VecModel::from(vec![
            StandardListViewItem::from("Alpha.z64"),
            StandardListViewItem::from("Beta.z64"),
        ])));
        ui.set_library(crate::LibraryView {
            showing: true,
            folder: "/media/drive/Games".into(),
            key: "1".into(),
            status: crate::LibraryStatus::Unreachable,
            selected: -1,
            ..Default::default()
        });
        ui.show().unwrap();
        draw(&ui);
        draw(&ui);
        // Ctrl+F shows the search wherever the panel is scrolled to.
        for event in [
            WindowEvent::KeyPressed {
                text: Key::Control.into(),
            },
            WindowEvent::KeyPressed { text: "f".into() },
            WindowEvent::KeyReleased { text: "f".into() },
            WindowEvent::KeyReleased {
                text: Key::Control.into(),
            },
        ] {
            ui.window().dispatch_event(event);
        }
        draw(&ui);
        within_scroll(&ui, "LibraryPanel", "Search games");
        // The list can open a game only when its row is in view.
        keystroke(&ui, Key::DownArrow);
        draw(&ui);
        let row = ElementHandle::find_by_accessible_label(&ui, "1 of 2. Alpha.z64")
            .next()
            .unwrap();
        assert_eq!(row.accessible_item_selected(), Some(true));
        keystroke(&ui, Key::Tab);
        for name in [
            "Add picture…",
            "Done",
            "Choose folder…",
            "Check again",
            "Add favorite",
            "Open selected game",
        ] {
            draw(&ui);
            within_scroll(&ui, "LibraryPanel", name);
            assert_eq!(button(&ui, name).accessible_enabled(), Some(true), "{name}");
            keystroke(&ui, Key::Tab);
        }

        // Enter on a list that was scrolled away shows it before it opens.
        let opened = std::rc::Rc::new(std::cell::Cell::new(0));
        let count = opened.clone();
        ui.on_library_action(move |action, row, _| {
            assert_eq!((action, row), (crate::LibraryAction::Open, 0));
            count.set(count.get() + 1);
        });
        for _ in 0..7 {
            keystroke(&ui, Key::Backtab);
            draw(&ui);
        }
        let list = ElementHandle::find_by_element_id(&ui, "LibraryPanel::scroll")
            .next()
            .unwrap();
        ui.window().dispatch_event(WindowEvent::PointerScrolled {
            position: slint::LogicalPosition::new(
                list.absolute_position().x + 5.,
                list.absolute_position().y + 5.,
            ),
            delta_x: 0.,
            delta_y: 4000.,
        });
        draw(&ui);
        keystroke(&ui, Key::Return);
        draw(&ui);
        // With small text, the font decides if any of the row stays in view.
        let first = opened.get();
        assert!(first == 0 || first == 1 && size == 22., "{first} at {size}");
        keystroke(&ui, Key::Return);
        assert_eq!(opened.get(), first + 1, "{size}");
        ui.hide().unwrap();
    }
}

#[test]
fn compact_folder_choice_reveals_each_action() {
    testing_backend();
    for (size, files) in [
        (22., false),
        (35., false),
        (56., false),
        (22., true),
        (56., true),
    ] {
        let ui = AppWindow::new().unwrap();
        ui.window().set_size(LogicalSize::new(420., 400.));
        ui.set_text_size(size);
        ui.set_screen(Screen {
            home: true,
            ..Default::default()
        });
        ui.set_folder_rows(ModelRc::new(VecModel::from(vec![
            StandardListViewItem::from("Alpha"),
            StandardListViewItem::from("Beta"),
        ])));
        ui.set_library(crate::LibraryView {
            showing: true,
            ..Default::default()
        });
        ui.set_folders(crate::FolderView {
            showing: true,
            folder: "/run/media/deck/A long name/Games".into(),
            title: "Choose the game this patch is for".into(),
            files,
            count: 12,
            status: crate::FolderStatus::Ready,
            key: "1".into(),
            ..Default::default()
        });
        ui.show().unwrap();
        draw(&ui);
        draw(&ui);
        keystroke(&ui, Key::DownArrow);
        draw(&ui);
        let row = ElementHandle::find_by_accessible_label(&ui, "2 of 2. Beta")
            .next()
            .unwrap();
        assert_eq!(row.accessible_item_selected(), Some(true), "{size}");
        for name in ["Cancel", "Other places", "Up one folder"]
            .into_iter()
            .chain((!files).then_some("Use this folder"))
        {
            keystroke(&ui, Key::Tab);
            draw(&ui);
            within_scroll(&ui, "FolderPanel", name);
        }
        ui.hide().unwrap();
    }
}

#[test]
fn new_games_do_not_scroll_the_list_away_from_the_reader() {
    testing_backend();
    let ui = AppWindow::new().unwrap();
    ui.window().set_size(LogicalSize::new(1060., 690.));
    ui.set_screen(Screen {
        home: true,
        ..Default::default()
    });
    let rows = |count: usize| {
        ModelRc::new(VecModel::from(
            (0..count)
                .map(|row| StandardListViewItem::from(slint::format!("{row}.z64")))
                .collect::<Vec<_>>(),
        ))
    };
    let view = crate::LibraryView {
        showing: true,
        folder: "/games".into(),
        key: "1".into(),
        selected: -1,
        ..Default::default()
    };
    ui.set_library_games(rows(40));
    ui.set_library(view.clone());
    ui.show().unwrap();
    draw(&ui);
    keystroke(&ui, Key::DownArrow);
    draw(&ui);
    let shown = |label: &str| ElementHandle::find_by_accessible_label(&ui, label).next();
    assert!(shown("1 of 40. 0.z64").is_some());
    let list = ElementHandle::find_by_element_id(&ui, "LibraryPanel::list")
        .next()
        .unwrap();
    wheel(&ui, &list, false, -500.);
    draw(&ui);
    assert!(shown("1 of 40. 0.z64").is_none());
    let before = shown("15 of 40. 14.z64").unwrap().absolute_position();
    ui.set_library_games(rows(41));
    ui.set_library(crate::LibraryView {
        key: "2".into(),
        selected: 0,
        ..view
    });
    draw(&ui);
    draw(&ui);
    let after = shown("15 of 41. 14.z64").unwrap().absolute_position();
    assert!((after.y - before.y).abs() < 1., "{before:?} {after:?}");
    // The first press goes back to the selected game, and opens nothing.
    assert_eq!(
        button(&ui, "Open selected game").accessible_enabled(),
        Some(false)
    );
    keystroke(&ui, Key::DownArrow);
    draw(&ui);
    let row = shown("1 of 41. 0.z64").unwrap();
    assert_eq!(row.accessible_item_selected(), Some(true));

    // A selected row that was in view stays in view as rows sort in.
    ui.set_library_games(rows(80));
    let show = |key: &str, selected| {
        ui.set_library(crate::LibraryView {
            key: key.into(),
            selected,
            ..ui.get_library()
        });
        draw(&ui);
        draw(&ui);
        assert_eq!(
            button(&ui, "Open selected game").accessible_enabled(),
            Some(true),
            "{key}"
        );
    };
    show("3", 12);
    show("4", 60);

    // So does the last game when the panel opens again.
    let view = ui.get_library();
    ui.set_library(crate::LibraryView::default());
    draw(&ui);
    ui.set_library(crate::LibraryView {
        key: "5".into(),
        selected: -1,
        ..view
    });
    draw(&ui);
    show("6", 60);

    // Also when the first rows arrive before the panel does.
    let view = ui.get_library();
    ui.set_library(crate::LibraryView::default());
    draw(&ui);
    ui.set_library(view);
    draw(&ui);
    draw(&ui);
    assert_eq!(
        button(&ui, "Open selected game").accessible_enabled(),
        Some(true)
    );

    // Enter on a row that was scrolled away shows it. The next one opens it.
    let opened = std::rc::Rc::new(std::cell::Cell::new(0));
    let count = opened.clone();
    ui.on_library_action(move |_, row, _| {
        assert_eq!(row, 60);
        count.set(count.get() + 1);
    });
    let list = ElementHandle::find_by_element_id(&ui, "LibraryPanel::list")
        .next()
        .unwrap();
    wheel(&ui, &list, false, 1500.);
    draw(&ui);
    assert!(shown("61 of 80. 60.z64").is_none());
    keystroke(&ui, Key::Return);
    draw(&ui);
    assert!(shown("61 of 80. 60.z64").is_some());
    assert_eq!(opened.get(), 0);
    keystroke(&ui, Key::Return);
    assert_eq!(opened.get(), 1);

    // A search that hides the selected game starts at its first match.
    let field = ElementHandle::find_by_accessible_label(&ui, "Search games")
        .next()
        .unwrap();
    let window = ui.as_weak();
    let results = rows(40);
    ui.on_library_search(move |_| {
        let ui = window.unwrap();
        ui.set_library_games(results.clone());
        ui.set_library(crate::LibraryView {
            key: "7".into(),
            selected: -1,
            searching: true,
            ..ui.get_library()
        });
    });
    field.set_accessible_value("z");
    draw(&ui);
    draw(&ui);
    let first = shown("1 of 40. 0.z64").unwrap();
    assert!(first.absolute_position().y >= list.absolute_position().y - 1.);
    ui.hide().unwrap();
}

#[test]
fn a_double_click_opens_a_game_in_either_list() {
    testing_backend();
    let ui = AppWindow::new().unwrap();
    ui.window().set_size(LogicalSize::new(1060., 690.));
    let games = ModelRc::new(VecModel::from(vec![
        StandardListViewItem::from("Alpha.z64"),
        StandardListViewItem::from("Beta.z64"),
    ]));
    let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = opened.clone();
    ui.on_library_action(move |action, row, key| seen.borrow_mut().push((action, row, key)));
    let seen = opened.clone();
    ui.on_choose(move |key, row| {
        seen.borrow_mut()
            .push((crate::LibraryAction::Open, row, key))
    });
    let double_click = || {
        draw(&ui);
        draw(&ui);
        let row = ElementHandle::find_by_accessible_label(&ui, "2 of 2. Beta.z64")
            .next()
            .unwrap();
        let position = slint::LogicalPosition::new(
            row.absolute_position().x + 40.,
            row.absolute_position().y + row.size().height / 2.,
        );
        let button = slint::platform::PointerEventButton::Left;
        for _ in 0..2 {
            ui.window()
                .dispatch_event(WindowEvent::PointerPressed { position, button });
            ui.window()
                .dispatch_event(WindowEvent::PointerReleased { position, button });
            i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(60));
        }
    };
    ui.set_library_games(games.clone());
    ui.set_library(crate::LibraryView {
        showing: true,
        folder: "/games".into(),
        key: "1".into(),
        selected: -1,
        ..Default::default()
    });
    ui.set_screen(Screen {
        home: true,
        ..Default::default()
    });
    ui.show().unwrap();
    double_click();
    assert_eq!(opened.take(), [(crate::LibraryAction::Open, 1, "1".into())]);

    ui.set_library(crate::LibraryView::default());
    ui.set_members(games);
    ui.set_archive_key("2".into());
    ui.set_screen(Screen {
        home: true,
        waiting: true,
        choosing: true,
        ..Default::default()
    });
    double_click();
    assert_eq!(opened.take(), [(crate::LibraryAction::Open, 1, "2".into())]);
    ui.hide().unwrap();
}

#[test]
fn the_search_cursor_stays_in_view() {
    testing_backend();
    let ui = AppWindow::new().unwrap();
    ui.window().set_size(LogicalSize::new(640., 480.));
    ui.set_screen(Screen {
        home: true,
        ..Default::default()
    });
    ui.set_library(crate::LibraryView {
        showing: true,
        folder: "/games".into(),
        selected: -1,
        ..Default::default()
    });
    ui.show().unwrap();
    ui.window()
        .dispatch_event(WindowEvent::WindowActiveChanged(true));
    draw(&ui);
    let field = ElementHandle::find_by_accessible_label(&ui, "Search games")
        .next()
        .unwrap();
    // The cursor is what blinks.
    let blinking = || {
        let shot = || {
            i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(200));
            ui.window().take_snapshot().unwrap()
        };
        let first = shot();
        (0..6).any(|_| shot().as_slice() != first.as_slice())
    };
    draw(&ui);
    assert!(!blinking(), "another control has focus");
    for rtl in [false, true] {
        ui.global::<Theme>().set_rtl(rtl);
        for text in ["", "abc", &"a long name ".repeat(12)] {
            field.set_accessible_value(text);
            draw(&ui);
            // Click where the text is not, unless it fills the field.
            let (at, size) = (field.absolute_position(), field.size());
            let position = slint::LogicalPosition::new(
                at.x + size.width * if rtl { 0.2 } else { 0.8 },
                at.y + size.height / 2.,
            );
            let button = slint::platform::PointerEventButton::Left;
            ui.window()
                .dispatch_event(WindowEvent::PointerPressed { position, button });
            ui.window()
                .dispatch_event(WindowEvent::PointerReleased { position, button });
            for end in [Key::Home, Key::End] {
                keystroke(&ui, end);
                draw(&ui);
                assert!(blinking(), "right to left: {rtl}, {} letters", text.len());
            }
        }
    }
    ui.hide().unwrap();
}

#[test]
fn the_picture_says_how_far_back_rewind_is() {
    testing_backend();
    let ui = AppWindow::new().unwrap();
    ui.window().set_size(LogicalSize::new(1060., 690.));
    ui.show().unwrap();
    // While it is held, the picture says how far back play is.
    use crate::Rewinding::*;
    for (rewinding, label) in [
        (Back, "Rewind 12 s."),
        (Off, "Rewind is off. Turn it on in the pause menu."),
        (Oldest, "Rewind 12 s. This is as far back as it goes."),
        (
            Progress,
            "Rewind 12 s. Can’t go back past the last save or Pak change.",
        ),
        (Failed, "Rewind 12 s. Couldn’t go back further."),
    ] {
        ui.set_screen(Screen {
            playing: true,
            rewinding,
            rewound: 12,
            slow_motion: true,
            ..Default::default()
        });
        draw(&ui);
        assert!(
            ElementHandle::find_by_accessible_label(&ui, label)
                .next()
                .is_some(),
            "{label}"
        );
    }
}

#[test]
fn repeated_setting_changes_stay_on_their_row() {
    testing_backend();
    let ui = AppWindow::new().unwrap();
    ui.window().set_size(LogicalSize::new(1060., 690.));
    let paused = Screen {
        paused: true,
        can_resume: true,
        speed_editable: true,
        display_editable: true,
        ..Default::default()
    };
    ui.set_screen(paused.clone());
    ui.set_progress(ProgressView {
        focus: Intent::Resume,
        ready: true,
        ..Default::default()
    });
    let requests = Rc::new(RefCell::new(Vec::new()));
    let seen = requests.clone();
    ui.on_request(move |intent| seen.borrow_mut().push(intent));
    ui.show().unwrap();
    draw(&ui);
    let show = |settings, focus| {
        ui.set_progress(ProgressView {
            settings,
            focus,
            ready: true,
            ..Default::default()
        });
        draw(&ui);
        // Scrolling to the focused row takes another frame.
        draw(&ui);
    };
    use crate::SettingsPage as Page;
    for (page, rows) in [
        (
            Page::Speed,
            &[
                Intent::FastLimit,
                Intent::SlowSpeed,
                Intent::FastAudio,
                Intent::Rewind,
            ][..],
        ),
        (
            Page::Picture,
            &[
                Intent::PictureScope,
                Intent::PictureSize,
                Intent::PictureCrop,
                Intent::PictureScaling,
                Intent::PictureLines,
                Intent::PictureFlashing,
            ],
        ),
    ] {
        // A page starts on its first row.
        show(page, rows[0]);
        for &row in rows {
            for _ in 0..2 {
                keystroke(&ui, Key::Space);
                assert_eq!(requests.take(), [row]);
                // Saving disables the whole page, then returns it.
                show(page, row);
                ui.set_screen(Screen {
                    waiting: true,
                    speed_editable: false,
                    ..paused.clone()
                });
                draw(&ui);
                ui.set_screen(paused.clone());
                draw(&ui);
            }
            keystroke(&ui, Key::Tab);
        }
        // Back comes after the last row. It returns to the row that opened
        // the page.
        keystroke(&ui, Key::Space);
        assert_eq!(requests.take(), [Intent::Back]);
        let opener = if page == Page::Speed {
            Intent::Speed
        } else {
            Intent::Picture
        };
        show(Page::None, opener);
        keystroke(&ui, Key::Space);
        assert_eq!(requests.take(), [opener]);
    }
    show(Page::Picture, Intent::PictureScope);
    // The rows say each choice.
    use crate::{PictureScope as Scope, PictureSize as Size, TelevisionLines as Lines};
    let choices = [
        (
            (true, Lines::Strong, true, 4, Size::Whole, Scope::ThisGame),
            ["On", "Strong", "Sharp", "4%", "Whole multiple", "This game"],
        ),
        (
            (false, Lines::Off, false, 0, Size::Fit, Scope::EveryGame),
            ["Off", "Off", "Smooth", "Off", "Fit", "Every game"],
        ),
        (
            (
                false,
                Lines::Light,
                false,
                0,
                Size::Stretch,
                Scope::Unreadable,
            ),
            [
                "Off",
                "Light",
                "Smooth",
                "Off",
                "Stretch",
                "Couldn’t read this game’s",
            ],
        ),
    ];
    for ((soften_flashing, lines, sharp, crop, picture_size, picture_scope), values) in choices {
        ui.set_screen(Screen {
            soften_flashing,
            lines,
            sharp,
            crop,
            picture_size,
            picture_scope,
            ..paused.clone()
        });
        draw(&ui);
        let rows = [
            "Soften flashing",
            "Television lines",
            "Picture scaling",
            "Crop edges",
            "Picture size",
            "Picture settings",
        ];
        for (row, value) in rows.into_iter().zip(values) {
            let label = format!("{row} · {value}");
            let row = ElementHandle::find_by_accessible_label(&ui, &label).next();
            let row = row.unwrap_or_else(|| panic!("no {label}"));
            let usable = !label.contains("Couldn’t");
            assert_eq!(row.accessible_enabled(), Some(usable), "{label}");
        }
    }
    show(Page::Speed, Intent::FastLimit);
    for (rewind, label) in [(false, "Rewind · Off"), (true, "Rewind · Last 30 seconds")] {
        ui.set_screen(Screen {
            rewind,
            ..paused.clone()
        });
        draw(&ui);
        assert!(
            ElementHandle::find_by_accessible_label(&ui, label)
                .next()
                .is_some(),
            "{label}"
        );
    }
    // On the first page a setting keeps its row too.
    show(Page::None, Intent::Speed);
    keystroke(&ui, Key::Tab);
    for _ in 0..2 {
        keystroke(&ui, Key::Space);
        assert_eq!(requests.take(), [Intent::Background]);
        ui.set_screen(Screen {
            waiting: true,
            speed_editable: false,
            ..paused.clone()
        });
        show(Page::None, Intent::Background);
        ui.set_screen(paused.clone());
        draw(&ui);
    }
    for (background, label) in [
        (false, "In another window · Pause"),
        (true, "In another window · Keep playing"),
    ] {
        ui.set_screen(Screen {
            background,
            ..paused.clone()
        });
        draw(&ui);
        let row = ElementHandle::find_by_accessible_label(&ui, label).next();
        assert_eq!(row.unwrap().accessible_enabled(), Some(true), "{label}");
    }
    show(Page::Picture, Intent::PictureScope);
    // Without a readable shared file a game can still get its own settings.
    ui.set_screen(Screen {
        display_editable: false,
        ..paused.clone()
    });
    draw(&ui);
    for (label, usable) in [
        ("Picture settings · Every game", true),
        ("Picture size · Fit", false),
    ] {
        let row = ElementHandle::find_by_accessible_label(&ui, label).next();
        assert_eq!(row.unwrap().accessible_enabled(), Some(usable), "{label}");
    }
    ui.set_screen(paused.clone());
    draw(&ui);
    // A failed save returns to the first page and explains itself at the top
    // of the list, in view, even from a page that was scrolled to its end.
    let reason = "Couldn’t save the setting.";
    for (width, height, text, save_alert) in [
        // A save problem's row takes the focus.
        (1060., 690., 35., true),
        (420., 400., 14., true),
        (1060., 690., 14., false),
        (1060., 690., 35., false),
        (640., 480., 21., false),
        (420., 400., 14., false),
        (420., 400., 24., false),
    ] {
        ui.window().set_size(LogicalSize::new(width, height));
        ui.set_text_size(text);
        let paused = Screen {
            save_alert,
            ..paused.clone()
        };
        ui.set_screen(paused.clone());
        show(Page::Picture, Intent::PictureScope);
        for _ in 0..5 {
            keystroke(&ui, Key::Tab);
        }
        draw(&ui);
        keystroke(&ui, Key::Space);
        assert_eq!(requests.take(), [Intent::PictureFlashing]);
        ui.set_screen(Screen {
            waiting: true,
            speed_editable: false,
            display_editable: false,
            ..paused.clone()
        });
        draw(&ui);
        let focus = if save_alert {
            Intent::SaveDetails
        } else {
            Intent::Resume
        };
        ui.set_progress(ProgressView {
            focus,
            ready: true,
            ..Default::default()
        });
        ui.set_screen(Screen {
            status: reason.into(),
            ..paused.clone()
        });
        // Resume takes focus after the first pass, and the list follows it.
        draw(&ui);
        draw(&ui);
        let list = ElementHandle::find_by_element_id(&ui, "SessionPanel::scroll")
            .next()
            .unwrap();
        let message = ElementHandle::find_by_accessible_label(&ui, reason)
            .next()
            .unwrap_or_else(|| panic!("the reason is shown at {width}x{height}, {text}"));
        let top = message.absolute_position().y - list.absolute_position().y;
        assert!(
            top >= -1. && top + message.size().height <= list.size().height + 1.,
            "{width}x{height}, {text}: {top}"
        );
    }
    ui.window().set_size(LogicalSize::new(1060., 690.));
    ui.set_text_size(14.);
    draw(&ui);
    draw(&ui);
    keystroke(&ui, Key::Space);
    assert_eq!(requests.take(), [Intent::Resume]);
    ui.hide().unwrap();
}

#[test]
fn the_page_shows_the_picture_of_the_current_state() {
    let ui = compact();
    ui.window().set_size(LogicalSize::new(1060., 690.));
    ui.set_text_size(20.);
    ui.set_screen(Screen {
        paused: true,
        can_resume: true,
        ..Default::default()
    });
    let page = ProgressView {
        showing: true,
        slot: 2,
        slots: 5,
        ready: true,
        ..Default::default()
    };
    let picture = || {
        let mut buffer = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(320, 240);
        buffer.make_mut_bytes().fill(200);
        slint::Image::from_rgba8(buffer)
    };
    let requests = Rc::new(RefCell::new(Vec::new()));
    let seen = requests.clone();
    ui.on_request(move |intent| seen.borrow_mut().push(intent));
    let named = |label: &str| ElementHandle::find_by_accessible_label(&ui, label).next();
    ui.show().unwrap();
    // The page opens on Back. Tab goes round to its first row.
    ui.set_progress(page.clone());
    draw(&ui);
    keystroke(&ui, Key::Tab);
    let mut rows = Vec::new();
    for (has_state, image, label) in [
        (false, slint::Image::default(), "Empty"),
        (true, slint::Image::default(), "No picture"),
        (true, picture(), "Picture of the state in slot 2"),
    ] {
        ui.set_state_picture(image);
        ui.set_progress(ProgressView {
            has_state,
            saved: if has_state { "2026-12-26 07:00" } else { "" }.into(),
            ..page.clone()
        });
        draw(&ui);
        draw(&ui);
        let shown = named(label).unwrap_or_else(|| panic!("missing {label}"));
        let list = ElementHandle::find_by_element_id(&ui, "SessionPanel::scroll").next();
        assert!(shown.absolute_position().y >= list.unwrap().absolute_position().y);
        // The slot row doesn't move while going through the slots.
        let caption = if has_state {
            "State slot 2 of 5 · Saved 2026-12-26 07:00"
        } else {
            "State slot 2 of 5 · Empty"
        };
        within_scroll(&ui, "SessionPanel", caption);
        rows.push(button(&ui, caption).absolute_position().y);
        keystroke(&ui, Key::Space);
        assert_eq!(requests.take(), [Intent::StateSlot]);
    }
    assert!(rows.iter().all(|y| *y == rows[0]), "{rows:?}");
    // Replacing a state shows which one, and nothing else asks about it.
    for (question, shows) in [(Question::Replace, true), (Question::Restart, false)] {
        ui.set_progress(ProgressView {
            question,
            has_state: true,
            key: "1".into(),
            ..page.clone()
        });
        draw(&ui);
        draw(&ui);
        assert_eq!(named("Picture of the state in slot 2").is_some(), shows);
    }
    // The slot row stays in view when its date takes more lines.
    let page = ProgressView {
        focus: Intent::StateSlot,
        ..page
    };
    ui.set_text_size(35.);
    ui.set_progress(ProgressView {
        focus: Intent::Resume,
        ..Default::default()
    });
    draw(&ui);
    ui.set_progress(page.clone());
    draw(&ui);
    let saved = ProgressView {
        has_state: true,
        saved: "2026-12-26 07:00".into(),
        ..page
    };
    ui.set_progress(saved.clone());
    draw(&ui);
    draw(&ui);
    let caption = "State slot 2 of 5 · Saved 2026-12-26 07:00";
    within_scroll(&ui, "SessionPanel", caption);
    assert!(named("Picture of the state in slot 2").is_some());
    // A small window keeps its room for the rows.
    ui.set_progress(ProgressView::default());
    ui.window().set_size(LogicalSize::new(420., 400.));
    ui.set_text_size(20.);
    draw(&ui);
    ui.set_progress(ProgressView {
        focus: Intent::Back,
        ..saved
    });
    draw(&ui);
    keystroke(&ui, Key::Tab);
    assert!(named("Picture of the state in slot 2").is_none());
    within_scroll(&ui, "SessionPanel", caption);
    ui.hide().unwrap();
}

/// The page and its question both have the picture, or neither, so the row
/// that opened the question is in view after Cancel.
#[test]
fn cancel_returns_to_the_replace_row_in_view() {
    let ui = compact();
    ui.set_screen(Screen {
        paused: true,
        can_resume: true,
        ..Default::default()
    });
    let mut buffer = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(320, 240);
    buffer.make_mut_bytes().fill(200);
    ui.set_state_picture(slint::Image::from_rgba8(buffer));
    let requests = Rc::new(RefCell::new(Vec::new()));
    let seen = requests.clone();
    ui.on_request(move |intent| seen.borrow_mut().push(intent));
    ui.show().unwrap();
    let page = ProgressView {
        showing: true,
        focus: Intent::Capture,
        slot: 2,
        slots: 5,
        ready: true,
        has_state: true,
        saved: "2026-12-26 07:00".into(),
        ..Default::default()
    };
    let pictured = || {
        ElementHandle::find_by_accessible_label(&ui, "Picture of the state in slot 2")
            .next()
            .is_some()
    };
    let mut seen = [false; 2];
    for (width, text, heights) in [(700., 20., 400..=560), (900., 24., 400..=560)] {
        ui.set_text_size(text);
        for height in heights.step_by(20) {
            ui.set_progress(ProgressView::default());
            ui.window().set_size(LogicalSize::new(width, height as f32));
            draw(&ui);
            ui.set_progress(ProgressView {
                question: Question::Replace,
                key: "1".into(),
                ..page.clone()
            });
            draw(&ui);
            draw(&ui);
            let asked = pictured();
            ui.set_progress(page.clone());
            draw(&ui);
            draw(&ui);
            // The scrolled page can have its picture out of view.
            assert!(asked || !pictured(), "{width}x{height}");
            seen[usize::from(asked)] = true;
            within_scroll(&ui, "SessionPanel", "Replace state…");
            keystroke(&ui, Key::Space);
            assert_eq!(requests.take(), [Intent::Capture], "{width}x{height}");
        }
    }
    assert_eq!(seen, [true, true]);
    ui.hide().unwrap();
}

/// The result of an action stands above the rows and moves them. Its row
/// stays in view, and so does the result, wherever the picture fits.
#[test]
fn a_result_keeps_its_row_in_view() {
    let ui = compact();
    ui.set_screen(Screen {
        paused: true,
        can_resume: true,
        ..Default::default()
    });
    let requests = Rc::new(RefCell::new(Vec::new()));
    let seen = requests.clone();
    ui.on_request(move |intent| seen.borrow_mut().push(intent));
    ui.show().unwrap();
    let page = ProgressView {
        showing: true,
        slot: 2,
        slots: 5,
        ready: true,
        has_state: true,
        saved: "2026-12-26 07:00".into(),
        copies: true,
        undo: true,
        ..Default::default()
    };
    let results = [
        (Intent::Capture, 2, PointStatus::Captured, "State saved."),
        (
            Intent::Load,
            3,
            PointStatus::Loaded,
            "State loaded. Resume from the pause menu.",
        ),
        (
            Intent::Load,
            3,
            PointStatus::OtherVersion,
            "Another version of Pinch64 saved this state, so it can’t load here. Your current game was kept.",
        ),
        (
            Intent::UndoLoad,
            4,
            PointStatus::Undone,
            "Load undone. Resume from the pause menu.",
        ),
    ];
    for (width, text, heights) in [(960., 14., 500..=640), (700., 20., 520..=660)] {
        ui.set_text_size(text);
        for height in heights.step_by(20) {
            ui.window().set_size(LogicalSize::new(width, height as f32));
            for (focus, tabs, status, message) in results {
                ui.set_progress(ProgressView::default());
                draw(&ui);
                ui.set_progress(page.clone());
                draw(&ui);
                (0..tabs).for_each(|_| keystroke(&ui, Key::Tab));
                keystroke(&ui, Key::Space);
                assert_eq!(requests.take(), [focus], "{width}x{height}");
                // The worker takes the request, and then has its result.
                let mut screen = ui.get_screen();
                screen.waiting = true;
                ui.set_screen(screen.clone());
                ui.set_progress(ProgressView {
                    focus,
                    copies: false,
                    ..page.clone()
                });
                draw(&ui);
                screen.waiting = false;
                ui.set_screen(screen);
                ui.set_progress(ProgressView {
                    focus,
                    status,
                    ..page.clone()
                });
                draw(&ui);
                draw(&ui);
                let list = ElementHandle::find_by_element_id(&ui, "SessionPanel::scroll")
                    .next()
                    .unwrap();
                let shown = ElementHandle::find_by_accessible_label(&ui, message)
                    .next()
                    .unwrap_or_else(|| panic!("no {message} at {width}x{height}"));
                assert!(
                    shown.absolute_position().y >= list.absolute_position().y - 1.,
                    "{message} at {width}x{height}"
                );
                // One press acts, without scrolling first.
                keystroke(&ui, Key::Space);
                assert_eq!(requests.take(), [focus], "{width}x{height}");
            }
        }
    }
    ui.hide().unwrap();
}

/// A mouse can use rows far from the focused one. Text that comes or goes
/// above the focused row never moves the list back to it.
#[test]
fn a_row_scrolled_out_of_view_does_not_move_the_list() {
    let ui = compact();
    ui.window().set_size(LogicalSize::new(1060., 690.));
    ui.set_text_size(24.);
    ui.show().unwrap();
    let list = || {
        ElementHandle::find_by_element_id(&ui, "SessionPanel::scroll")
            .next()
            .unwrap()
    };
    let top = |label: &str| button(&ui, label).absolute_position().y;
    // Resume has the focus.
    let screen = |status: &str, pad_missing| Screen {
        paused: true,
        can_resume: true,
        volume: 90,
        status: status.into(),
        pad_missing,
        ..Default::default()
    };
    ui.set_progress(ProgressView {
        focus: Intent::Resume,
        ..Default::default()
    });
    for (before, after) in [
        (screen("Volume 90%", false), screen("", false)),
        (screen("", false), screen("", true)),
    ] {
        ui.set_screen(Screen::default());
        draw(&ui);
        ui.set_screen(before);
        draw(&ui);
        wheel(&ui, &list(), false, -2000.);
        within_scroll(&ui, "SessionPanel", "Speed and rewind…");
        ui.set_screen(after);
        draw(&ui);
        draw(&ui);
        within_scroll(&ui, "SessionPanel", "Speed and rewind…");
    }

    // On Game progress a row far down has the focus while the mouse goes
    // through the slots, whose labels differ in height.
    let page = |saved: &str| ProgressView {
        showing: true,
        focus: Intent::StateSlot,
        slot: 2,
        slots: 5,
        ready: true,
        has_state: !saved.is_empty(),
        saved: saved.into(),
        copies: true,
        ..Default::default()
    };
    ui.set_screen(screen("", false));
    ui.window().set_size(LogicalSize::new(640., 480.));
    ui.set_progress(ProgressView::default());
    draw(&ui);
    ui.set_progress(ProgressView {
        focus: Intent::Restart,
        ..page("")
    });
    draw(&ui);
    draw(&ui);
    wheel(&ui, &list(), false, 2000.);
    let empty = "State slot 2 of 5 · Empty";
    let saved = "State slot 2 of 5 · Saved 2026-12-26 07:00";
    let before = top(empty);
    ui.set_progress(page("2026-12-26 07:00"));
    draw(&ui);
    draw(&ui);
    assert_eq!(top(saved), before);
    ui.hide().unwrap();
}

#[test]
fn a_clicked_gamepad_row_keeps_keyboard_focus_after_it_changes() {
    use slint::platform::{PointerEventButton, WindowEvent};

    let ui = compact();
    ui.window().set_size(LogicalSize::new(1060., 690.));
    let page = |on: bool, key: &str| GamepadView {
        showing: true,
        page: GamepadPage::Home,
        key: key.into(),
        pause_on_disconnect: on,
        focus_row: if on { 0 } else { -1 },
        commands: ModelRc::new(VecModel::from(vec![GamepadCommand {
            key: key.into(),
            action: GamepadAction::TogglePause,
            index: 0,
        }])),
        ..Default::default()
    };
    let seen = Rc::new(RefCell::new(Vec::new()));
    let actions = seen.clone();
    let weak = ui.as_weak();
    // The player answers this row at once, inside the click.
    ui.on_gamepad_command(move |cmd| {
        actions.borrow_mut().push(cmd.action);
        if cmd.action == GamepadAction::TogglePause {
            weak.unwrap().set_gamepads(page(true, "2"));
        }
    });
    ui.set_screen(Screen {
        home: true,
        ..Default::default()
    });
    ui.show().unwrap();
    ui.set_gamepads(page(false, "1"));
    draw(&ui);
    let row = button(&ui, "Pause on disconnect · Off");
    let position = slint::LogicalPosition::new(
        row.absolute_position().x + 40.,
        row.absolute_position().y + row.size().height / 2.,
    );
    let button = PointerEventButton::Left;
    ui.window()
        .dispatch_event(WindowEvent::PointerPressed { position, button });
    ui.window()
        .dispatch_event(WindowEvent::PointerReleased { position, button });
    draw(&ui);
    keystroke(&ui, Key::Escape);
    assert_eq!(
        seen.take(),
        [GamepadAction::TogglePause, GamepadAction::Back]
    );
    ui.hide().unwrap();
}

/// The size of the drawn picture for each choice, window and source.
#[test]
fn picture_size_follows_the_choice_and_the_source_lines() {
    use crate::PictureSize::{Fit, Stretch, Whole};
    testing_backend();
    let ui = AppWindow::new().unwrap();
    ui.show().unwrap();
    let cropped = |size, crop, scale: f32, window: (f32, f32), source: (u32, u32)| {
        ui.window()
            .dispatch_event(slint::platform::WindowEvent::ScaleFactorChanged {
                scale_factor: scale,
            });
        ui.window().set_size(LogicalSize::new(window.0, window.1));
        ui.set_game_image(slint::Image::from_rgba8(slint::SharedPixelBuffer::new(
            source.0, source.1,
        )));
        // Fullscreen has no header, so the stage is the whole window.
        ui.set_screen(Screen {
            playing: true,
            full: true,
            picture_size: size,
            crop,
            ..Default::default()
        });
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(80));
        let picture = ElementHandle::find_by_element_id(&ui, "AppWindow::picture")
            .next()
            .unwrap();
        let (at, size) = (picture.absolute_position(), picture.size());
        [at.x, at.y, size.width, size.height].map(|v| (v * scale).round() as i32)
    };
    let shown = |size, scale, window, source| cropped(size, 0, scale, window, source);
    for (choice, window, source, expected) in [
        (Fit, (1920., 1080.), (640, 240), [240, 0, 1440, 1080]),
        (Fit, (900., 1000.), (640, 240), [0, 163, 900, 675]),
        (Stretch, (1920., 1080.), (640, 240), [0, 0, 1920, 1080]),
        (Whole, (1920., 1080.), (640, 240), [320, 60, 1280, 960]),
        // Two fields give the same size as one.
        (Whole, (1920., 1080.), (640, 480), [320, 60, 1280, 960]),
        // The width can be the limit, and PAL has more lines.
        (Whole, (900., 1000.), (640, 240), [130, 260, 640, 480]),
        (Whole, (1920., 1080.), (640, 288), [384, 108, 1152, 864]),
        (Whole, (420., 400.), (640, 480), [50, 80, 320, 240]),
        // Too small for one multiple.
        (Whole, (320., 210.), (640, 240), [20, 0, 280, 210]),
    ] {
        assert_eq!(
            shown(choice, 1., window, source),
            expected,
            "{choice:?} {window:?} {source:?}"
        );
    }
    // Multiples count screen pixels, not logical ones. Exact multiples stay
    // exact at scales that 32-bit floats can't represent.
    for (scale, window, lines, expected) in [
        (1.5, (1920., 1080.), 240, [320, 60, 1280, 960]),
        (1.8, (2560., 1440.), 240, [320, 0, 1920, 1440]),
        (1.8, (3840., 2160.), 240, [480, 0, 2880, 2160]),
        (1.4, (2560., 1440.), 288, [320, 0, 1920, 1440]),
        (1.25, (2304., 1728.), 288, [0, 0, 2304, 1728]),
        (1.75, (2560., 1600.), 240, [320, 80, 1920, 1440]),
    ] {
        let logical = (window.0 / scale, window.1 / scale);
        assert_eq!(
            shown(Whole, scale, logical, (640, lines)),
            expected,
            "{scale} {window:?} {lines}"
        );
    }
    // The cut picture fills the same space in its own shape. 4% of 240 lines
    // is 10 and of 640 columns 26, so 588 of 640 and 220 of 240 are left.
    for (choice, crop, window, source, expected) in [
        (Fit, 4, (1920., 1080.), (640, 240), [238, 0, 1443, 1080]),
        (Fit, 4, (900., 1000.), (640, 240), [0, 163, 900, 673]),
        (Stretch, 8, (1920., 1080.), (640, 240), [0, 0, 1920, 1080]),
        // Four times 220 lines, also with two fields.
        (Whole, 4, (1920., 1080.), (640, 240), [372, 100, 1176, 880]),
        (Whole, 4, (1920., 1080.), (640, 480), [372, 100, 1176, 880]),
        (Whole, 4, (1920., 1080.), (640, 474), [379, 102, 1161, 876]),
    ] {
        assert_eq!(
            cropped(choice, crop, 1., window, source),
            expected,
            "{choice:?} {crop}% {window:?} {source:?}"
        );
    }
}

#[test]
fn a_crop_leaves_out_exactly_the_edges() {
    testing_backend();
    let ui = AppWindow::new().unwrap();
    ui.show().unwrap();
    ui.window().set_size(LogicalSize::new(900., 700.));
    let [cut, edge, inside] = [[255, 0, 0], [0, 255, 0], [0, 0, 255]]
        .map(|[r, g, b]| slint::Rgba8Pixel::new(r, g, b, 255));
    // 8% of 640 columns is 51, and of 240 lines 19.
    for fields in [1, 2] {
        let (width, height) = (640, 240 * fields);
        let mut picture = slint::SharedPixelBuffer::new(width, height);
        for (at, pixel) in (0..).zip(picture.make_mut_slice()) {
            let (x, y) = (at % width, at / width);
            let column = x.min(width - 1 - x);
            let line = y.min(height - 1 - y) / fields;
            *pixel = if column < 51 || line < 19 {
                cut
            } else if column == 51 || line == 19 {
                edge
            } else {
                inside
            };
        }
        ui.set_game_image(slint::Image::from_rgba8(picture));
        for (crop, exact) in [(8, true), (6, false)] {
            ui.set_screen(Screen {
                playing: true,
                full: true,
                picture_size: crate::PictureSize::Stretch,
                crop,
                ..Default::default()
            });
            draw(&ui);
            let shown = ui.window().take_snapshot().unwrap();
            let pixels = shown.as_slice();
            assert_eq!(pixels.contains(&cut), !exact, "{crop}% {fields}");
            let row = shown.width() as usize;
            let end = pixels.len();
            for corner in [0, row - 1, end - row, end - 1] {
                let expected = if exact { edge } else { cut };
                assert_eq!(pixels[corner], expected, "{crop}% {fields} {corner}");
            }
        }
    }
}

#[test]
fn television_lines_darken_the_gaps_of_the_shown_lines() {
    testing_backend();
    let ui = AppWindow::new().unwrap();
    ui.on_line_gaps(crate::video::line_gaps);
    ui.show().unwrap();
    let white = slint::Rgba8Pixel::new(255, 255, 255, 255);
    for (fields, crop, height, tall) in [
        (1, 0, 960., 4),
        (2, 0, 960., 4),
        (1, 4, 880., 4),
        (1, 0, 480., 2),
        (1, 0, 460., 0),
    ] {
        ui.window().set_size(LogicalSize::new(400., height));
        let mut picture = slint::SharedPixelBuffer::new(640, 240 * fields);
        picture.make_mut_slice().fill(white);
        ui.set_game_image(slint::Image::from_rgba8(picture));
        let column = |lines| {
            ui.set_screen(Screen {
                playing: true,
                full: true,
                picture_size: crate::PictureSize::Stretch,
                crop,
                lines,
                ..Default::default()
            });
            draw(&ui);
            let shown = ui.window().take_snapshot().unwrap();
            let row = shown.width() as usize;
            let rows = shown.as_slice().chunks(row);
            rows.map(|row| {
                assert!(row.iter().all(|&pixel| pixel == row[0]));
                row[0].r
            })
            .collect::<Vec<_>>()
        };
        assert!(
            column(crate::TelevisionLines::Off)
                .iter()
                .all(|&v| v == 255)
        );
        let strong = column(crate::TelevisionLines::Strong);
        if tall == 0 {
            // Too small to show gaps.
            assert!(strong.iter().all(|&v| v == 255));
            continue;
        }
        for line in strong.chunks(tall) {
            assert!(
                line[0] < 140 && line[tall / 2] > 210,
                "{fields} {crop}% {line:?}"
            );
        }
    }
}

#[test]
fn the_keyboard_on_the_screen_fits_a_small_window() {
    testing_backend();
    for size in [14., 28., 56.] {
        let ui = AppWindow::new().unwrap();
        ui.window().set_size(LogicalSize::new(420., 400.));
        ui.set_text_size(size);
        ui.set_screen(Screen {
            home: true,
            ..Default::default()
        });
        ui.set_library(crate::LibraryView {
            showing: true,
            ..Default::default()
        });
        ui.show().unwrap();
        draw(&ui);
        ui.global::<crate::Typing>()
            .invoke_start("Search games".into(), "mario".into());
        draw(&ui);
        assert!(ui.get_typing());
        let place = |name: &str| {
            let cap = ElementHandle::find_by_accessible_label(&ui, name)
                .filter(|it| {
                    it.accessible_role() == Some(i_slint_backend_testing::AccessibleRole::Button)
                })
                // The page behind has a Done too.
                .last()
                .unwrap_or_else(|| panic!("{name} at {size}"));
            let (at, extent) = (cap.absolute_position(), cap.size());
            assert!(extent.width >= 24. && extent.height >= 24., "{name}");
            assert!(at.x >= 0. && at.x + extent.width <= 420., "{name}");
            assert!(at.y >= 0. && at.y + extent.height <= 400., "{name}");
            (at, extent)
        };
        let (q, extent) = place("q");
        assert!(q.x + extent.width <= place("w").0.x);
        assert!(q.y + extent.height <= place("a").0.y);
        for name in ["1", "0", "p", "/", "Space", "Delete", "Cancel", "Done"] {
            place(name);
        }
        ui.hide().unwrap();
    }
}

#[test]
fn an_answer_below_the_last_visible_row_comes_into_sight_once() {
    let ui = compact();
    let home = |home| Screen {
        home,
        ..Default::default()
    };
    ui.set_screen(home(true));
    ui.set_open_with(OpenWithView {
        state: OpenWithState::Nowhere,
        ..Default::default()
    });
    ui.show().unwrap();
    draw(&ui);
    let list = ElementHandle::find_by_element_id(&ui, "AppWindow::home")
        .next()
        .unwrap();
    // The line, and not the announcement of the same words, which has no
    // size. A line that is scrolled away isn't found at all.
    let visible = |text: &str| {
        ElementHandle::find_by_accessible_label(&ui, text).any(|line| {
            let top = line.absolute_position().y - list.absolute_position().y;
            line.size().height > 0.
                && top >= -1.
                && top + line.size().height <= list.size().height + 1.
        })
    };
    let settle = || {
        for _ in 0..3 {
            i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(50));
            draw(&ui);
        }
    };
    let opens = "Your file manager now opens N64 files (.z64, .n64 and .v64) with Pinch64.";
    let offline =
        "Couldn’t get an answer from GitHub. Check your internet connection, or try again later.";
    // From elsewhere on Home, nothing moves.
    ui.set_updates(UpdateView {
        step: UpdateStep::Failed,
        ..Default::default()
    });
    settle();
    assert!(!visible(offline));
    let top = button(&ui, "Open game").absolute_position().y;
    assert!(top >= list.absolute_position().y);
    ui.set_updates(UpdateView::default());
    settle();

    // From the last row in sight, the answer below it comes into sight.
    // A row that is scrolled away isn't found, so come from the end.
    wheel(&ui, &list, false, -100_000.);
    let row = button(&ui, "Open N64 files with Pinch64");
    let below = list.absolute_position().y + list.size().height
        - row.absolute_position().y
        - row.size().height;
    assert!(below > 20.);
    wheel(&ui, &list, false, below);
    ui.set_open_with(OpenWithView {
        state: OpenWithState::This,
        step: OpenWithStep::Opens,
        ..Default::default()
    });
    settle();
    assert!(visible(opens));
    // Also where the longer caption takes another line, and where the
    // answer has only one.
    for (width, height, text) in [
        (420., 400., 22.),
        (640., 480., 28.),
        (800., 600., 28.),
        (1060., 690., 13.),
        (1060., 690., 14.),
        (1060., 690., 40.),
    ] {
        ui.set_text_size(text);
        ui.window().set_size(LogicalSize::new(width, height));
        ui.set_open_with(OpenWithView {
            state: OpenWithState::Nowhere,
            ..Default::default()
        });
        settle();
        wheel(&ui, &list, false, -100_000.);
        let row = button(&ui, "Open N64 files with Pinch64");
        let below = list.absolute_position().y + list.size().height
            - row.absolute_position().y
            - row.size().height;
        wheel(&ui, &list, false, below);
        ui.set_open_with(OpenWithView {
            state: OpenWithState::This,
            step: OpenWithStep::Opens,
            ..Default::default()
        });
        settle();
        let lines: Vec<_> = ElementHandle::find_by_accessible_label(&ui, opens)
            .map(|line| (line.absolute_position(), line.size()))
            .collect();
        assert!(
            visible(opens),
            "{width}×{height} at {text}: {lines:?} in {:?} {:?}",
            list.absolute_position(),
            list.size()
        );
    }
    ui.set_text_size(35.);
    ui.window().set_size(LogicalSize::new(420., 400.));
    settle();
    wheel(&ui, &list, false, -100_000.);
    ui.set_updates(UpdateView {
        step: UpdateStep::Failed,
        ..Default::default()
    });
    settle();
    assert!(visible(offline));
    // Back from a game, Home begins at its top.
    ui.set_screen(home(false));
    settle();
    ui.set_screen(home(true));
    settle();
    assert!(!visible(opens) && !visible(offline));
    ui.hide().unwrap();
}
