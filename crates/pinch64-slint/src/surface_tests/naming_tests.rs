// SPDX-License-Identifier: GPL-3.0-or-later

//! The field for a state's name in Game progress.

use super::*;
use crate::app::menu;
use pinch64_player::{MenuCommand, MenuCommand::*, Pending, Phase};
use slint::platform::{Key, WindowEvent};
use std::{cell::RefCell, rc::Rc, time::Duration};

fn press(ui: &AppWindow, text: impl Into<slint::SharedString>) {
    let text = text.into();
    for event in [
        WindowEvent::KeyPressed { text: text.clone() },
        WindowEvent::KeyReleased { text },
    ] {
        ui.window().dispatch_event(event);
    }
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));
}

#[test]
fn a_state_gets_its_name_from_a_field() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    menu::connect_typing(&ui);
    let names = Rc::new(RefCell::new(Vec::new()));
    let log = names.clone();
    ui.on_rename_state(move |name| log.borrow_mut().push(name.to_string()));
    let named = || std::mem::take(&mut *names.borrow_mut());
    let requests = Rc::new(RefCell::new(Vec::new()));
    let log = requests.clone();
    ui.on_request(move |intent| log.borrow_mut().push(intent));
    ui.window().set_size(LogicalSize::new(640., 900.));
    ui.show().unwrap();
    ui.set_screen(Screen {
        home: false,
        paused: true,
        can_resume: true,
        ..ui.get_screen()
    });
    let open = ProgressView {
        showing: true,
        focus: Intent::Rename,
        saved: "2026-12-22 17:05".into(),
        has_state: true,
        slot: 2,
        slots: 5,
        ..ui.get_progress()
    };
    ui.set_progress(open.clone());
    let there = |label: &str| {
        ElementHandle::find_by_accessible_label(&ui, label)
            .next()
            .is_some()
    };
    let start = |label: &str| button(&ui, label).invoke_accessible_default_action();

    // Return saves what was typed, and the field goes away.
    start("Name this state…");
    assert!(!there("Name this state…"));
    for letter in ["C", "a", "s", "t", "l", "e"] {
        press(&ui, letter);
    }
    let long = "This name is too long. Its end won’t be kept.";
    assert!(!there(long));
    for _ in 0..40 {
        press(&ui, "x");
    }
    assert!(there(long));
    for _ in 0..40 {
        press(&ui, Key::Backspace);
    }
    press(&ui, Key::Return);
    assert_eq!(named(), ["Castle"]);
    assert!(!there("Name of this state"));
    let mut castle = ProgressView {
        name: "Castle".into(),
        status: PointStatus::Renamed,
        ..open.clone()
    };
    ui.set_progress(castle.clone());
    button(&ui, "State slot 2 of 5 · Castle · Saved 2026-12-22 17:05");
    assert!(there("The state in slot 2 is named “Castle”."));

    // The name is selected, so typing replaces it. Escape keeps it, and does
    // not leave the page.
    start("Rename this state…");
    press(&ui, "x");
    press(&ui, Key::Escape);
    assert!(there("Rename this state…"));
    assert!(named().is_empty() && requests.borrow().is_empty());
    // The row has the focus again, so Return opens the field with the name.
    press(&ui, Key::Return);
    press(&ui, Key::End);
    press(&ui, "!");
    press(&ui, Key::DownArrow);
    start("Save name");
    assert_eq!(named(), ["Castle!"]);

    // An empty name takes it away.
    start("Rename this state…");
    press(&ui, Key::Backspace);
    press(&ui, Key::Return);
    assert_eq!(named(), [""]);
    castle.name = "".into();
    ui.set_progress(castle.clone());
    assert!(there("The state in slot 2 has no name."));

    // A gamepad types on the keyboard on the screen, and has to save it.
    let pad = |commands: &[MenuCommand]| {
        for command in commands {
            menu::navigate(&ui, Phase::Paused, Pending::None, vec![*command]);
            i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));
        }
    };
    // A gamepad can leave the field without opening its keyboard or
    // committing the name. Returning with Down lets it type again.
    let weak = ui.as_weak();
    ui.on_move_focus(move |forward| menu::move_focus(&weak.unwrap(), forward));
    start("Name this state…");
    requests.borrow_mut().clear();
    pad(&[ScrollUp, Activate]);
    assert_eq!(requests.take(), [Intent::Load]);
    assert!(!ui.get_typing() && named().is_empty());
    pad(&[ScrollDown, Activate]);
    assert!(ui.get_typing());
    pad(&[ScrollDown, Activate]);
    assert_eq!(ui.global::<crate::Typing>().get_text(), "a");
    pad(&[ScrollUp, ScrollUp, ScrollUp, Previous, Activate]);
    assert!(!ui.get_typing() && named().is_empty());
    pad(&[Activate]);
    assert_eq!(named(), ["a"]);

    // The field goes away with its slot, its state and its page.
    for other in [
        ProgressView {
            slot: 3,
            ..open.clone()
        },
        ProgressView {
            has_state: false,
            ..open.clone()
        },
        ProgressView {
            unkept: true,
            ..open.clone()
        },
        ProgressView {
            showing: false,
            focus: Intent::Progress,
            ..open.clone()
        },
    ] {
        ui.set_progress(open.clone());
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));
        start("Name this state…");
        pad(&[Activate]);
        assert!(ui.get_typing());
        ui.set_progress(other);
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));
        assert!(!ui.get_typing() && !there("Name of this state"));
        // Escape still gets to the page.
        requests.borrow_mut().clear();
        press(&ui, Key::Escape);
        assert_eq!(requests.borrow().len(), 1);
    }
    assert!(named().is_empty());

    // In the other slot, its row has the focus.
    let plain = ProgressView {
        focus: Intent::Capture,
        ..open.clone()
    };
    ui.set_progress(plain.clone());
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));
    start("Name this state…");
    assert!(there("Name of this state"));
    ui.set_progress(ProgressView {
        slot: 4,
        ..plain.clone()
    });
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));
    assert!(there("Name this state…"));
    press(&ui, Key::Return);
    assert!(there("Name of this state"));
    press(&ui, Key::Escape);

    // The slot's own row keeps the focus, also when the next slot is empty.
    for has_state in [true, false] {
        ui.set_progress(plain.clone());
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));
        start("Name this state…");
        assert!(there("Name of this state"));
        for _ in 0..3 {
            press(&ui, Key::Backtab);
        }
        requests.borrow_mut().clear();
        press(&ui, Key::Return);
        assert_eq!(*requests.borrow(), [Intent::StateSlot]);
        ui.set_progress(ProgressView {
            slot: 3,
            has_state,
            ..plain.clone()
        });
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));
        assert!(!there("Name of this state"));
        press(&ui, Key::Return);
        assert_eq!(*requests.borrow(), [Intent::StateSlot; 2], "{has_state}");
    }

    // A question and the pause menu, which come while the press is handled,
    // keep the focus on their own button.
    for (row, shown, expected) in [
        (
            "Restart game…",
            ProgressView {
                question: Question::Restart,
                key: "1".into(),
                ..plain.clone()
            },
            Intent::Back,
        ),
        (
            "Back to pause menu",
            ProgressView {
                showing: false,
                focus: Intent::Progress,
                ..plain.clone()
            },
            Intent::Progress,
        ),
    ] {
        ui.set_progress(plain.clone());
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));
        start("Name this state…");
        assert!(there("Name of this state"));
        requests.borrow_mut().clear();
        let (weak, log) = (ui.as_weak(), requests.clone());
        ui.on_request(move |intent| {
            log.borrow_mut().push(intent);
            weak.unwrap().set_progress(shown.clone());
        });
        start(row);
        assert_eq!(requests.borrow().len(), 1, "{row}");
        press(&ui, Key::Return);
        assert_eq!(requests.borrow().last(), Some(&expected), "{row}");
        assert_eq!(requests.borrow().len(), 2, "{row}");
    }
}
