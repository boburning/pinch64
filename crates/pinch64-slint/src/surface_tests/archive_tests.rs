// SPDX-License-Identifier: GPL-3.0-or-later

//! Use real text metrics and the menu command path for wrapped ZIP entries.

use super::*;
use i_slint_backend_testing::{TestingBackend, TestingBackendOptions};
use pinch64_player::{MenuCommand, Pending, Phase};
use slint::platform::{Key, WindowEvent};

fn draw(ui: &AppWindow) {
    for _ in 0..2 {
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(40));
        ui.window().take_snapshot().unwrap();
    }
}

fn key(ui: &AppWindow, key: Key) {
    ui.window()
        .dispatch_event(WindowEvent::KeyPressed { text: key.into() });
    ui.window()
        .dispatch_event(WindowEvent::KeyReleased { text: key.into() });
    draw(ui);
}

fn chooser(rows: &[String]) -> AppWindow {
    slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
        mock_time: true,
        threading: false,
        renderer_name: Some("software".into()),
    })))
    .unwrap();
    let ui = AppWindow::new().unwrap();
    ui.window().set_size(LogicalSize::new(420., 400.));
    ui.set_text_size(22.);
    ui.set_archive_key("7".into());
    ui.set_members(ModelRc::new(VecModel::from(
        rows.iter()
            .map(|s| StandardListViewItem::from(s.as_str()))
            .collect::<Vec<_>>(),
    )));
    ui.set_screen(Screen {
        home: true,
        waiting: true,
        choosing: true,
        ..Default::default()
    });
    ui.show().unwrap();
    draw(&ui);
    ui
}

#[test]
fn choosing_is_explicit_even_when_two_names_match() {
    let ui = chooser(&["Same".into(), "Same".into()]);
    let choices = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let log = choices.clone();
    ui.on_choose(move |token, row| log.borrow_mut().push((token, row)));
    assert_eq!(
        button(&ui, "Open selected game").accessible_enabled(),
        Some(false)
    );
    key(&ui, Key::Return);
    assert!(choices.borrow().is_empty());
    key(&ui, Key::UpArrow);
    let item = |label| {
        ElementHandle::find_by_accessible_label(&ui, label)
            .next()
            .unwrap()
    };
    let first = item("1 of 2. Same");
    let second = item("2 of 2. Same");
    assert_eq!(
        ElementHandle::find_by_accessible_label(&ui, "1. Same").count(),
        0
    );
    assert_eq!(first.accessible_item_selected(), Some(false));
    assert_eq!(second.accessible_item_selected(), Some(true));
    assert_eq!(second.accessible_item_index(), Some(1));
    assert_eq!(second.accessible_item_selectable(), Some(true));
    app::menu::navigate(
        &ui,
        Phase::Home,
        Pending::Choosing,
        vec![MenuCommand::Activate],
    );
    assert_eq!(choices.take(), [(slint::SharedString::from("7"), 1)]);
    first.invoke_accessible_default_action();
    draw(&ui);
    assert!(choices.borrow().is_empty());
    key(&ui, Key::Return);
    assert_eq!(choices.take(), [(slint::SharedString::from("7"), 0)]);

    // A new import request must start unselected even if the labels match.
    ui.set_archive_key("8".into());
    ui.set_recovery(RecoveryView {
        importing: true,
        ..Default::default()
    });
    draw(&ui);
    assert_eq!(button(&ui, "Import save").accessible_enabled(), Some(false));
    let actions = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let log = actions.clone();
    ui.on_request(move |action| log.borrow_mut().push(action));
    app::menu::navigate(
        &ui,
        Phase::Home,
        Pending::Choosing,
        vec![MenuCommand::Activate],
    );
    assert!(choices.borrow().is_empty());
    app::menu::navigate(&ui, Phase::Home, Pending::Choosing, vec![MenuCommand::Next]);
    draw(&ui);
    assert_eq!(first.accessible_item_selected(), Some(true));
    assert_eq!(button(&ui, "Import save").accessible_enabled(), Some(true));
    app::menu::navigate(
        &ui,
        Phase::Home,
        Pending::Choosing,
        vec![MenuCommand::TogglePause, MenuCommand::Activate],
    );
    assert_eq!(actions.take(), [Intent::CancelOpen]);
    assert!(choices.borrow().is_empty());
}

#[test]
fn read_an_oversized_name_before_moving_in_either_direction() {
    let tall = format!("{} - Revision 4.z64", "W".repeat(220));
    let ui = chooser(&[
        "Folder/One - Revision 1.z64".into(),
        "Folder/Two - Revision 2.z64".into(),
        "Folder/Three - Revision 3.z64".into(),
        tall.clone(),
        "Folder/Five - Revision 5.z64".into(),
    ]);
    let pick = |label: &str| {
        ElementHandle::find_by_accessible_label(&ui, label)
            .next()
            .unwrap_or_else(|| panic!("missing {label}"))
    };
    let list = pick("Games in this ZIP");
    assert_eq!(list.accessible_item_count(), Some(5));
    let height = list.size().height;
    let position = || {
        let row = pick(&format!("4 of 5. {tall}"));
        assert_eq!(row.accessible_item_selected(), Some(true));
        let y = row.absolute_position().y - list.absolute_position().y;
        (y, y + row.size().height - height)
    };
    for _ in 0..4 {
        key(&ui, Key::DownArrow);
    }
    let (top, bottom) = position();
    assert!(
        top.abs() <= 1. && bottom > height,
        "{top} {bottom} {height}"
    );
    let advance = |command| {
        app::menu::navigate(&ui, Phase::Home, Pending::Choosing, vec![command]);
        draw(&ui);
    };
    for _ in 0..24 {
        let before = position().1;
        if before <= 1. {
            break;
        }
        advance(MenuCommand::Next);
        let delta = before - position().1;
        assert!(delta > 0. && delta <= height / 2. + 1., "{delta}");
    }
    assert!(position().1.abs() <= 1.);
    advance(MenuCommand::Next);
    assert_eq!(
        pick("5 of 5. Folder/Five - Revision 5.z64").accessible_item_selected(),
        Some(true)
    );
    advance(MenuCommand::Previous);
    assert!(position().1.abs() <= 1.);
    for _ in 0..24 {
        let before = position().0;
        if before >= -1. {
            break;
        }
        key(&ui, Key::UpArrow);
        let delta = position().0 - before;
        assert!(delta > 0. && delta <= height / 2. + 1., "{delta}");
    }
    assert!(position().0.abs() <= 1.);
    key(&ui, Key::UpArrow);
    assert_eq!(
        pick("3 of 5. Folder/Three - Revision 3.z64").accessible_item_selected(),
        Some(true)
    );
}

#[test]
fn distant_rows_are_lazy_and_belong_to_one_request() {
    let mut names = (0..4096).map(|n| format!("Game {n}")).collect::<Vec<_>>();
    names[4095] = "W".repeat(200);
    let ui = chooser(&names);
    let is_lazy = || {
        let rows = i_slint_backend_testing::ElementQuery::from_root(&ui)
            .match_descendants()
            .find_all()
            .into_iter()
            .filter_map(|e| e.accessible_item_index())
            .collect::<std::collections::BTreeSet<_>>();
        assert!(
            (1..32).contains(&rows.len()),
            "instantiated {} distinct rows",
            rows.len()
        );
    };
    is_lazy();
    key(&ui, Key::End);
    is_lazy();
    let last = || {
        ElementHandle::find_by_accessible_label(&ui, &format!("4096 of 4096. {}", names[4095]))
            .next()
            .unwrap()
    };
    let row = last();
    assert_eq!(row.accessible_item_index(), Some(4095));
    assert_eq!(row.accessible_item_selected(), Some(true));
    let list = ElementHandle::find_by_accessible_label(&ui, "Games in this ZIP")
        .next()
        .unwrap();
    let bottom = list.absolute_position().y + list.size().height;
    assert!(row.size().height > list.size().height);
    let end = row.absolute_position().y + row.size().height;
    assert!((end - bottom).abs() <= 1., "{end} {bottom}");
    key(&ui, Key::UpArrow);
    assert!(last().absolute_position().y + last().size().height > bottom);
    key(&ui, Key::End);
    assert!((last().absolute_position().y + last().size().height - bottom).abs() <= 1.);
    key(&ui, Key::Home);
    is_lazy();
    let first = ElementHandle::find_by_accessible_label(&ui, "1 of 4096. Game 0")
        .next()
        .unwrap();
    assert_eq!(first.accessible_item_selected(), Some(true));
    ui.set_archive_key("8".into());
    draw(&ui);
    assert_eq!(
        button(&ui, "Open selected game").accessible_enabled(),
        Some(false)
    );
    assert_eq!(first.accessible_item_selected(), Some(false));
}

#[test]
fn rapid_moves_read_the_current_name_before_crossing_to_another_game() {
    rapid_moves("W".repeat(220), 0);
}

#[test]
fn rapid_moves_visit_two_short_rows() {
    rapid_moves("Short".into(), 1);
}

fn rapid_moves(name: String, expected: i32) {
    let label = format!("1 of 2. {name}");
    let ui = chooser(&[name, "Another title".into()]);
    let first = ElementHandle::find_by_accessible_label(&ui, &label)
        .next()
        .unwrap();
    let before = first.absolute_position().y;
    let chosen = std::rc::Rc::new(std::cell::Cell::new(-1));
    let log = chosen.clone();
    ui.on_choose(move |_, row| log.set(row));
    app::menu::navigate(
        &ui,
        Phase::Home,
        Pending::Choosing,
        vec![MenuCommand::Next, MenuCommand::Next, MenuCommand::Activate],
    );
    assert_eq!(chosen.get(), expected);
    if expected == 0 {
        draw(&ui);
        assert!(
            first.absolute_position().y < before,
            "must also scroll the oversized first row"
        );
    }
}

#[test]
fn controller_navigation_reclaims_the_list_before_activation() {
    let ui = chooser(&["One".into(), "Two".into()]);
    ui.set_recovery(RecoveryView {
        importing: true,
        ..Default::default()
    });
    let chosen = std::rc::Rc::new(std::cell::Cell::new(-1));
    let log = chosen.clone();
    ui.on_choose(move |_, row| log.set(row));
    for tabs in [2, 1] {
        key(&ui, Key::Home);
        for _ in 0..tabs {
            key(&ui, Key::Tab);
        }
        chosen.set(-1);
        app::menu::navigate(
            &ui,
            Phase::Home,
            Pending::Choosing,
            vec![MenuCommand::Next, MenuCommand::Activate],
        );
        assert_eq!(chosen.get(), 1, "{tabs} Tab presses");
    }
}

#[test]
fn wheel_away_from_a_tall_choice_then_navigate_to_its_neighbor() {
    let mut games = (1..=100).map(|n| format!("Game {n}")).collect::<Vec<_>>();
    games[50] = "W".repeat(220);
    let ui = chooser(&games);
    let list = ElementHandle::find_by_accessible_label(&ui, "Games in this ZIP")
        .next()
        .unwrap();
    let row = |index: usize| {
        ElementHandle::find_by_accessible_label(
            &ui,
            &format!("{} of 100. {}", index + 1, games[index]),
        )
        .next()
    };
    let selected =
        |index: usize| row(index).and_then(|r| r.accessible_item_selected()) == Some(true);
    for _ in 0..51 {
        key(&ui, Key::DownArrow);
    }
    assert!(selected(50));
    let viewport = list.absolute_position();
    let height = list.size().height;
    let offset = || row(50).map(|r| r.absolute_position().y - viewport.y);
    let size = row(50).unwrap().size().height;
    assert!(
        size > height * 2. && offset().unwrap().abs() <= 1.,
        "{size:?} {height:?} {:?}",
        offset()
    );

    // Drop the variable-height row from the list's active range. The
    // estimated content height now depends on only short entries.
    let scroll = |delta_y| {
        ui.window().dispatch_event(WindowEvent::PointerScrolled {
            position: slint::LogicalPosition::new(viewport.x + 22., viewport.y + 18.),
            delta_x: 0.,
            delta_y,
        });
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(400));
        draw(&ui);
    };
    let open = || {
        button(&ui, "Open selected game")
            .accessible_enabled()
            .unwrap()
    };
    let chosen = std::rc::Rc::new(std::cell::Cell::new(-1));
    let log = chosen.clone();
    ui.on_choose(move |_, index| log.set(index));
    assert!(open());
    ui.window().dispatch_event(WindowEvent::KeyPressed {
        text: Key::Return.into(),
    });
    scroll(100_000.);
    assert!(
        row(0).is_some() && row(50).is_none(),
        "top {:?} chosen {:?}",
        row(0).is_some(),
        offset()
    );
    assert!(!open());
    ui.window().dispatch_event(WindowEvent::KeyReleased {
        text: Key::Return.into(),
    });
    key(&ui, Key::Return);
    app::menu::navigate(
        &ui,
        Phase::Home,
        Pending::Choosing,
        vec![MenuCommand::Activate],
    );
    assert_eq!(chosen.get(), -1);
    let step = || {
        app::menu::navigate(&ui, Phase::Home, Pending::Choosing, vec![MenuCommand::Next]);
        draw(&ui);
    };
    step();
    assert!(
        selected(50) && offset().unwrap().abs() <= 1.,
        "missing selected row after scroll: {:?}",
        offset()
    );
    assert!(open());
    scroll(-100_000.);
    assert!(row(99).is_some() && row(50).is_none());
    assert!(!open());
    key(&ui, Key::UpArrow);
    assert!(selected(50) && open());
    assert!((offset().unwrap() + size - height).abs() <= 1.);
    scroll(100_000.);
    step();
    assert!(selected(50) && open() && offset().unwrap().abs() <= 1.);
    for _ in 0..32 {
        let top = offset().unwrap();
        if top + size <= height + 1. {
            break;
        }
        step();
        assert!(selected(50));
        let delta = top - offset().unwrap();
        assert!(delta > 0. && delta <= height / 2. + 1., "moved {delta}");
    }
    assert!((offset().unwrap() + size - height).abs() <= 1.);
    step();
    assert!(selected(51));
    assert_eq!(chosen.get(), -1);
    key(&ui, Key::Return);
    assert_eq!(chosen.get(), 51);
}
