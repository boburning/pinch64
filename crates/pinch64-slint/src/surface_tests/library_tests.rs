// SPDX-License-Identifier: GPL-3.0-or-later

//! The games folder panel, with a real profile, folder and check thread.

use super::*;
use crate::{LibraryAction, LibraryStatus};
use slint::platform::{Key, WindowEvent};
use std::path::Path;
use std::time::Duration;

const ROM: &[u8] =
    include_bytes!("../../../pinch64-headless/tests/fixtures/libdragon-overlay/overlay.z64");

fn settle() {
    for _ in 0..3 {
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));
    }
}

fn key(ui: &AppWindow, key: Key) {
    for event in [
        WindowEvent::KeyPressed { text: key.into() },
        WindowEvent::KeyReleased { text: key.into() },
    ] {
        ui.window().dispatch_event(event);
    }
    settle();
}

fn connect(profile: &Path) -> (AppWindow, std::rc::Rc<std::cell::RefCell<app::Desktop>>) {
    let ui = AppWindow::new().unwrap();
    let app = app::Desktop::connect(
        &ui,
        Startup {
            profile: profile.to_owned(),
            brand: None,
            game: None,
            exit_after_game: false,
            fullscreen: false,
        },
    )
    .unwrap();
    ui.window().set_size(LogicalSize::new(1060., 690.));
    ui.show().unwrap();
    settle();
    (ui, app)
}

fn rows(ui: &AppWindow) -> Vec<String> {
    ui.get_library_games()
        .iter()
        .map(|row| row.text.to_string())
        .collect()
}

fn until(ui: &AppWindow, what: &str, done: impl Fn() -> bool) {
    for _ in 0..2000 {
        ui.invoke_observe(false);
        if done() {
            settle();
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!(
        "{what} never happened: {:?} {:?}",
        rows(ui),
        ui.get_library().status
    );
}

fn checked(ui: &AppWindow, status: LibraryStatus) {
    until(ui, "the check ends", || ui.get_library().status == status);
}

fn check_again(ui: &AppWindow, status: LibraryStatus) {
    // A quick check can end before its first observation. Its key is new.
    let key = ui.get_library().key;
    button(ui, "Check again").invoke_accessible_default_action();
    assert_ne!(ui.get_library().key, key);
    checked(ui, status);
}

fn shows(ui: &AppWindow, text: &str) -> bool {
    ElementHandle::find_by_accessible_label(ui, text)
        .next()
        .is_some()
}

#[test]
fn games_folder_lists_checks_and_opens() {
    i_slint_backend_testing::init_no_event_loop();
    let directory = tempfile::tempdir().unwrap();
    let profile = directory.path().join("profile");
    let folder = directory.path().join("games");
    std::fs::create_dir_all(folder.join("more")).unwrap();
    std::fs::create_dir(&profile).unwrap();
    std::fs::write(folder.join("Beta.z64"), ROM).unwrap();
    let mut other = ROM.to_vec();
    *other.last_mut().unwrap() ^= 1;
    std::fs::write(folder.join("more/Delta.z64"), &other).unwrap();
    std::fs::write(folder.join("Broken.z64"), b"not a game").unwrap();

    // With no folder there is nothing to check, and Choose folder has focus.
    let (ui, app) = connect(&profile);
    button(&ui, "Games folder…").invoke_accessible_default_action();
    settle();
    assert!(ui.get_library().showing);
    assert_eq!(button(&ui, "Check again").accessible_enabled(), Some(false));
    // The test window has no native parent for a chooser.
    key(&ui, Key::Return);
    assert_eq!(ui.get_library().status, LibraryStatus::NoPicker);
    // Escape leaves, back to the button that opened it.
    key(&ui, Key::Escape);
    assert!(!ui.get_library().showing);
    key(&ui, Key::Return);
    assert!(ui.get_library().showing);
    app::Desktop::finish(app).unwrap();
    ui.hide().unwrap();

    pinch64_player::save_folder(&profile, &folder, None).unwrap();
    let (ui, app) = connect(&profile);
    assert_eq!(ui.get_settings_warning(), "");
    button(&ui, "Games folder…").invoke_accessible_default_action();
    checked(&ui, LibraryStatus::Ready);
    assert_eq!(rows(&ui), ["Beta.z64", "Delta.z64"]);
    assert!(shows(&ui, "2 games"));
    let open = || button(&ui, "Open selected game");
    assert_eq!(open().accessible_enabled(), Some(false));

    // The list has focus. A game that sorts in before the selected one
    // moves its row, and the selection goes with it, also to a new name.
    key(&ui, Key::DownArrow);
    key(&ui, Key::DownArrow);
    assert!(shows(&ui, "2 of 2. Delta.z64"));
    let mut third = ROM.to_vec();
    *third.last_mut().unwrap() ^= 2;
    std::fs::write(folder.join("Alpha.z64"), &third).unwrap();
    std::fs::rename(folder.join("more/Delta.z64"), folder.join("Gamma.z64")).unwrap();
    check_again(&ui, LibraryStatus::Ready);
    assert_eq!(rows(&ui), ["Alpha.z64", "Beta.z64", "Gamma.z64"]);
    let selected = |label: &str| {
        ElementHandle::find_by_accessible_label(&ui, label)
            .next()
            .unwrap()
            .accessible_item_selected()
    };
    assert_eq!(selected("3 of 3. Gamma.z64"), Some(true));
    assert_eq!(open().accessible_enabled(), Some(true));

    // An action for rows that were replaced opens nothing.
    let stale = ui.get_library().key;
    std::fs::remove_file(folder.join("Alpha.z64")).unwrap();
    check_again(&ui, LibraryStatus::Ready);
    assert_eq!(rows(&ui), ["Beta.z64", "Gamma.z64"]);
    ui.invoke_library_action(LibraryAction::Open, 0, stale);
    assert!(ui.get_library().showing);

    // An unplugged drive keeps its games listed, and says so.
    let away = directory.path().join("away");
    std::fs::rename(&folder, &away).unwrap();
    check_again(&ui, LibraryStatus::Unreachable);
    assert_eq!(rows(&ui), ["Beta.z64 (not found)", "Gamma.z64 (not found)"]);
    std::fs::create_dir(&folder).unwrap();
    check_again(&ui, LibraryStatus::EmptyDrive);
    assert_eq!(rows(&ui), ["Beta.z64 (not found)", "Gamma.z64 (not found)"]);

    // A missing game can be tried. Home then shows why it did not open.
    open().invoke_accessible_default_action();
    assert!(!ui.get_library().showing);
    until(&ui, "the open fails", || {
        !ui.get_screen().waiting && !ui.get_screen().status.is_empty()
    });
    assert!(
        button(&ui, "Open game")
            .accessible_description()
            .unwrap()
            .contains("Couldn’t read this game")
    );
    let picks = std::rc::Rc::new(std::cell::Cell::new(0));
    let picked = picks.clone();
    ui.on_request(move |_| picked.set(picked.get() + 1));
    key(&ui, Key::Return);
    assert_eq!(picks.get(), 1, "Open game has focus");
    app::Desktop::finish(app).unwrap();
    ui.hide().unwrap();

    // The next start knows the games before it reads any of them, and
    // finds them again when the drive is back.
    std::fs::remove_dir(&folder).unwrap();
    std::fs::rename(&away, &folder).unwrap();
    let (ui, app) = connect(&profile);
    button(&ui, "Games folder…").invoke_accessible_default_action();
    checked(&ui, LibraryStatus::Ready);
    assert_eq!(rows(&ui), ["Beta.z64", "Gamma.z64"]);
    ui.invoke_library_action(LibraryAction::Open, 1, ui.get_library().key);
    assert!(!ui.get_library().showing);
    app::Desktop::finish(app).unwrap();
    ui.hide().unwrap();

    // A damaged choice warns like other settings, and stays as it was.
    let choice = profile.join("library-folder.bin");
    std::fs::write(&choice, b"damaged").unwrap();
    let (ui, app) = connect(&profile);
    assert_ne!(ui.get_settings_warning(), "");
    app::Desktop::finish(app).unwrap();
    ui.hide().unwrap();
    assert_eq!(std::fs::read(&choice).unwrap(), b"damaged");
}
