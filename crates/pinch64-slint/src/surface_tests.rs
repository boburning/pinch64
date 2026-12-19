// SPDX-License-Identifier: GPL-3.0-or-later

//! The internal testing backend exercises generated elements and callbacks.
//! It has fixed text metrics, no native dialogs and no presented pixels.

use super::*;
use i_slint_backend_testing::ElementHandle;
use slint::{LogicalSize, ModelRc, StandardListViewItem, VecModel};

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

// Slint allows one platform initialization per process. Keep the successive
// surfaces in one test, and reacquire every control after a transition.
#[test]
fn desktop_controls_on_the_semantic_backend() {
    i_slint_backend_testing::init_no_event_loop();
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
    inside(&ui, "Open game");

    // The real callback must fail visibly when the backend has no parent
    // handle. It must also release the modal guard and allow another action.
    button(&ui, "Open game").invoke_accessible_default_action();
    let failed = ui.get_screen();
    assert!(failed.status.contains("file chooser"));
    assert!(failed.home && !failed.modal && !failed.waiting);
    assert_eq!(button(&ui, "Open game").accessible_enabled(), Some(true));
    assert!(!profile.exists());
    app::Desktop::finish(app).unwrap();
    ui.hide().unwrap();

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
    ui.on_request(move |intent| {
        assert_eq!(intent, Intent::Fullscreen);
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
    ui.set_screen(Screen {
        paused: true,
        can_resume: true,
        ..Screen::default()
    });
    inside(&ui, "Resume");
    inside(&ui, "End game");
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
