// SPDX-License-Identifier: GPL-3.0-or-later

//! The games folder panel, with a real profile, folder and check thread.

use super::*;
use crate::{LibraryAction, LibraryStatus, PictureState};
use i_slint_backend_testing::ElementRoot;
use slint::platform::{Key, PointerEventButton, WindowEvent};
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
            portable: false,
            exit_after_game: false,
            fullscreen: false,
            add_on: None,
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
fn a_search_during_a_check_says_that_it_goes_on() {
    i_slint_backend_testing::init_no_event_loop();
    let directory = tempfile::tempdir().unwrap();
    let profile = directory.path().join("profile");
    std::fs::create_dir(&profile).unwrap();
    let (ui, _app) = connect(&profile);
    button(&ui, "Games folder…").invoke_accessible_default_action();
    let show = |status, games: &[&str]| {
        let rows: Vec<_> = games
            .iter()
            .map(|name| slint::StandardListViewItem::from(*name))
            .collect();
        ui.set_library_games(slint::ModelRc::new(slint::VecModel::from(rows)));
        let mut view = ui.get_library();
        view.folder = "/games".into();
        view.searching = true;
        view.status = status;
        (view.done, view.total) = (3, 40);
        ui.set_library(view);
    };
    show(LibraryStatus::Checking, &["Beta.z64"]);
    assert!(shows(&ui, "1 game found so far. Still checking…"));
    show(LibraryStatus::Checking, &["Beta.z64", "Better.z64"]);
    assert!(shows(&ui, "2 games found so far. Still checking…"));
    show(LibraryStatus::Checking, &[]);
    assert!(shows(&ui, "Checking file 3 of 40…"));
    show(LibraryStatus::Ready, &["Beta.z64"]);
    assert!(shows(&ui, "1 game found"));
}

/// What a screen reader is told now, by the announcers and the status text.
fn told(ui: &AppWindow) -> Vec<String> {
    settle();
    ui.root_element()
        .query_descendants()
        .match_predicate(|e| {
            e.accessible_live_region() == Some(i_slint_backend_testing::AccessibleLiveness::Polite)
        })
        .find_all()
        .iter()
        .map(|e| e.accessible_label().unwrap().to_string())
        .collect()
}

#[test]
fn a_requested_check_and_a_failure_are_announced() {
    i_slint_backend_testing::init_no_event_loop();
    let directory = tempfile::tempdir().unwrap();
    let profile = directory.path().join("profile");
    let folder = directory.path().join("games");
    std::fs::create_dir(&profile).unwrap();
    std::fs::create_dir(&folder).unwrap();
    pinch64_player::save_folder(&profile, &folder, None).unwrap();
    let (ui, app) = connect(&profile);
    button(&ui, "Games folder…").invoke_accessible_default_action();
    checked(&ui, LibraryStatus::Ready);
    // The list has focus and describes itself.
    assert!(told(&ui).is_empty());

    check_again(&ui, LibraryStatus::Ready);
    assert_eq!(told(&ui), ["No games found in this folder."]);
    // The same result again comes from a new element, or it stays silent.
    let first = ui.get_library().told;
    check_again(&ui, LibraryStatus::Ready);
    assert_eq!(told(&ui), ["No games found in this folder."]);
    assert_ne!(ui.get_library().told, first);

    std::fs::write(folder.join("Beta.z64"), ROM).unwrap();
    check_again(&ui, LibraryStatus::Ready);
    assert_eq!(told(&ui), ["1 game"]);
    // A search speaks for itself, and its end is not a new result.
    ui.invoke_library_search("beta".into());
    assert_eq!(ui.get_library().told, 0);
    assert_eq!(told(&ui), ["1 game found"]);
    // The same count again needs an announcer, and only one voice.
    check_again(&ui, LibraryStatus::Ready);
    assert_ne!(ui.get_library().told, 0);
    assert_eq!(told(&ui), ["1 game found"]);
    ui.invoke_library_search("".into());
    assert!(told(&ui).is_empty());

    // The test window has no native parent for a chooser.
    button(&ui, "Choose folder…").invoke_accessible_default_action();
    assert_eq!(told(&ui), ["Couldn’t open the file chooser."]);
    let first = ui.get_library().told;
    button(&ui, "Choose folder…").invoke_accessible_default_action();
    assert_eq!(told(&ui), ["Couldn’t open the file chooser."]);
    assert_ne!(ui.get_library().told, first);
    check_again(&ui, LibraryStatus::Ready);
    assert_eq!(told(&ui), ["1 game"]);
    app::Desktop::finish(app).unwrap();
    ui.hide().unwrap();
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
    assert!(shows(&ui, "Done"));
    for unavailable in [
        "Search games",
        "Games in this folder",
        "No picture",
        "Add picture…",
        "Check again",
        "Add favorite",
        "Open selected game",
    ] {
        assert!(!shows(&ui, unavailable), "{unavailable}");
    }
    // The test window has no native parent for a chooser.
    key(&ui, Key::Return);
    assert_eq!(ui.get_library().status, LibraryStatus::NoPicker);
    assert_eq!(told(&ui), ["Couldn’t open the file chooser."]);
    assert_eq!(
        button(&ui, "Choose folder…").accessible_enabled(),
        Some(true)
    );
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

#[test]
fn a_gamepad_goes_from_home_to_a_game_in_the_folder() {
    use pinch64_player::MenuCommand::{
        Activate, Next, Previous, ScrollDown, ScrollUp, TogglePause,
    };
    use pinch64_player::{Pending, Phase};
    i_slint_backend_testing::init_no_event_loop();
    let directory = tempfile::tempdir().unwrap();
    let profile = directory.path().join("profile");
    let folder = directory.path().join("games");
    std::fs::create_dir(&folder).unwrap();
    for (name, last) in [("Alpha.z64", 1), ("Beta.z64", 2)] {
        let mut rom = ROM.to_vec();
        *rom.last_mut().unwrap() ^= last;
        std::fs::write(folder.join(name), rom).unwrap();
    }
    std::fs::create_dir(&profile).unwrap();
    pinch64_player::save_folder(&profile, &folder, None).unwrap();
    let (ui, app) = connect(&profile);
    let press = |command| {
        app::menu::navigate(&ui, Phase::Home, Pending::None, vec![command]);
        settle();
    };
    let actions = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));

    // Back has nothing to leave on Home. A second game mustn't start while
    // one opens.
    press(TogglePause);
    app::menu::navigate(&ui, Phase::Home, Pending::Opening, vec![Next, Activate]);
    assert!(!ui.get_library().showing);
    // Open game has the focus. Game setup, Games folder, past it and back.
    for command in [Next, ScrollDown, ScrollDown, ScrollUp, Activate] {
        press(command);
    }
    assert!(ui.get_library().showing);
    checked(&ui, LibraryStatus::Ready);
    // Up and down stay in the list. Left and right leave it.
    for command in [ScrollDown, ScrollDown, ScrollDown, ScrollUp] {
        press(command);
    }
    assert!(shows(&ui, "1 of 2. Alpha.z64"));
    let seen = actions.clone();
    ui.on_library_action(move |action, row, _| seen.borrow_mut().push((action, row)));
    press(Activate);
    assert_eq!(actions.take(), [(LibraryAction::Open, 0)]);
    // Outside the list, up and down move like left and right.
    press(Next);
    press(ScrollDown);
    press(ScrollUp);
    press(Previous);
    press(ScrollDown);
    assert!(shows(&ui, "2 of 2. Beta.z64"));
    press(Activate);
    assert_eq!(actions.take(), [(LibraryAction::Open, 1)]);
    press(TogglePause);
    assert_eq!(actions.take(), [(LibraryAction::Back, 0)]);
    app::Desktop::finish(app).unwrap();
    ui.hide().unwrap();
}

/// A ZIP with two games.
fn several() -> Vec<u8> {
    let mut second = ROM.to_vec();
    *second.last_mut().unwrap() ^= 0x40;
    let mut archive = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, bytes) in [("a.z64", ROM), ("b.z64", &second)] {
        archive
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(&mut archive, bytes).unwrap();
    }
    archive.finish().unwrap().into_inner()
}

fn type_text(ui: &AppWindow, text: &str) {
    for letter in text.chars() {
        for event in [
            WindowEvent::KeyPressed {
                text: letter.into(),
            },
            WindowEvent::KeyReleased {
                text: letter.into(),
            },
        ] {
            ui.window().dispatch_event(event);
        }
    }
    settle();
}

#[test]
fn search_and_favorites_follow_the_game() {
    i_slint_backend_testing::init_no_event_loop();
    let directory = tempfile::tempdir().unwrap();
    let profile = directory.path().join("profile");
    let folder = directory.path().join("games");
    std::fs::create_dir_all(folder.join("Racing")).unwrap();
    std::fs::create_dir(&profile).unwrap();
    for (index, name) in ["Alpha One.z64", "Beta.z64", "Racing/Gamma.z64"]
        .into_iter()
        .enumerate()
    {
        let mut game = ROM.to_vec();
        *game.last_mut().unwrap() ^= index as u8;
        std::fs::write(folder.join(name), game).unwrap();
    }
    pinch64_player::save_folder(&profile, &folder, None).unwrap();
    let (ui, app) = connect(&profile);
    button(&ui, "Games folder…").invoke_accessible_default_action();
    checked(&ui, LibraryStatus::Ready);
    assert_eq!(rows(&ui), ["Alpha One.z64", "Beta.z64", "Gamma.z64"]);
    let enabled = |label: &str| button(&ui, label).accessible_enabled() == Some(true);
    let selected = |label: &str| {
        ElementHandle::find_by_accessible_label(&ui, label)
            .next()
            .is_some_and(|row| row.accessible_item_selected() == Some(true))
    };
    assert!(!enabled("Add favorite"));

    // Select Beta, then search for something else. Letters go to the field.
    key(&ui, Key::DownArrow);
    key(&ui, Key::DownArrow);
    assert!(selected("2 of 3. Beta.z64"));
    key(&ui, Key::Backtab);
    type_text(&ui, "one ALPHA");
    assert_eq!(rows(&ui), ["Alpha One.z64"]);
    assert!(shows(&ui, "1 game found"));
    // The hidden game is not selected, and nothing else is in its place.
    assert!(!enabled("Open selected game") && !enabled("Add favorite"));
    // Enter goes to the list. It opens nothing, however long it is held.
    let hold = |repeat: bool| {
        let text = Key::Return.into();
        ui.window().dispatch_event(if repeat {
            WindowEvent::KeyPressRepeated { text }
        } else {
            WindowEvent::KeyPressed { text }
        });
    };
    hold(false);
    settle();
    hold(true);
    settle();
    ui.window().dispatch_event(WindowEvent::KeyReleased {
        text: Key::Return.into(),
    });
    settle();
    assert!(ui.get_library().showing);
    assert!(selected("1 of 1. Alpha One.z64") && enabled("Open selected game"));

    // Escape clears the search, and the selection follows its game.
    key(&ui, Key::Escape);
    assert!(ui.get_library().showing);
    assert_eq!(rows(&ui).len(), 3);
    assert!(selected("1 of 3. Alpha One.z64"));
    // A folder name finds what is in it. Down goes to the list too.
    key(&ui, Key::Backtab);
    type_text(&ui, "racing");
    assert_eq!(rows(&ui), ["Gamma.z64"]);
    type_text(&ui, "x");
    assert!(rows(&ui).is_empty() && shows(&ui, "No games match your search."));
    key(&ui, Key::Return);
    key(&ui, Key::Return);
    assert!(ui.get_library().showing);
    key(&ui, Key::Escape);
    key(&ui, Key::Backtab);
    type_text(&ui, "gamma");
    key(&ui, Key::DownArrow);
    assert!(selected("1 of 1. Gamma.z64"));

    // A favorite goes to the top, and the button keeps focus on it.
    button(&ui, "Add favorite").invoke_accessible_default_action();
    settle();
    key(&ui, Key::Escape);
    assert_eq!(
        rows(&ui),
        ["Gamma.z64 (favorite)", "Alpha One.z64", "Beta.z64"]
    );
    assert!(selected("1 of 3. Gamma.z64 (favorite)"));
    assert!(enabled("Remove favorite"));
    // A row from before the change marks nothing.
    let stale = ui.get_library().key;
    button(&ui, "Check again").invoke_accessible_default_action();
    ui.invoke_library_action(LibraryAction::Favorite, 1, stale);
    checked(&ui, LibraryStatus::Ready);
    assert_eq!(rows(&ui).len(), 3);
    assert!(!rows(&ui)[1].contains("favorite"));

    // It outlives a new name and a new index.
    std::fs::rename(folder.join("Racing/Gamma.z64"), folder.join("Zeta.z64")).unwrap();
    app::Desktop::finish(app).unwrap();
    ui.hide().unwrap();
    std::fs::remove_file(profile.join("library.bin")).unwrap();
    let (ui, app) = connect(&profile);
    button(&ui, "Games folder…").invoke_accessible_default_action();
    checked(&ui, LibraryStatus::Ready);
    assert_eq!(
        rows(&ui),
        ["Zeta.z64 (favorite)", "Alpha One.z64", "Beta.z64"]
    );

    // The button is about the selected game at once, with no other event.
    std::fs::write(folder.join("Many.zip"), several()).unwrap();
    check_again(&ui, LibraryStatus::Ready);
    assert_eq!(rows(&ui).len(), 4);
    let enabled = |label: &str| button(&ui, label).accessible_enabled() == Some(true);
    for (add, enabled_now) in [(false, true), (true, true), (true, true), (true, false)] {
        key(&ui, Key::DownArrow);
        assert_eq!(shows(&ui, "Add favorite"), add);
        assert_eq!(shows(&ui, "Remove favorite"), !add);
        let label = if add {
            "Add favorite"
        } else {
            "Remove favorite"
        };
        assert_eq!(enabled(label), enabled_now);
    }
    key(&ui, Key::UpArrow);
    assert!(enabled("Add favorite"));
    std::fs::remove_file(folder.join("Many.zip")).unwrap();
    check_again(&ui, LibraryStatus::Ready);
    key(&ui, Key::Home);

    // By keyboard: from the list past Add picture, Done, Choose folder and
    // Check again.
    for _ in 0..5 {
        key(&ui, Key::Tab);
    }
    key(&ui, Key::Return);
    assert_eq!(rows(&ui), ["Alpha One.z64", "Beta.z64", "Zeta.z64"]);
    key(&ui, Key::Return);
    assert_eq!(rows(&ui)[0], "Zeta.z64 (favorite)", "focus stayed");

    // A damaged file is not replaced, and the panel says so.
    let file = profile.join("favorites.bin");
    std::fs::write(&file, b"damaged").unwrap();
    key(&ui, Key::Return);
    assert_eq!(ui.get_library().status, LibraryStatus::FavoriteNotSaved);
    assert_eq!(rows(&ui)[0], "Zeta.z64 (favorite)");
    assert_eq!(std::fs::read(&file).unwrap(), b"damaged");
    app::Desktop::finish(app).unwrap();
    ui.hide().unwrap();
    let (ui, app) = connect(&profile);
    assert_ne!(ui.get_settings_warning(), "");
    app::Desktop::finish(app).unwrap();
    ui.hide().unwrap();
}

#[test]
fn a_recent_game_that_moved_in_the_folder_is_found_again() {
    use pinch64_player::library::{Index, Kind};
    use pinch64_player::{Played, Recent};
    i_slint_backend_testing::init_no_event_loop();
    let directory = tempfile::tempdir().unwrap();
    let profile = directory.path().join("profile");
    let folder = directory.path().join("games");
    std::fs::create_dir_all(folder.join("Racing")).unwrap();
    let old = folder.join("Old.z64");
    std::fs::write(&old, ROM).unwrap();
    let mut index = Index::load(&profile, &folder);
    index.scan(&Default::default(), |_, _, _| {}).unwrap();
    let Kind::Game { digest, .. } = index.games()[0].kind else {
        panic!("not a game");
    };
    for (path, digest) in [(&old, Some(digest)), (&folder.join("Lost.z64"), None)] {
        let path = path.clone();
        Recent::add(
            &profile,
            &Played {
                member: None,
                transfers: Default::default(),
                path,
                digest,
                patched: None,
                add_on: None,
            },
        )
        .unwrap();
    }
    pinch64_player::save_folder(&profile, &folder, None).unwrap();
    let recent = |ui: &AppWindow| {
        ui.get_recent_games()
            .iter()
            .map(|game| (game.label.to_string(), game.found))
            .collect::<Vec<_>>()
    };

    // Nothing is checked for a game that is there, or can't be told.
    let (ui, app) = connect(&profile);
    until(&ui, "the lost game shows", || !recent(&ui)[0].1);
    for _ in 0..20 {
        ui.invoke_observe(false);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!profile.join("library.bin").exists());
    app::Desktop::finish(app).unwrap();
    ui.hide().unwrap();

    // Renamed, moved and packed in another byte order between two runs.
    std::fs::remove_file(&old).unwrap();
    let swapped: Vec<u8> = ROM
        .as_chunks()
        .0
        .iter()
        .flat_map(|&[a, b]| [b, a])
        .collect();
    std::fs::write(folder.join("Racing/New.v64"), swapped).unwrap();
    let (ui, app) = connect(&profile);
    key(&ui, Key::Tab);
    until(&ui, "the moved game shows", || {
        recent(&ui)[1] == ("New.v64".into(), true)
    });
    assert!(!ui.get_library().showing && ui.get_library().key.is_empty());
    assert_eq!(recent(&ui)[0], ("Lost.z64".into(), false));
    // The panel still starts with its own check.
    button(&ui, "Games folder…").invoke_accessible_default_action();
    checked(&ui, LibraryStatus::Ready);
    assert_eq!(rows(&ui), ["New.v64"]);
    key(&ui, Key::Escape);
    app::Desktop::finish(app).unwrap();
    ui.hide().unwrap();
    let games = Recent::load(&profile).unwrap();
    assert_eq!(games.games()[1].path, folder.join("Racing/New.v64"));
    assert_eq!(games.games()[1].digest, Some(digest));
}

#[test]
fn leaving_the_panel_early_still_finds_a_moved_game() {
    use pinch64_player::library::{Index, Kind};
    use pinch64_player::{Played, Recent};
    i_slint_backend_testing::init_no_event_loop();
    let directory = tempfile::tempdir().unwrap();
    let profile = directory.path().join("profile");
    let folder = directory.path().join("games");
    std::fs::create_dir(&folder).unwrap();
    let file = folder.join("New.z64");
    std::fs::write(&file, ROM).unwrap();
    let mut index = Index::load(&profile, &folder);
    index.scan(&Default::default(), |_, _, _| {}).unwrap();
    let Kind::Game { digest, .. } = index.games()[0].kind else {
        panic!("not a game");
    };
    let old = Played {
        member: None,
        transfers: Default::default(),
        path: folder.join("Old.z64"),
        digest: Some(digest),
        patched: None,
        add_on: None,
    };
    Recent::add(&profile, &old).unwrap();
    pinch64_player::save_folder(&profile, &folder, None).unwrap();
    // The search at startup ends without the game and stores its list.
    std::fs::remove_file(&file).unwrap();
    let (ui, app) = connect(&profile);
    until(&ui, "the first search ends", || {
        profile.join("library.bin").exists()
    });
    std::fs::write(&file, ROM).unwrap();
    button(&ui, "Games folder…").invoke_accessible_default_action();
    ui.invoke_library_action(LibraryAction::Back, 0, "".into());
    until(&ui, "the moved game shows", || {
        let game = ui.get_recent_games().row_data(0).unwrap();
        game.found && game.label == "New.z64"
    });
    app::Desktop::finish(app).unwrap();
    ui.hide().unwrap();
}

#[test]
fn a_picture_belongs_to_the_selected_game() {
    use pinch64_player::artwork;
    use pinch64_player::library::{Index, Kind};
    i_slint_backend_testing::init_no_event_loop();
    let directory = tempfile::tempdir().unwrap();
    let profile = directory.path().join("profile");
    let folder = directory.path().join("games");
    std::fs::create_dir(&folder).unwrap();
    let mut other = ROM.to_vec();
    *other.last_mut().unwrap() ^= 0x80;
    std::fs::write(folder.join("Alpha.z64"), ROM).unwrap();
    std::fs::write(folder.join("Beta.z64"), other).unwrap();
    std::fs::write(folder.join("Many.zip"), several()).unwrap();
    let mut index = Index::load(&profile, &folder);
    index.scan(&Default::default(), |_, _, _| {}).unwrap();
    let [digest, beta] = [0, 1].map(|game| match index.games()[game].kind {
        Kind::Game { digest, .. } => digest,
        _ => panic!("not a game"),
    });
    let brand = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/brand/pinch64-256.png");
    artwork::add(&profile, &digest, &brand).unwrap();
    pinch64_player::save_folder(&profile, &folder, None).unwrap();

    let (ui, app) = connect(&profile);
    button(&ui, "Games folder…").invoke_accessible_default_action();
    checked(&ui, LibraryStatus::Ready);
    let enabled = |label: &str| button(&ui, label).accessible_enabled() == Some(true);
    let picture = "Picture of the selected game";
    assert!(!enabled("Add picture…") && !shows(&ui, picture));
    key(&ui, Key::DownArrow);
    until(&ui, "the picture shows", || {
        ui.get_library().picture == PictureState::Shown
    });
    assert!(shows(&ui, picture) && enabled("Remove picture"));
    assert_eq!(ui.get_library_picture().size().width, 256);
    // Not for a moment on another game, or on a ZIP with several.
    key(&ui, Key::DownArrow);
    assert!(!shows(&ui, picture) && enabled("Add picture…"));
    assert_eq!(ui.get_library_picture().size().width, 0);
    key(&ui, Key::DownArrow);
    assert!(!enabled("Add picture…"));
    key(&ui, Key::Home);
    until(&ui, "the picture is back", || {
        ui.get_library().picture == PictureState::Shown
    });

    // An action for other rows does nothing. Focus stays on the button.
    ui.invoke_library_action(LibraryAction::RemovePicture, 0, "0".into());
    assert_eq!(ui.get_library().picture, PictureState::Shown);
    key(&ui, Key::Tab);
    key(&ui, Key::Return);
    assert!(!shows(&ui, picture) && enabled("Add picture…"));
    assert_eq!(artwork::load(&profile, &digest).unwrap(), None);
    assert!(brand.is_file());
    key(&ui, Key::Return);
    assert_eq!(ui.get_library().status, LibraryStatus::NoPicker);

    // A press that began while the picture was still read removes nothing.
    for mouse in [false, true] {
        artwork::add(&profile, &digest, &brand).unwrap();
        key(&ui, Key::Backtab);
        key(&ui, Key::DownArrow);
        until(&ui, "the other game has none", || {
            ui.get_library().picture == PictureState::None
        });
        key(&ui, Key::Home);
        key(&ui, Key::Tab);
        assert_eq!(ui.get_library().picture, PictureState::Loading);
        let add = button(&ui, "Add picture…");
        let (corner, size) = (add.absolute_position(), add.size());
        let position =
            slint::LogicalPosition::new(corner.x + size.width / 2., corner.y + size.height / 2.);
        let text = slint::SharedString::from(Key::Return);
        let button = PointerEventButton::Left;
        ui.window().dispatch_event(if mouse {
            WindowEvent::PointerPressed { position, button }
        } else {
            WindowEvent::KeyPressed { text: text.clone() }
        });
        until(&ui, "the picture arrives", || {
            ui.get_library().picture == PictureState::Shown
        });
        ui.window().dispatch_event(if mouse {
            WindowEvent::PointerReleased { position, button }
        } else {
            WindowEvent::KeyReleased { text }
        });
        settle();
        assert_eq!(ui.get_library().picture, PictureState::Shown, "{mouse}");
        assert!(artwork::load(&profile, &digest).unwrap().is_some());
        // The next whole press does remove it.
        key(&ui, Key::Return);
        assert_eq!(ui.get_library().picture, PictureState::None, "{mouse}");
    }

    // A failure shows during a search too, until the search changes.
    artwork::add(&profile, &digest, &brand).unwrap();
    key(&ui, Key::Backtab);
    key(&ui, Key::DownArrow);
    key(&ui, Key::Home);
    ui.invoke_library_search("alpha".into());
    until(&ui, "the picture shows in a search", || {
        ui.get_library().picture == PictureState::Shown
    });
    let copies = profile.join(artwork::FOLDER);
    let copy = std::fs::read_dir(&copies).unwrap().next().unwrap();
    let copy = copy.unwrap().path();
    std::fs::remove_file(&copy).unwrap();
    std::fs::create_dir(&copy).unwrap();
    let remove = |ui: &AppWindow| {
        let library = ui.get_library();
        ui.invoke_library_action(LibraryAction::RemovePicture, library.selected, library.key);
        ui.invoke_observe(false);
        settle();
    };
    remove(&ui);
    assert_eq!(ui.get_library().status, LibraryStatus::PictureNotSaved);
    assert!(shows(
        &ui,
        "Couldn’t change the picture. Check the profile folder."
    ));
    ui.invoke_library_search("".into());
    ui.invoke_observe(false);
    settle();
    assert_eq!(ui.get_library().status, LibraryStatus::Ready);
    std::fs::remove_dir(&copy).unwrap();

    // A game without one shows where it ended, and can still get one.
    app::leave_off(&profile, &beta);
    key(&ui, Key::Backtab);
    key(&ui, Key::DownArrow);
    key(&ui, Key::Home);
    key(&ui, Key::DownArrow);
    until(&ui, "where the game ended shows", || {
        ui.get_library().picture == PictureState::LeftOff
    });
    assert!(shows(&ui, "Where you left off in the selected game") && !shows(&ui, picture));
    assert_eq!(ui.get_library_picture().size().width, 320);
    assert!(enabled("Add picture…"));
    key(&ui, Key::Tab);
    key(&ui, Key::Return);
    assert_eq!(ui.get_library().status, LibraryStatus::NoPicker);

    // A narrow window has the button but not the picture.
    artwork::add(&profile, &digest, &brand).unwrap();
    key(&ui, Key::Backtab);
    key(&ui, Key::DownArrow);
    key(&ui, Key::Home);
    until(&ui, "the new picture shows", || {
        ui.get_library().picture == PictureState::Shown
    });
    ui.window().set_size(LogicalSize::new(420., 400.));
    settle();
    assert!(!shows(&ui, picture) && enabled("Remove picture"));
    app::Desktop::finish(app).unwrap();
    ui.hide().unwrap();
}

#[test]
fn a_gamepad_finds_the_games_folder_without_the_systems_window() {
    use crate::FolderStatus;
    use pinch64_player::{MenuCommand, Pending, Phase};

    i_slint_backend_testing::init_no_event_loop();
    let directory = tempfile::tempdir().unwrap();
    let profile = directory.path().join("profile");
    let (old, new) = (directory.path().join("old"), directory.path().join("roms"));
    for folder in [&profile, &old, &new.join("more")] {
        std::fs::create_dir_all(folder).unwrap();
    }
    std::fs::write(new.join("Beta.z64"), ROM).unwrap();
    pinch64_player::save_folder(&profile, &old, None).unwrap();
    let (ui, app) = connect(&profile);
    button(&ui, "Games folder…").invoke_accessible_default_action();
    checked(&ui, LibraryStatus::Ready);
    let press = |command| {
        app::menu::navigate(&ui, Phase::Home, Pending::None, vec![command]);
        settle();
    };
    let ready = |folder: &Path| {
        until(&ui, "the folder is read", || {
            ui.get_folders().status == FolderStatus::Ready
        });
        assert_eq!(ui.get_folders().folder, folder.to_str().unwrap());
    };
    // From the list past Add picture, which is off, and Done.
    press(MenuCommand::Next);
    press(MenuCommand::Next);
    press(MenuCommand::Activate);
    assert!(ui.get_folders().showing);
    ready(&old);
    assert!(shows(&ui, "No game files or folders here."));

    // An empty folder has no row to open. Go up, where its row is selected.
    press(MenuCommand::Activate);
    assert_eq!(ui.get_folders().folder, old.to_str().unwrap());
    for _ in 0..3 {
        press(MenuCommand::Next);
    }
    press(MenuCommand::Activate);
    ready(directory.path());
    assert!(shows(&ui, "1 of 3. old"));
    assert_eq!(ui.get_folders().selected, 0);
    // Back to the list, down to the last row and into it.
    for _ in 0..3 {
        press(MenuCommand::Previous);
    }
    press(MenuCommand::ScrollDown);
    press(MenuCommand::ScrollDown);
    press(MenuCommand::Activate);
    ready(&new);
    assert!(shows(&ui, "1 game file here"));
    // Its first row is selected, so another press goes on into it.
    press(MenuCommand::Activate);
    ready(&new.join("more"));
    ui.invoke_folder_action(crate::FolderAction::Up, 0, ui.get_folders().key);
    ready(&new);

    // An action for rows that were replaced does nothing.
    ui.invoke_folder_action(crate::FolderAction::Up, 0, "1".into());
    assert_eq!(ui.get_folders().folder, new.to_str().unwrap());
    // Back leaves the folder in use as it was, on the button that asked.
    press(MenuCommand::TogglePause);
    assert!(!ui.get_folders().showing);
    assert_eq!(ui.get_library().folder, old.to_str().unwrap());

    press(MenuCommand::Activate);
    ready(&old);
    ui.invoke_folder_action(crate::FolderAction::Up, 0, ui.get_folders().key);
    ready(directory.path());
    ui.invoke_folder_action(crate::FolderAction::Enter, 2, ui.get_folders().key);
    ready(&new);
    for _ in 0..4 {
        press(MenuCommand::Next);
    }
    press(MenuCommand::Activate);
    assert!(!ui.get_folders().showing);
    checked(&ui, LibraryStatus::Ready);
    assert_eq!(ui.get_library().folder, new.to_str().unwrap());
    assert_eq!(rows(&ui), ["Beta.z64"]);

    // The page behind keeps its search.
    ui.invoke_library_search("nothing like it".into());
    assert!(rows(&ui).is_empty());
    ui.set_by_gamepad(true);
    ui.invoke_library_action(LibraryAction::ChooseFolder, 0, "".into());
    ui.set_by_gamepad(false);
    ready(&new);
    press(MenuCommand::TogglePause);
    assert!(ui.get_library().searching && rows(&ui).is_empty());

    // A folder that is gone says so, and Up still leads out of it.
    std::fs::remove_dir_all(&new).unwrap();
    ui.set_by_gamepad(true);
    ui.invoke_library_action(LibraryAction::ChooseFolder, 0, "".into());
    ui.set_by_gamepad(false);
    until(&ui, "the folder fails", || {
        ui.get_folders().status == FolderStatus::Unreadable
    });
    let use_it = || button(&ui, "Use this folder").accessible_enabled();
    assert_eq!(use_it(), Some(false));
    ui.invoke_folder_action(crate::FolderAction::Up, 0, ui.get_folders().key);
    ready(directory.path());
    assert_eq!(use_it(), Some(true));

    // The places to start from are one press away. Their list has focus,
    // because the button that led there is off.
    settle();
    press(MenuCommand::Next);
    press(MenuCommand::Next);
    press(MenuCommand::Activate);
    until(&ui, "the places are listed", || {
        ui.get_folders().status == FolderStatus::Ready
    });
    assert_eq!(ui.get_folders().folder, "");
    // The focused list already describes the places.
    assert!(
        !ElementHandle::find_by_accessible_label(&ui, "Choose where to look.")
            .any(|e| e.accessible_live_region()
                == Some(i_slint_backend_testing::AccessibleLiveness::Polite))
    );
    press(MenuCommand::Activate);
    until(&ui, "the first place opens", || {
        ui.get_folders().status == FolderStatus::Ready
    });
    assert_ne!(ui.get_folders().folder, "");

    // They are also above the last folder.
    while !ui.get_folders().folder.is_empty() {
        ui.invoke_folder_action(crate::FolderAction::Up, 0, ui.get_folders().key);
        until(&ui, "the folder is read", || {
            ui.get_folders().status == FolderStatus::Ready
        });
    }
    assert_eq!(use_it(), Some(false));
    assert!(ui.get_folder_rows().row_count() > 0);
    app::Desktop::finish(app).unwrap();
}

#[test]
fn a_gamepad_opens_a_file_from_home_and_from_game_setup() {
    use crate::FolderStatus;
    use pinch64_player::{MenuCommand, Pending, Phase};

    i_slint_backend_testing::init_no_event_loop();
    let directory = tempfile::tempdir().unwrap();
    let profile = directory.path().join("profile");
    let games = directory.path().join("games");
    std::fs::create_dir_all(games.join("more")).unwrap();
    std::fs::create_dir(&profile).unwrap();
    for name in ["bad.z64", "Fix.BPS", "notes.txt"] {
        std::fs::write(games.join(name), b"nothing").unwrap();
    }
    pinch64_player::save_folder(&profile, &games, None).unwrap();
    let (ui, app) = connect(&profile);
    let press = |command| {
        app::menu::navigate(&ui, Phase::Home, Pending::None, vec![command]);
        settle();
    };
    let files = || {
        until(&ui, "the folder is read", || {
            ui.get_folders().status == FolderStatus::Ready
        });
        assert!(ui.get_folders().showing && ui.get_screen().modal);
        assert_eq!(Path::new(ui.get_folders().folder.as_str()), games);
        ui.get_folder_rows()
            .iter()
            .map(|row| row.text.to_string())
            .collect::<Vec<_>>()
    };

    // Home starts on Open game. Back leaves the list, on the same button.
    for _ in 0..2 {
        press(MenuCommand::Activate);
        let all = ["more (folder)", "bad.z64", "Fix.BPS", "notes.txt"];
        assert_eq!(files(), all);
        assert!(shows(&ui, "3 files to choose"));
        press(MenuCommand::TogglePause);
        assert!(!ui.get_folders().showing && !ui.get_screen().modal);
    }

    // Opening the first folder keeps the same list index focused. Its new
    // name needs to reach the reader with the count, even without a focus event.
    std::fs::write(games.join("more/Probe.z64"), ROM).unwrap();
    press(MenuCommand::Activate);
    files();
    press(MenuCommand::Activate);
    until(&ui, "the first folder opens", || {
        ui.get_folders().status == FolderStatus::Ready && ui.get_folders().folder.ends_with("more")
    });
    assert!(
        ElementHandle::find_by_accessible_label(&ui, "1 file to choose\nProbe.z64")
            .any(|e| e.accessible_live_region()
                == Some(i_slint_backend_testing::AccessibleLiveness::Polite))
    );
    // A focus update can arrive alongside the live result.
    let list = ElementHandle::find_by_element_id(&ui, "FolderPanel::list")
        .next()
        .unwrap();
    assert_ne!(
        list.accessible_description().as_deref(),
        Some("1 file to choose")
    );
    press(MenuCommand::TogglePause);

    // A patch, and then the game for it. Cancelling the second one opens
    // nothing and goes back to the row that asked.
    button(&ui, "Game setup…").invoke_accessible_default_action();
    settle();
    ui.set_by_gamepad(true);
    ui.invoke_setup_action(
        crate::SetupAction::OpenPatched,
        0,
        crate::SetupChoice::Auto,
        ui.get_setup().key,
    );
    ui.set_by_gamepad(false);
    for _ in 0..2 {
        assert_eq!(files(), ["more (folder)", "Fix.BPS"]);
        let patch = ui.get_folders().title;
        press(MenuCommand::ScrollDown);
        press(MenuCommand::Activate);
        assert_eq!(files(), ["more (folder)", "bad.z64"]);
        assert_ne!(ui.get_folders().title, patch);
        press(MenuCommand::TogglePause);
        assert!(!ui.get_folders().showing && !ui.get_screen().modal);
        assert_eq!(ui.get_screen().status, "");
        // A returned row may already be visible. A fresh press opens
        // its picker then; another press would enter the first folder.
        // Only use a second press when a hidden row had to be revealed.
        assert_eq!(ui.get_setup().focus, crate::SetupAction::OpenPatched);
        let scroll = ElementHandle::find_by_element_id(&ui, "SetupPanel::scroll")
            .next()
            .expect("visible setup");
        let row = button(&ui, "Open with a patch…");
        let top = row.absolute_position().y - scroll.absolute_position().y;
        let visible = top >= -1. && top + row.size().height <= scroll.size().height + 1.;
        press(MenuCommand::Activate);
        if !ui.get_folders().showing {
            assert!(
                !visible,
                "a visible returned row must open on the first press"
            );
            assert_eq!(ui.get_setup().focus, crate::SetupAction::OpenPatched);
            within_scroll(&ui, "SetupPanel", "Open with a patch…");
            press(MenuCommand::Activate);
        }
        assert!(ui.get_folders().showing);
    }
    assert_eq!(files(), ["more (folder)", "Fix.BPS"]);
    press(MenuCommand::TogglePause);
    ui.invoke_setup_action(
        crate::SetupAction::Back,
        0,
        crate::SetupChoice::Auto,
        ui.get_setup().key,
    );
    settle();

    // Home takes a patch too, and then its game.
    let title = ui.global::<crate::PlayerMessages>().get_patch_game_title();
    ui.set_by_gamepad(true);
    ui.invoke_request(Intent::OpenGame);
    ui.set_by_gamepad(false);
    files();
    press(MenuCommand::ScrollDown);
    press(MenuCommand::ScrollDown);
    press(MenuCommand::Activate);
    assert_eq!(files(), ["more (folder)", "bad.z64"]);
    assert_eq!(ui.get_folders().title, title);
    press(MenuCommand::ScrollDown);
    press(MenuCommand::Activate);
    assert_eq!(ui.get_game_name(), "bad.z64 with Fix.BPS");
    until(&ui, "the open fails", || !ui.get_screen().status.is_empty());

    // The file that is chosen opens.
    ui.set_by_gamepad(true);
    ui.invoke_request(Intent::OpenGame);
    ui.set_by_gamepad(false);
    files();
    press(MenuCommand::ScrollDown);
    press(MenuCommand::Activate);
    assert!(!ui.get_folders().showing);
    assert_eq!(ui.get_game_name(), "bad.z64");
    until(&ui, "the open fails", || !ui.get_screen().status.is_empty());
    assert!(!ui.get_screen().modal);

    // Closing the window with the list open waits for no choice.
    ui.set_by_gamepad(true);
    ui.invoke_request(Intent::OpenGame);
    ui.set_by_gamepad(false);
    files();

    app::Desktop::finish(app).unwrap();
}

#[test]
fn a_gamepad_saves_a_report_in_the_folder_it_chooses() {
    use crate::{FolderStatus, ReportAction, ReportStep};
    use pinch64_player::{MenuCommand, Pending, Phase};

    i_slint_backend_testing::init_no_event_loop();
    let directory = tempfile::tempdir().unwrap();
    let profile = directory.path().join("profile");
    let folder = directory.path().join("reports");
    std::fs::create_dir(&profile).unwrap();
    std::fs::create_dir(&folder).unwrap();
    pinch64_player::save_folder(&profile, &folder, None).unwrap();
    let (ui, app) = connect(&profile);
    let press = |command| {
        app::menu::navigate(&ui, Phase::Home, Pending::None, vec![command]);
        settle();
    };
    ui.invoke_report_action(ReportAction::Show, "".into());
    // The first report hashes this large test program.
    let start = std::time::Instant::now();
    while ui.get_report().step == ReportStep::Preparing {
        assert!(start.elapsed() < Duration::from_secs(60));
        ui.invoke_observe(false);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(ui.get_report().step, ReportStep::Preview);
    settle();
    // Close report has the focus first, and Save report follows.
    press(MenuCommand::Next);
    for (cancel, name) in [
        (true, ""),
        (false, "Pinch64-report.json"),
        (false, "Pinch64-report-2.json"),
    ] {
        press(MenuCommand::Activate);
        until(&ui, "the folder is read", || {
            ui.get_folders().showing && ui.get_folders().status == FolderStatus::Ready
        });
        assert_eq!(ui.get_folders().folder, folder.to_str().unwrap());
        if cancel {
            press(MenuCommand::TogglePause);
            assert_eq!(ui.get_report().step, ReportStep::NoSelection);
            continue;
        }
        for _ in 0..4 {
            press(MenuCommand::Next);
        }
        press(MenuCommand::Activate);
        until(&ui, "the report is saved", || {
            ui.get_report().step == ReportStep::Saved
        });
        assert!(shows(&ui, &format!("Report saved as {name}.")));
        let saved = std::fs::read_to_string(folder.join(name)).unwrap();
        assert_eq!(ui.get_report().content.as_str(), saved);
    }
    assert_eq!(folder.read_dir().unwrap().count(), 2);
    app::Desktop::finish(app).unwrap();
}

#[test]
fn a_gamepad_types_a_search() {
    use pinch64_player::MenuCommand::{
        Activate, Next, Previous, ScrollDown, ScrollUp, TogglePause,
    };
    use pinch64_player::{Pending, Phase};

    i_slint_backend_testing::init_no_event_loop();
    let directory = tempfile::tempdir().unwrap();
    let profile = directory.path().join("profile");
    let games = directory.path().join("games");
    std::fs::create_dir(&profile).unwrap();
    std::fs::create_dir(&games).unwrap();
    for (number, name) in ["Alpha 2.z64", "Beta.z64"].iter().enumerate() {
        let mut rom = ROM.to_vec();
        rom[0x1010] ^= number as u8;
        std::fs::write(games.join(name), rom).unwrap();
    }
    pinch64_player::save_folder(&profile, &games, None).unwrap();
    let (ui, app) = connect(&profile);
    button(&ui, "Games folder…").invoke_accessible_default_action();
    checked(&ui, LibraryStatus::Ready);
    assert_eq!(rows(&ui).len(), 2);
    let press = |commands: &[_]| {
        for command in commands {
            app::menu::navigate(&ui, Phase::Home, Pending::None, vec![*command]);
            settle();
        }
    };
    let typing = || ui.get_typing();
    let text = || ui.global::<crate::Typing>().get_text();

    // Cancel leaves the field as it was, with the focus.
    press(&[Previous, Activate]);
    assert!(typing());
    press(&[ScrollDown, Activate]);
    assert_eq!(text(), "a");
    press(&[TogglePause]);
    assert!(!typing() && rows(&ui).len() == 2);

    // It starts on Q again. A row goes around, and so do the columns. The
    // row below the letters has four wide keys.
    press(&[Activate, ScrollDown, Activate, Previous, Activate]);
    assert_eq!(text(), "a-");
    press(&[Next, ScrollDown, ScrollDown, Next, Activate]);
    assert_eq!(text(), "a");
    press(&[Previous, Activate, ScrollDown, Activate]);
    assert_eq!(text(), "a 2");
    // A real keyboard types into it too.
    key(&ui, Key::Backspace);
    ui.window()
        .dispatch_event(WindowEvent::KeyPressed { text: "2".into() });
    key(&ui, Key::Shift);
    assert_eq!(text(), "a 2");
    // Done searches and goes to the games.
    press(&[ScrollUp, Previous, Activate]);
    assert!(!typing());
    assert_eq!(rows(&ui), ["Alpha 2.z64"]);
    assert_eq!(ui.get_library().selected, 0);

    // Another game takes over the first row, and is the one selected.
    press(&[Previous, Activate]);
    ui.global::<crate::Typing>().set_text("beta".into());
    press(&[ScrollUp, ScrollUp, Previous, Activate]);
    assert_eq!(rows(&ui), ["Beta.z64"]);
    assert_eq!(ui.get_library().selected, 0);

    // A question that covers the page keeps the keyboard and its text.
    press(&[Previous, Activate]);
    for modal in [true, false] {
        ui.set_screen(Screen {
            modal,
            ..ui.get_screen()
        });
        settle();
        assert_eq!(typing(), !modal);
    }
    assert_eq!(text(), "beta");
    press(&[TogglePause]);
    assert!(!typing() && ui.get_library().showing);

    // Return on a real keyboard still goes from the field to the list.
    key(&ui, Key::Return);
    assert!(!typing());

    // It goes away with its page.
    press(&[Previous, Activate]);
    assert!(typing());
    ui.invoke_library_action(LibraryAction::Back, 0, ui.get_library().key);
    settle();
    assert!(!typing() && !ui.global::<crate::Typing>().get_open());
    app::Desktop::finish(app).unwrap();
}
