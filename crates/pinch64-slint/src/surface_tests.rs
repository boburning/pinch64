// SPDX-License-Identifier: GPL-3.0-or-later

//! The internal testing backend exercises generated elements and callbacks.
//! It has no native dialogs or presented pixels. Font metrics can differ by host.

use super::*;
use i_slint_backend_testing::ElementHandle;
use slint::{LogicalSize, Model, ModelRc, StandardListViewItem, VecModel};

fn button(ui: &AppWindow, label: &str) -> ElementHandle {
    let mut buttons = ElementHandle::find_by_accessible_label(ui, label)
        .filter(|element| element.accessible_enabled().is_some());
    let element = buttons
        .next()
        .unwrap_or_else(|| panic!("missing button {label}"));
    assert!(buttons.next().is_none(), "ambiguous action {label}");
    element
}

fn inside(ui: &AppWindow, label: &str) {
    let element = button(ui, label);
    let origin = element.absolute_position();
    let rect = element.size();
    let bounds = ui.window().size().to_logical(ui.window().scale_factor());
    assert!(
        origin.x >= 0. && origin.y >= 0.,
        "{label} starts outside the window"
    );
    assert!(rect.width > 0. && rect.height > 0., "{label} is empty");
    assert!(origin.x + rect.width <= bounds.width + 1.);
    assert!(origin.y + rect.height <= bounds.height + 1.);
}

// Use the controller's actual Slint dispatch path. Native picker ownership
// and literal saved bytes need a separate live run.
fn report_controls(ui: &AppWindow) {
    use app::menu::navigate;
    use pinch64_player::{MenuCommand::*, Pending, Phase};
    let last = std::rc::Rc::new(std::cell::Cell::new(ReportAction::Show));
    let result = last.clone();
    ui.on_report_action(move |action, visible| {
        if action == ReportAction::Save {
            assert_eq!(visible, "{}");
        }
        result.set(action);
    });
    let route = |commands| navigate(ui, Phase::Paused, Pending::None, commands);
    let set = |step, modal| {
        ui.set_screen(Screen {
            modal,
            ..ui.get_screen()
        });
        ui.set_report(ReportView {
            step,
            content: "{}".into(),
            return_focus: false,
        });
        inside(ui, "Close report");
        inside(ui, "Save report…");
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(1));
    };
    set(ReportStep::Preview, false);
    route(vec![Activate]);
    assert_eq!(last.get(), ReportAction::Back);
    route(vec![Next, Activate]);
    assert_eq!(last.get(), ReportAction::Save);
    for step in [
        ReportStep::NoSelection,
        ReportStep::Saved,
        ReportStep::Exists,
    ] {
        set(ReportStep::Choosing, true);
        assert_eq!(button(ui, "Save report…").accessible_enabled(), Some(false));
        if step != ReportStep::NoSelection {
            set(ReportStep::Writing, false);
        }
        last.set(ReportAction::Show);
        set(step, false);
        route(vec![Activate]);
        assert_eq!(last.get(), ReportAction::Save);
        route(vec![Previous, Activate]);
        assert_eq!(last.get(), ReportAction::Back);
    }
    assert!(ui.get_screen().paused);
    ui.set_report(ReportView::default());
    inside(ui, "Game progress…");
}

fn within_scroll(ui: &AppWindow, panel: &str, label: &str) {
    let list = ElementHandle::find_by_element_id(ui, &format!("{panel}::scroll"))
        .next()
        .expect("visible list");
    let row = button(ui, label);
    let top = row.absolute_position().y - list.absolute_position().y;
    assert!(
        top >= -1. && top + row.size().height <= list.size().height + 1.,
        "{label} is outside the scroll area"
    );
}

fn keyboard_controls(ui: &AppWindow) {
    use app::menu::navigate;
    use pinch64_player::{MenuCommand::*, Pending, Phase};
    use std::cell::Cell;
    use std::rc::Rc;

    let last = Rc::new(Cell::new(Option::None));
    let result = last.clone();
    ui.on_keyboard_action(move |action, row, key| {
        assert_eq!(key.as_str(), "12884901889");
        result.set(Some((action, row)));
    });
    let route = |commands| navigate(ui, Phase::Paused, Pending::None, commands);
    let mut editor = KeyboardView {
        key: "12884901889".into(),
        showing: true,
        readable: true,
        keys: ModelRc::new(VecModel::from(
            "<>v^TGFHXCASZIKJL\r"
                .chars()
                .map(|k| slint::SharedString::from(k.to_string()))
                .collect::<Vec<_>>(),
        )),
        ..Default::default()
    };
    ui.set_keyboard(editor.clone());
    inside(ui, "Done");
    inside(ui, "Reset all keys");
    inside(ui, "Stick left · Left");
    let settle =
        || i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(30));
    for _ in 0..9 {
        route(vec![Next]);
        settle();
    }
    route(vec![Activate]);
    assert_eq!(last.take(), Some((KeyboardAction::Choose, 8)));
    editor.capture = 9;
    ui.set_keyboard(editor.clone());
    inside(ui, "Cancel");
    assert!(
        button(ui, "Cancel")
            .accessible_description()
            .unwrap()
            .contains("for A.")
    );
    assert_eq!(
        button(ui, "Reset all keys").accessible_enabled(),
        Some(false)
    );
    assert_eq!(button(ui, "A · X").accessible_enabled(), Some(false));
    route(vec![TogglePause, Activate]);
    assert_eq!(last.take(), Some((KeyboardAction::Back, 0)));
    editor.capture = 0;
    editor.status = KeyboardStatus::Canceled;
    ui.set_keyboard(editor.clone());
    inside(ui, "Done");
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(1));
    assert_eq!(
        button(ui, "A · X").accessible_description().as_deref(),
        Some("Key change canceled.")
    );
    route(vec![Activate]);
    assert_eq!(last.take(), Some((KeyboardAction::Choose, 8)));
    ui.window().set_size(LogicalSize::new(1040., 780.));
    settle();
    for _ in 0..9 {
        route(vec![Next]);
        settle();
    }
    within_scroll(ui, "KeyboardPanel", "Start · Enter");
    ui.window().set_size(LogicalSize::new(420., 400.));
    settle();
    within_scroll(ui, "KeyboardPanel", "Start · Enter");
    route(vec![Activate]);
    assert_eq!(last.take(), Some((KeyboardAction::Choose, 17)));
    editor.readable = false;
    ui.set_keyboard(editor);
    inside(ui, "Done");
    assert_eq!(
        button(ui, "Start · Enter").accessible_enabled(),
        Some(false)
    );
    assert_eq!(
        button(ui, "Reset all keys").accessible_enabled(),
        Some(false)
    );
    ui.set_keyboard(KeyboardView::default());
    button(ui, "Keyboard…");
}

fn gamepad_controls(ui: &AppWindow) {
    use slint::platform::{Key, WindowEvent};
    let tap = |key: Key| {
        ui.window()
            .dispatch_event(WindowEvent::KeyPressed { text: key.into() });
        ui.window()
            .dispatch_event(WindowEvent::KeyReleased { text: key.into() });
    };
    inside(ui, "Gamepads…");
    button(ui, "Gamepads…").invoke_accessible_default_action();
    assert_eq!(ui.get_gamepads().page, GamepadPage::Home);
    inside(ui, "Close");
    inside(ui, "Pause on disconnect · Off");
    assert!(
        ElementHandle::find_by_accessible_label(ui, "Open game")
            .next()
            .is_none()
    );
    let stale = ui.get_gamepads().commands.row_data(0).unwrap();
    tap(Key::Tab);
    tap(Key::Return);
    inside(ui, "Pause on disconnect · On");
    ui.invoke_gamepad_command(stale);
    assert!(ui.get_gamepads().pause_on_disconnect);
    tap(Key::Escape);
    assert!(!ui.get_gamepads().showing);
    inside(ui, "Gamepads…");
    tap(Key::Return);
    inside(ui, "Pause on disconnect · On");
    button(ui, "Pause on disconnect · On").invoke_accessible_default_action();
    inside(ui, "Pause on disconnect · Off");
    button(ui, "Close").invoke_accessible_default_action();
    inside(ui, "Open game");
}

fn report_preview(ui: &AppWindow) {
    inside(ui, "Diagnostics…");
    button(ui, "Diagnostics…").invoke_accessible_default_action();
    // The semantic platform has no event loop, device or native parent.
    // Pull real observer completions just as the production timer would.
    let start = std::time::Instant::now();
    while ui.get_report().step == ReportStep::Preparing {
        assert!(start.elapsed() < std::time::Duration::from_secs(30));
        ui.invoke_observe(false);
        std::thread::yield_now();
    }
    let report = ui.get_report();
    assert_eq!(report.step, ReportStep::Preview);
    inside(ui, "Close report");
    inside(ui, "Save report…");
    assert!(
        ElementHandle::find_by_accessible_label(ui, "Open game")
            .next()
            .is_none()
    );
    let shown = ElementHandle::find_by_accessible_label(ui, "Report contents")
        .next()
        .expect("read-only JSON preview");
    assert_eq!(shown.accessible_value().unwrap(), report.content);
    let doc: serde_json::Value = serde_json::from_str(&report.content).unwrap();
    assert_eq!(doc["session"]["phase"], "Home");
    assert_eq!(doc["backend"]["slint_renderer"], "unavailable");
    assert_eq!(doc["backend"]["window_system"], "unavailable");
    assert!(doc["backend"].get("guest_vulkan").is_none());

    ui.invoke_report_action(ReportAction::Save, "stale".into());
    assert_eq!(ui.get_report().step, ReportStep::Preview);
    button(ui, "Save report…").invoke_accessible_default_action();
    assert_eq!(ui.get_report().step, ReportStep::NoDialog);
    assert_eq!(ui.get_report().content, report.content);
    button(ui, "Close report").invoke_accessible_default_action();
    assert_eq!(ui.get_report().step, ReportStep::Closed);
    inside(ui, "Open game");
}

// Escape can close the panel while a repeated device row owns focus.
// Settle Slint change callbacks before the next controller press.
fn return_from_gamepads(ui: &AppWindow, requested: &std::cell::Cell<Intent>) {
    use pinch64_player::{MenuCommand::*, Pending, Phase};
    let route = |commands| app::menu::navigate(ui, Phase::Paused, Pending::None, commands);
    let settle = || i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(1));
    ui.set_progress(ProgressView {
        focus: Intent::Resume,
        ..Default::default()
    });
    let window = ui.as_weak();
    ui.on_gamepad_command(move |cmd| {
        assert_eq!(cmd.action, GamepadAction::Back);
        window.unwrap().set_gamepads(GamepadView {
            return_focus: true,
            ..Default::default()
        });
    });
    ui.set_gamepads(GamepadView {
        showing: true,
        key: "3".into(),
        page: GamepadPage::Assignments,
        focus_row: 2,
        selected: -1,
        reconnect: -1,
        devices: [
            GamepadDevice::default(),
            GamepadDevice::default(),
            GamepadDevice::default(),
            GamepadDevice::default(),
        ]
        .into(),
        commands: ModelRc::new(VecModel::from(
            (0..4)
                .map(|index| GamepadCommand {
                    action: GamepadAction::Edit,
                    index,
                    key: "3".into(),
                })
                .collect::<Vec<_>>(),
        )),
        ..Default::default()
    });
    inside(ui, "Close");
    settle();
    route(vec![TogglePause]);
    assert!(!ui.get_gamepads().showing);
    inside(ui, "Gamepads…");
    settle();
    requested.set(Intent::Quit);
    route(vec![Activate]);
    assert_eq!(requested.get(), Intent::Gamepads);
    ui.set_gamepads(GamepadView::default());
}

fn controller_boundaries(ui: &AppWindow, requested: &std::cell::Cell<Intent>) {
    use app::menu::{Menu, navigate};
    use pinch64_player::{MenuCommand::*, Pending, Phase};
    use slint::platform::{Key, WindowEvent};
    use slint::winit_030::winit::keyboard::ModifiersState;

    let mut menu = Menu::default();
    let sample = |menu: &mut Menu, devices, modifiers, mut batch: Vec<_>| {
        menu.sample(devices, true, modifiers, &mut batch);
        navigate(ui, Phase::Paused, Pending::None, batch);
    };
    let plain = ModifiersState::empty();
    let pause = ProgressView {
        focus: Intent::Progress,
        ..Default::default()
    };
    let page = ProgressView {
        focus: Intent::Back,
        showing: true,
        ..Default::default()
    };
    requested.set(Intent::Quit);
    // Instantiate each real control tree between page changes. There is
    // no rendering step on the semantic test platform.
    menu.project(ui, page.clone());
    inside(ui, "Back to pause menu");
    menu.project(ui, pause);
    inside(ui, "Game progress…");
    sample(&mut menu, true, plain, vec![]);
    // On Pause a reversed move from Game progress could select End.
    for (key, modifiers) in [
        (Key::Shift, ModifiersState::SHIFT),
        (Key::Control, ModifiersState::CONTROL),
        (Key::Alt, ModifiersState::ALT),
    ] {
        ui.window()
            .dispatch_event(WindowEvent::KeyPressed { text: key.into() });
        sample(&mut menu, true, modifiers, vec![Next, Activate]);
        ui.window()
            .dispatch_event(WindowEvent::KeyReleased { text: key.into() });
        assert_eq!(requested.get(), Intent::Quit);
        sample(&mut menu, true, plain, vec![Activate]);
        assert_eq!(requested.get(), Intent::Quit);
    }

    menu.project(ui, page.clone());
    inside(ui, "Back to pause menu");
    sample(&mut menu, true, plain, vec![]);
    // A keyboard Back, then a worker wakeup without SDL service. The
    // queued Previous + Activate belongs to Progress, never to Pause.
    menu.project(
        ui,
        ProgressView {
            focus: Intent::Progress,
            ..Default::default()
        },
    );
    inside(ui, "Game progress…");
    sample(&mut menu, false, plain, vec![]);
    sample(&mut menu, true, plain, vec![Previous, Activate]);
    assert_eq!(requested.get(), Intent::Quit);
    sample(&mut menu, true, plain, vec![Activate]);
    assert_eq!(requested.get(), Intent::Progress);

    menu.project(ui, page);
    inside(ui, "Restart game…");
    sample(&mut menu, true, plain, vec![Activate]);
    assert_eq!(requested.get(), Intent::Progress);
    sample(
        &mut menu,
        true,
        plain,
        vec![Previous, Activate, Next, Activate],
    );
    assert_eq!(requested.get(), Intent::Restart);
    menu.project(
        ui,
        ProgressView {
            showing: true,
            question: Question::Restart,
            ready: true,
            key: "123".into(),
            ..Default::default()
        },
    );
    inside(ui, "Cancel");
    sample(&mut menu, true, plain, vec![Activate]);
    assert_eq!(requested.get(), Intent::Restart);
    sample(&mut menu, true, plain, vec![Activate]);
    assert_eq!(requested.get(), Intent::Back);
    ui.set_progress(ProgressView::default());
}

fn opening_transfers_focus_to_the_game() {
    use slint::platform::{Key, WindowEvent};

    let settle =
        || i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(50));
    // Direct launch, picker selection, or cancel and choose again.
    for picks in 0..=2 {
        for draw_opening in [false, true] {
            let ui = AppWindow::new().unwrap();
            let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let request = seen.clone();
            ui.on_request(move |intent| request.borrow_mut().push(intent));
            let tap = |key: Key| {
                ui.window()
                    .dispatch_event(WindowEvent::KeyPressed { text: key.into() });
                ui.window()
                    .dispatch_event(WindowEvent::KeyReleased { text: key.into() });
                seen.take()
            };
            let home = Screen {
                home: true,
                ..Default::default()
            };
            ui.window().set_size(LogicalSize::new(420., 400.));
            ui.set_screen(home.clone());
            ui.show().unwrap();
            inside(&ui, "Open game");
            settle();
            for attempt in 1..=picks {
                ui.set_screen(Screen {
                    modal: true,
                    ..home.clone()
                });
                assert_eq!(button(&ui, "Open game").accessible_enabled(), Some(false));
                settle();
                if attempt < picks {
                    // Canceling should give Open game its keyboard focus back.
                    ui.set_screen(home.clone());
                    settle();
                    assert_eq!(tap(Key::Return), [Intent::OpenGame]);
                }
            }
            ui.set_screen(Screen {
                opening: true,
                waiting: true,
                ..home
            });
            // A fast open can finish before Slint draws the Cancel button.
            if draw_opening {
                inside(&ui, "Cancel");
                settle();
            }
            ui.set_screen(Screen {
                playing: true,
                ..Default::default()
            });
            ui.invoke_focus_game();
            assert!(ui.get_game_focused());
            settle();
            inside(&ui, "Pause");
            settle();
            assert!(
                ui.get_game_focused(),
                "lost game focus (picks={picks}, draw_opening={draw_opening})"
            );
            assert_eq!(tap(Key::Escape), [Intent::Pause]);
            ui.hide().unwrap();
        }
    }
}

// Slint allows one platform initialization per process. Keep the successive
// surfaces in one test, and reacquire every control after a transition.
#[test]
fn desktop_controls_on_the_semantic_backend() {
    i_slint_backend_testing::init_no_event_loop();
    opening_transfers_focus_to_the_game();
    let ui = AppWindow::new().unwrap();
    let profile = std::env::temp_dir().join(format!("pinch64-ui-test-{}", std::process::id()));
    assert!(!profile.exists());
    let app = app::Desktop::connect(
        &ui,
        Startup {
            profile: profile.clone(),
            brand: None,
            game: None,
        },
    )
    .unwrap();
    ui.window().set_size(LogicalSize::new(420., 400.));
    ui.show().unwrap();
    assert!(ui.get_screen().home);
    assert_eq!(ui.get_settings_warning(), "");
    inside(&ui, "Open game");

    // The real callback must fail visibly when the backend has no parent
    // handle. It must also release the modal guard and allow another action.
    button(&ui, "Open game").invoke_accessible_default_action();
    let failed = ui.get_screen();
    assert!(failed.status.contains("file chooser"));
    assert!(failed.home && !failed.modal && !failed.waiting);
    assert_eq!(button(&ui, "Open game").accessible_enabled(), Some(true));
    gamepad_controls(&ui);
    report_preview(&ui);
    assert!(!profile.exists());
    app::Desktop::finish(app).unwrap();
    ui.hide().unwrap();

    // An unreadable toggle file warns at startup like the other settings,
    // and the file stays as it was.
    let toggles = profile.join("toggles.bin");
    std::fs::create_dir_all(&profile).unwrap();
    std::fs::write(&toggles, b"P64TGL\x02").unwrap();
    let ui = AppWindow::new().unwrap();
    let app = app::Desktop::connect(
        &ui,
        Startup {
            profile: profile.clone(),
            brand: None,
            game: None,
        },
    )
    .unwrap();
    assert!(ui.get_settings_warning().contains("could not be read"));
    app::Desktop::finish(app).unwrap();
    assert_eq!(std::fs::read(&toggles).unwrap(), b"P64TGL\x02");
    std::fs::remove_dir_all(&profile).unwrap();

    // Layout-only states. The native workflow checks their effects.
    let ui = AppWindow::new().unwrap();
    ui.window().set_size(LogicalSize::new(420., 400.));
    ui.show().unwrap();
    ui.set_screen(Screen {
        playing: true,
        ..Screen::default()
    });
    inside(&ui, "Pause");
    inside(&ui, "Fullscreen");
    // A button in a disappearing toolbar cannot retain keyboard ownership.
    // The next F11 must get back out without a click on the picture first.
    let requests = std::rc::Rc::new(std::cell::Cell::new(0));
    let capture = requests.clone();
    let weak = ui.as_weak();
    ui.on_request(move |intent| {
        assert_eq!(intent, Intent::Fullscreen);
        assert!(
            weak.unwrap().get_game_focused(),
            "focus must move before the toolbar retires"
        );
        capture.set(capture.get() + 1);
    });
    assert!(!ui.get_game_focused());
    button(&ui, "Fullscreen").invoke_accessible_default_action();
    assert_eq!(requests.get(), 1);
    assert!(ui.get_game_focused(), "fullscreen lost the game focus");
    ui.set_screen(Screen {
        playing: true,
        full: true,
        ..Screen::default()
    });
    assert!(
        ElementHandle::find_by_accessible_label(&ui, "Fullscreen")
            .next()
            .is_none()
    );
    use slint::platform::{Key, WindowEvent};
    ui.window().dispatch_event(WindowEvent::KeyPressed {
        text: Key::F11.into(),
    });
    ui.window().dispatch_event(WindowEvent::KeyReleased {
        text: Key::F11.into(),
    });
    assert_eq!(requests.get(), 2);
    let reconnect = "To reconnect gamepad 1, hold Back and press the bottom face button on the returning gamepad.";
    let shown = |text: &str| {
        ElementHandle::find_by_accessible_label(&ui, text)
            .next()
            .is_some()
    };
    ui.set_screen(Screen {
        playing: true,
        full: true,
        pad_missing: true,
        primary_missing: true,
        conflict: true,
        save_blocked: true,
        ..Screen::default()
    });
    assert!(shown(&format!("{reconnect} Press Esc for Gamepads.")));
    assert!(shown(
        "Progress changed outside Pinch64. Pause for recovery steps."
    ));
    ui.set_screen(Screen {
        paused: true,
        pad_missing: true,
        primary_missing: true,
        can_resume: true,
        ..Screen::default()
    });
    assert!(shown(&format!("{reconnect} You can also open Gamepads.")));
    ui.set_screen(Screen {
        interrupted: true,
        pad_missing: true,
        primary_missing: true,
        ..Screen::default()
    });
    assert!(shown(reconnect));
    assert!(!shown("Gamepads…"));
    ui.set_screen(Screen {
        paused: true,
        can_resume: true,
        ..Screen::default()
    });
    inside(&ui, "Resume");
    inside(&ui, "End game");
    inside(&ui, "Game progress…");
    assert!(
        ElementHandle::find_by_accessible_label(&ui, "Save temporary state")
            .next()
            .is_none()
    );
    let requested = std::rc::Rc::new(std::cell::Cell::new(Intent::OpenGame));
    let events = requested.clone();
    ui.on_request(move |intent| events.set(intent));
    return_from_gamepads(&ui, &requested);
    controller_boundaries(&ui, &requested);
    // Enter a fresh Pause menu and focus the last control before resizing.
    ui.window().set_size(LogicalSize::new(1040., 780.));
    ui.set_progress(ProgressView {
        showing: true,
        ..Default::default()
    });
    inside(&ui, "Back to pause menu");
    ui.set_progress(ProgressView {
        focus: Intent::Resume,
        ..Default::default()
    });
    inside(&ui, "Resume");
    app::menu::navigate(
        &ui,
        pinch64_player::Phase::Paused,
        pinch64_player::Pending::None,
        vec![pinch64_player::MenuCommand::Previous],
    );
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(80));
    within_scroll(&ui, "SessionPanel", "Diagnostics…");
    ui.window().set_size(LogicalSize::new(420., 400.));
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(80));
    within_scroll(&ui, "SessionPanel", "Diagnostics…");
    report_controls(&ui);
    keyboard_controls(&ui);
    button(&ui, "Game progress…").invoke_accessible_default_action();
    assert_eq!(requested.get(), Intent::Progress);
    ui.set_progress(ProgressView {
        focus: Intent::Back,
        showing: true,
        ..ProgressView::default()
    });
    assert!(
        ElementHandle::find_by_accessible_label(&ui, "Resume")
            .next()
            .is_none()
    );
    assert_eq!(
        button(&ui, "Load temporary state").accessible_enabled(),
        Some(false)
    );
    let tap = |key: Key| {
        ui.window()
            .dispatch_event(WindowEvent::KeyPressed { text: key.into() });
        ui.window()
            .dispatch_event(WindowEvent::KeyReleased { text: key.into() });
    };
    // Back receives focus on entry. Traversal in either direction must
    // wrap to a usable control without landing on the shortcut scope.
    tap(Key::Tab);
    tap(Key::Return);
    assert_eq!(requested.get(), Intent::Capture);
    tap(Key::Backtab);
    tap(Key::Return);
    assert_eq!(requested.get(), Intent::Back);
    button(&ui, "Save temporary state").invoke_accessible_default_action();
    assert_eq!(requested.get(), Intent::Capture);
    let key = "9007199254740999";
    let answered = std::rc::Rc::new(std::cell::RefCell::new(String::new()));
    let answer = answered.clone();
    ui.on_confirm(move |token| *answer.borrow_mut() = token.to_string());
    let mut progress = ProgressView {
        showing: true,
        focus: Intent::Capture,
        has_state: true,
        status: PointStatus::Captured,
        ..ProgressView::default()
    };
    ui.set_progress(progress.clone());
    assert_eq!(
        button(&ui, "Load temporary state").accessible_enabled(),
        Some(true)
    );
    button(&ui, "Replace temporary state…").invoke_accessible_default_action();
    assert_eq!(requested.get(), Intent::Capture);
    progress.question = Question::Replace;
    progress.key = key.into();
    ui.set_progress(progress.clone());
    inside(&ui, "Cancel");
    inside(&ui, "Replace state");
    assert_eq!(
        button(&ui, "Replace state").accessible_enabled(),
        Some(false)
    );
    button(&ui, "Replace state").invoke_accessible_default_action();
    assert!(answered.borrow().is_empty());
    progress.ready = true;
    ui.set_progress(progress.clone());
    button(&ui, "Replace state").invoke_accessible_default_action();
    assert_eq!(&*answered.borrow(), key);
    ui.window().dispatch_event(WindowEvent::KeyPressed {
        text: Key::Escape.into(),
    });
    ui.window().dispatch_event(WindowEvent::KeyReleased {
        text: Key::Escape.into(),
    });
    assert_eq!(requested.get(), Intent::Back);
    ui.set_progress(ProgressView::default());
    assert!(
        ElementHandle::find_by_accessible_label(&ui, "Cancel")
            .next()
            .is_none()
    );
    // Reset stops the previous guest operation. A failed restart and an
    // interrupted cartridge write are separate observations.
    ui.set_screen(Screen {
        interrupted: true,
        status: "The game renderer could not start. Check Vulkan support and your graphics driver."
            .into(),
        ..Screen::default()
    });
    ui.set_progress(ProgressView {
        showing: true,
        status: PointStatus::RestartStopped,
        focus: Intent::Back,
        ..ProgressView::default()
    });
    assert!(ElementHandle::find_by_accessible_label(&ui,
        "Graphics stopped during restart. Go back to the pause menu, end the game and reopen it.").next().is_some());
    // Settle the change handlers before checking placement and focus.
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(1));
    inside(&ui, "Back to pause menu");
    assert_eq!(
        button(&ui, "Restart game…").accessible_enabled(),
        Some(false)
    );
    requested.set(Intent::Quit);
    tap(Key::Return);
    assert_eq!(requested.get(), Intent::Back);
    ui.set_screen(Screen {
        interrupted: true,
        status: "Progress still needs attention. The game is open.".into(),
        ..Screen::default()
    });
    ui.set_progress(ProgressView {
        programming: true,
        ..ProgressView::default()
    });
    assert!(ElementHandle::find_by_accessible_label(&ui,
        "The game stopped while saving. Ending now will lose the unfinished write. Previously completed saves will be kept.").next().is_some());
    button(&ui, "End session…").invoke_accessible_default_action();
    assert_eq!(requested.get(), Intent::EndGame);
    ui.set_progress(ProgressView {
        programming: true,
        key: "9007199254741000".into(),
        question: Question::End,
        ready: true,
        ..ProgressView::default()
    });
    inside(&ui, "Cancel");
    inside(&ui, "End session");
    button(&ui, "End session").invoke_accessible_default_action();
    assert_eq!(&*answered.borrow(), "9007199254741000");
    ui.set_progress(ProgressView::default());
    ui.set_members(ModelRc::new(VecModel::from(
        (0..200)
            .map(|i| StandardListViewItem::from(format!("Game {i}").as_str()))
            .collect::<Vec<_>>(),
    )));
    ui.set_screen(Screen {
        home: true,
        waiting: true,
        choosing: true,
        ..Screen::default()
    });
    inside(&ui, "Open selected game");
    inside(&ui, "Cancel");
    ui.set_screen(Screen {
        home: true,
        failed: true,
        ..Screen::default()
    });
    inside(&ui, "Close Pinch64");
    assert!(
        ElementHandle::find_by_accessible_label(&ui, "Open game")
            .next()
            .is_none()
    );
    ui.hide().unwrap();
}
