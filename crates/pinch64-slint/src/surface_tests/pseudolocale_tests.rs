// SPDX-License-Identifier: GPL-3.0-or-later

//! Exercise the generated player, including the translated Rust dialog
//! labels. The native chooser still owns its filters and system language.
use super::*;
use i_slint_backend_testing::{TestingBackend, TestingBackendOptions};

fn draw(ui: &AppWindow, translated: bool) {
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(350));
    let image = ui.window().take_snapshot().unwrap();
    assert_eq!(image.width(), ui.window().size().width);
    let elements = i_slint_backend_testing::ElementQuery::from_root(ui)
        .match_descendants()
        .find_all();
    let mut named = 0;
    for element in elements {
        // Keep checking named actions even if their paint changes.
        if element.computed_opacity() == 0.
            && element.accessible_role() != Some(i_slint_backend_testing::AccessibleRole::Button)
        {
            continue;
        }
        let Some(label) = element.accessible_label().filter(|s| !s.is_empty()) else {
            continue;
        };
        named += 1;
        // Scrolled rows can be outside vertically, but even a long label
        // must stay inside the horizontal bounds of the window.
        let x = element.absolute_position().x;
        let size = element.size();
        assert!(
            x >= -1. && x + size.width <= image.width() as f32 + 1.,
            "{label} at {x} with {size:?}"
        );
        if !matches!(label.as_str(), "Pinch64" | "Test 123" | "123 456") {
            assert_eq!(label.contains('⟦'), translated, "{label}");
        }
    }
    assert!(named >= 2);
}

fn center(ui: &AppWindow, text: &str) -> f32 {
    inside(ui, text);
    let control = button(ui, text);
    control.absolute_position().x + control.size().width / 2.
}

fn check(ui: &AppWindow, mode: &str, width: f32, height: f32) {
    let rtl = mode == "rtl";
    let translated = mode != "double";
    let draw = |ui| draw(ui, translated);
    let label = |plain: &str, long: &str| match mode {
        "long" => format!("⟦{long}⟧"),
        "rtl" => format!("\u{200f}⟦{}⟧", long.replace(' ', " \u{200f}")),
        _ => plain.to_owned(),
    };
    let back = label("Back to pause menu", "Båçk·· tö· påüšé·· méñü··");
    let open = label("Open game", "Öpéñ·· gåmé··");
    let setup = label("Game setup…", "Gåmé·· šétüp…··");
    let text = ui.global::<PlayerMessages>();
    assert_eq!(text.get_open_title().as_str(), open);
    assert_eq!(text.get_game_filter().contains('⟦'), translated);
    assert!(!text.get_game_filter().contains('*'));
    assert_eq!(
        text.get_report_title().as_str(),
        label("Save diagnostics", "Šåvé·· dîågñöštîçš····")
    );
    assert_eq!(
        text.get_report_filter().as_str(),
        label("JSON files", "JŠÖÑ·· fîléš··")
    );

    ui.window().set_size(LogicalSize::new(width, height));
    ui.set_screen(Screen {
        home: true,
        ..Default::default()
    });
    ui.show().unwrap();
    draw(ui);
    // A Home recovery result keeps its translation, on screen and on the
    // focused Open game.
    ui.set_recovery(RecoveryView {
        status: RecoveryStatus::Imported,
        ..Default::default()
    });
    draw(ui);
    let description = ElementHandle::find_by_accessible_label(ui, &open)
        .find_map(|e| e.accessible_description())
        .unwrap();
    assert_eq!(description.contains('⟦'), translated, "{description}");
    assert!(
        description.contains(if translated {
            "Çårtrîdgé"
        } else {
            "Cartridge save imported."
        }),
        "{description}"
    );
    ui.set_recovery(RecoveryView::default());
    draw(ui);
    let x = center(ui, &open);
    let setup_x = center(ui, &setup);
    if width > 500. {
        assert_eq!(x > setup_x, rtl);
        assert!((x - setup_x).abs() > 100.);
    } else {
        assert!(button(ui, &open).absolute_position().y < button(ui, &setup).absolute_position().y);
    }
    if !translated {
        assert!(
            button(ui, &open).size().height > 36.,
            "text size did not reach Home"
        );
    }

    for step in [
        ReportStep::Preview,
        ReportStep::NoSelection,
        ReportStep::WriteError,
    ] {
        ui.set_report(ReportView {
            step,
            content: "{}".into(),
            ..Default::default()
        });
        draw(ui);
        let close = center(ui, &label("Close report", "Çlöšé·· répört··"));
        assert_eq!(
            center(ui, &label("Save report…", "Šåvé·· répört…··")) < close,
            rtl
        );
        let preview = ElementHandle::find_by_accessible_label(
            ui,
            &label("Report contents", "Répört·· çöñtéñtš···"),
        )
        .next()
        .unwrap();
        assert!(
            preview.size().height >= 40.,
            "{step:?} {:?}",
            preview.size()
        );
        assert_eq!(preview.accessible_value().as_deref(), Some("{}"));
    }
    ui.set_report(ReportView::default());

    ui.set_library_games(ModelRc::new(VecModel::from(vec![
        StandardListViewItem::from("Test 123"),
    ])));
    ui.set_screen(Screen {
        home: true,
        ..Default::default()
    });
    ui.set_library(crate::LibraryView {
        showing: true,
        folder: "Test 123".into(),
        key: "1".into(),
        ..Default::default()
    });
    draw(ui);
    let find = |id| ElementHandle::find_by_element_id(ui, id).next();
    // A small window scrolls to the later buttons.
    if let (Some(done), Some(open)) = (find("LibraryPanel::done"), find("LibraryPanel::open")) {
        let (first, last) = (done.absolute_position(), open.absolute_position());
        if first.y == last.y {
            assert_eq!(last.x < first.x, rtl);
        }
    }
    // Choosing the folder with a gamepad takes the place of the list.
    ui.set_folder_rows(ModelRc::new(VecModel::from(vec![
        StandardListViewItem::from("Test 123"),
    ])));
    ui.set_folders(crate::FolderView {
        showing: true,
        folder: "Test 123".into(),
        key: "1".into(),
        ..Default::default()
    });
    draw(ui);
    if let (Some(cancel), Some(last)) = (find("FolderPanel::cancel"), find("FolderPanel::use")) {
        let (first, last) = (cancel.absolute_position(), last.absolute_position());
        if first.y == last.y {
            assert_eq!(last.x < first.x, rtl);
        }
    }
    ui.set_folders(crate::FolderView::default());
    ui.set_library(crate::LibraryView::default());

    // ZIP entries are data. They must survive the translation unchanged.
    ui.set_members(ModelRc::new(VecModel::from(vec![
        StandardListViewItem::from("Test 123"),
    ])));
    ui.set_archive_key("archive".into());
    ui.set_screen(Screen {
        home: true,
        waiting: true,
        choosing: true,
        ..Default::default()
    });
    draw(ui);
    let cancel = label("Cancel", "Çåñçél··");
    let select = label("Open selected game", "Öpéñ·· šéléçtéd··· gåmé··");
    inside(ui, &cancel);
    inside(ui, &select);
    let a = button(ui, &cancel);
    let b = button(ui, &select);
    let start = a.absolute_position();
    let end = b.absolute_position();
    // At double text size the ZIP actions need separate lines in a compact window.
    if (start.y - end.y).abs() < 1. {
        if rtl {
            assert!(end.x + b.size().width <= start.x);
        } else {
            assert!(start.x + a.size().width <= end.x);
        }
    } else {
        assert!(width < 500. && start.y + a.size().height <= end.y);
    }
    assert!(
        ElementHandle::find_by_accessible_label(
            ui,
            &label("1 of 1. {}", "1 öf· 1. {}").replace("{}", "Test 123")
        )
        .next()
        .is_some()
    );
    ui.set_recovery(RecoveryView {
        importing: true,
        ..Default::default()
    });
    draw(ui);
    check_import(ui, height, &cancel, &label);
    ui.set_recovery(RecoveryView::default());

    ui.set_game_name("Test 123".into());
    ui.set_screen(Screen {
        playing: true,
        no_picture: true,
        ..Default::default()
    });
    draw(ui);
    let pause = center(ui, &label("Pause", "Påüšé··"));
    let fullscreen = center(ui, &label("Fullscreen", "Füllšçrééñ····"));
    assert_eq!(fullscreen < pause, rtl);

    // Translated and scaled instructions can move below the controls.
    // Stepping, including a request without a field, keeps the picture still.
    let mut top = None;
    for (held_fields, held_blank) in [(0, false), (0, true), (1, false), (2, false)] {
        ui.set_screen(Screen {
            playing: true,
            holding: true,
            held_fields,
            held_blank,
            ..Default::default()
        });
        draw(ui);
        assert!((center(ui, &label("Pause", "Påüšé··")) - pause).abs() <= 1.);
        assert!((center(ui, &label("Fullscreen", "Füllšçrééñ····")) - fullscreen).abs() <= 1.);
        let stage = ElementHandle::find_by_element_id(ui, "AppWindow::stage")
            .next()
            .unwrap();
        let y = stage.absolute_position().y;
        assert_eq!(*top.get_or_insert(y), y);
    }
    ui.set_screen(Screen {
        paused: true,
        can_resume: true,
        full: true,
        ..Default::default()
    });
    draw(ui);
    inside(ui, &label("Exit fullscreen", "Éxît·· füllšçrééñ····"));
    ui.set_screen(Screen {
        paused: true,
        can_resume: true,
        ..Default::default()
    });
    draw(ui);
    inside(ui, &label("Resume", "Réšümé··"));

    ui.set_progress(ProgressView {
        showing: true,
        focus: Intent::Back,
        ..Default::default()
    });
    draw(ui);
    assert_eq!(center(ui, &back) < width / 2., rtl);
    ui.set_progress(ProgressView::default());

    ui.set_setup(SetupView {
        page: SetupPage::Paks,
        live: true,
        available: true,
        game: true,
        key: "1".into(),
        ports: ModelRc::new(VecModel::from(vec![SetupPort::default(); 4])),
        ..Default::default()
    });
    draw(ui);
    assert_eq!(center(ui, &back) < width / 2., rtl);
    ui.set_setup(SetupView::default());

    ui.set_rooms_found(ModelRc::new(VecModel::from(vec![
        "192.168.100.200:65535".into(),
    ])));
    for (step, note, action, long) in [
        (RoomStep::Finding, false, "Back", "Båçk··"),
        (RoomStep::Choose, false, "Host a game…", "Höšt·· å gåmé…··"),
        (RoomStep::Choose, true, "Host a game…", "Höšt·· å gåmé…··"),
        // The focus starts below what the page explains.
        (
            RoomStep::Internet,
            false,
            "Address on the internet",
            "Åddréšš··· öñ· thé· îñtérñét···",
        ),
        (RoomStep::Joining, false, "Cancel", "Çåñçél··"),
        (
            RoomStep::Hosting,
            false,
            "Copy invitation",
            "Çöpý·· îñvîtåtîöñ····",
        ),
    ] {
        let opening = matches!(step, RoomStep::Hosting | RoomStep::Joining);
        ui.set_screen(Screen {
            home: true,
            waiting: opening,
            opening,
            ..Default::default()
        });
        ui.set_room(RoomPanelView {
            step,
            invitation: "0123456789abcdef".repeat(10).into(),
            note: if note {
                ui.global::<crate::RoomMessages>().get_no_answer()
            } else {
                Default::default()
            },
            ..Default::default()
        });
        draw(ui);
        if step == RoomStep::Internet {
            // The field comes into sight once the page has its layout.
            draw(ui);
        }
        inside(ui, &label(action, long));
        if step == RoomStep::Choose && !note {
            // The list before it was scrolled.
            let long = "Plåý·· wîth·· åñöthér··· plåýér··";
            let heading = label("Play with another player", long);
            let heading = ElementHandle::find_by_accessible_label(ui, &heading).next();
            let top = heading.unwrap().absolute_position().y;
            assert!(top > 0., "{top}");
        }
    }
    // The question comes into sight, though the focus stays on a button
    // further down, and before it can be answered. The page can have come to
    // rest or still scroll to that button.
    let hosting = ui.get_room();
    for rested in [false, true] {
        ui.set_room(RoomPanelView::default());
        draw(ui);
        ui.set_room(hosting.clone());
        for _ in 0..if rested { 3 } else { 1 } {
            draw(ui);
        }
        ui.set_room(RoomPanelView {
            note: ui.global::<crate::RoomMessages>().get_refused_differs(),
            code: "123 456".into(),
            ..hosting.clone()
        });
        let in_sight = || {
            let code = ElementHandle::find_by_accessible_label(ui, "123 456").next();
            code.is_some_and(|code| {
                let top = code.absolute_position().y;
                top > 0. && top + code.size().height <= height
            })
        };
        // Below what is visible, there is no button to find.
        let answer = label("Let them in", "Lét· thém·· îñ·");
        let enabled = || {
            let button = ElementHandle::find_by_accessible_label(ui, &answer).next();
            button.map(|button| button.accessible_enabled().unwrap())
        };
        let mut seen = 0;
        for _ in 0..5 {
            draw(ui);
            seen += u32::from(in_sight());
            assert!(enabled() != Some(true) || seen > 1);
        }
        assert!(enabled() != Some(false) && in_sight());
        // At once if nothing else moves the page.
        assert!(!rested || seen == 5, "{seen}");
    }
    ui.set_screen(Screen {
        playing: true,
        ..Default::default()
    });
    ui.set_room(RoomPanelView {
        playing: true,
        menu: true,
        ..Default::default()
    });
    draw(ui);
    inside(ui, &label("Resume", "Réšümé··"));
    ui.set_room(RoomPanelView::default());
    ui.set_screen(Screen {
        paused: true,
        can_resume: true,
        ..Default::default()
    });
    draw(ui);

    ui.set_keyboard(KeyboardView {
        showing: true,
        readable: true,
        key: "2".into(),
        keys: ModelRc::new(VecModel::from(
            std::iter::repeat_n("A", 19)
                .chain(["Tab", "F8", "F2", "F1", "F9", "F10", "F11", "F7", "F3"])
                .map(slint::SharedString::from)
                .collect::<Vec<_>>(),
        )),
        ..Default::default()
    });
    draw(ui);
    let reset = center(ui, &label("Reset all keys", "Réšét·· åll· kéýš··"));
    assert_eq!(center(ui, &label("Done", "Döñé··")) < reset, rtl);
    ui.set_keyboard(KeyboardView {
        controls: true,
        ..ui.get_keyboard()
    });
    draw(ui);
    inside(ui, &label("Back", "Båçk··"));
    let list = ElementHandle::find_by_element_id(ui, "ControlsPanel::scroll")
        .next()
        .unwrap();
    assert!(list.size().height >= ui.get_text_size());
    ui.set_keyboard(KeyboardView::default());

    let mut pads = GamepadView {
        showing: true,
        key: "3".into(),
        page: GamepadPage::Assignments,
        focus_row: -1,
        selected: -1,
        reconnect: -1,
        devices: [
            GamepadDevice::default(),
            GamepadDevice::default(),
            GamepadDevice::default(),
            GamepadDevice::default(),
        ]
        .into(),
        ..Default::default()
    };
    for (count, ports, plain, long) in [
        (
            1,
            "2",
            "Left stick moved on controller 2.",
            "Léft·· štîçk·· mövéd·· öñ· çöñtröllér···· {}.",
        ),
        (
            2,
            "1, 4",
            "Left sticks moved on controllers 1, 4.",
            "Léft·· štîçkš·· mövéd·· öñ· çöñtröllérš···· {}.",
        ),
    ] {
        pads.moved_count = count;
        pads.moved_ports = ports.into();
        ui.set_gamepads(pads.clone());
        draw(ui);
        assert_eq!(center(ui, &label("Close", "Çlöšé··")) < width / 2., rtl);
        let expected = label(plain, long).replace("{}", ports);
        assert!(
            ElementHandle::find_by_accessible_label(ui, &expected)
                .next()
                .is_some(),
            "{expected}"
        );
    }
    // The toggle summary and the longest toggle rows fit and translate.
    let command = |action, index| GamepadCommand {
        action,
        index,
        key: "3".into(),
    };
    let mut modes = vec![PressMode::Hold; 14];
    modes[7] = PressMode::Toggle;
    modes[13] = PressMode::Repeat;
    pads.moved_count = 0;
    pads.port = 3;
    pads.press_modes = ModelRc::new(VecModel::from(modes));
    pads.assisted_count = 2;
    pads.page = GamepadPage::Controls;
    pads.commands = ModelRc::new(VecModel::from(vec![command(GamepadAction::OpenToggles, 3)]));
    ui.set_gamepads(pads.clone());
    draw(ui);
    pads.page = GamepadPage::Toggles;
    pads.status = GamepadStatus::TogglesSaved;
    pads.commands = ModelRc::new(VecModel::from(vec![
        command(GamepadAction::Toggle, 7),
        command(GamepadAction::Toggle, 13),
        command(GamepadAction::ClearToggles, 3),
    ]));
    ui.set_gamepads(pads);
    draw(ui);
    assert_eq!(center(ui, &label("Back", "Båçk··")) < width / 2., rtl);
    ui.hide().unwrap();
}

fn compact_setup() -> AppWindow {
    slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
        mock_time: true,
        threading: false,
        renderer_name: Some("software".into()),
    })))
    .unwrap();
    let ui = AppWindow::new().unwrap();
    ui.set_text_size(35.);
    ui.window().set_size(LogicalSize::new(420., 400.));
    ui.set_screen(Screen {
        home: true,
        ..Default::default()
    });
    ui.show().unwrap();
    ui.set_setup(SetupView {
        page: SetupPage::Overview,
        readable: true,
        available: true,
        focus: SetupAction::Back,
        key: "1".into(),
        ports: ModelRc::new(VecModel::from(vec![SetupPort::default(); 4])),
        ..Default::default()
    });
    draw(&ui, false);
    inside(&ui, "Done");
    ui
}

fn setup_tap(ui: &AppWindow, key: slint::platform::Key) {
    use slint::platform::WindowEvent;
    ui.window()
        .dispatch_event(WindowEvent::KeyPressed { text: key.into() });
    ui.window()
        .dispatch_event(WindowEvent::KeyReleased { text: key.into() });
    draw(ui, false);
}

#[test]
fn console_choices_keep_selection_and_gamepad_reading_separate() {
    use pinch64_player::{MenuCommand, Pending, Phase};
    use std::{cell::Cell, rc::Rc};
    let ui = compact_setup();
    ui.window().set_size(LogicalSize::new(1060., 690.));
    ui.set_text_size(14.);
    assert!(
        ElementHandle::find_by_accessible_label(&ui, "Save chip · Auto")
            .next()
            .is_none()
    );
    ui.set_screen(Screen {
        paused: true,
        ..Default::default()
    });
    let action = Rc::new(Cell::new(None));
    let observed = action.clone();
    ui.on_setup_action(move |kind, port, value, _| observed.set(Some((kind, port, value))));
    let route = |command| {
        app::menu::navigate(&ui, Phase::Paused, Pending::None, vec![command]);
        draw(&ui, false);
    };
    let game = SetupView {
        game: true,
        active_chip: SetupChoice::Eeprom4k,
        manual: true,
        storage: Storage::Eeprom,
        bytes: 512,
        region: SetupChoice::Pal,
        save_chip: SetupChoice::FlashMx,
        ..ui.get_setup()
    };
    for (page, selected, last) in [
        (
            SetupPage::SaveChip,
            "FlashRAM (MX29L1100) · Selected",
            SetupChoice::FlashMx,
        ),
        (SetupPage::Region, "PAL · Selected", SetupChoice::Mpal),
    ] {
        ui.set_setup(game.clone());
        draw(&ui, false);
        assert!(
            ElementHandle::find_by_accessible_label(
                &ui,
                "Cartridge save · EEPROM (4 Kbit) · 512 bytes · Manual"
            )
            .next()
            .is_some(),
            "overview labels: {:?}",
            i_slint_backend_testing::ElementQuery::from_root(&ui)
                .match_descendants()
                .find_all()
                .iter()
                .filter_map(|e| e.accessible_label())
                .collect::<Vec<_>>()
        );
        ui.set_setup(SetupView {
            page,
            ..game.clone()
        });
        draw(&ui, false);
        assert!(
            button(&ui, "Back")
                .accessible_description()
                .unwrap()
                .contains("Selected for this game")
        );
        route(MenuCommand::Previous);
        route(MenuCommand::Activate);
        assert_eq!(action.take(), Some((SetupAction::Choose, 0, last)));
        route(MenuCommand::ScrollUp);
        route(MenuCommand::Activate);
        assert_eq!(action.take().unwrap().0, SetupAction::Back);
        route(MenuCommand::Next);
        within_scroll(&ui, "SetupPanel", "Auto");
        assert_eq!(button(&ui, selected).accessible_enabled(), Some(true));
        route(MenuCommand::Activate);
        assert_eq!(
            action.take(),
            Some((SetupAction::Choose, 0, SetupChoice::Auto))
        );
    }
    ui.hide().unwrap();
}

#[test]
fn setup_marks_the_configured_choice_even_when_focus_moves() {
    use SetupChoice as Choice;
    use SetupPage as Page;
    use slint::platform::Key;
    use std::{cell::RefCell, rc::Rc};

    let ui = compact_setup();
    ui.window().set_size(LogicalSize::new(1060., 690.));
    ui.set_text_size(14.);
    let calls = Rc::new(RefCell::new(Vec::new()));
    let seen = calls.clone();
    ui.on_setup_action(move |action, port, value, key| {
        seen.borrow_mut().push((action, port, value, key));
    });
    let start = ui.get_setup();
    let show = |page, game: bool, seat: SetupPort| {
        ui.set_screen(Screen {
            home: !game,
            paused: game,
            ..Default::default()
        });
        ui.set_setup(SetupView {
            game,
            ..start.clone()
        });
        draw(&ui, false);
        let mut ports = vec![SetupPort::default(); 4];
        ports[2] = seat;
        ui.set_setup(SetupView {
            page,
            game,
            memory: Choice::Standard,
            port: if page == Page::Memory { 0 } else { 2 },
            key: "open".into(),
            ports: ModelRc::new(VecModel::from(ports)),
            ..start.clone()
        });
        draw(&ui, false);
        inside(&ui, "Back");
    };
    let selected = |expected: &[&str]| {
        let marked = ElementHandle::find_by_element_type_name(&ui, "Setting")
            .filter_map(|row| row.accessible_label())
            .filter(|label| label.contains("Selected"))
            .collect::<Vec<_>>();
        assert_eq!(marked, expected);
    };
    let seat = SetupPort {
        mode: Choice::Inherit,
        pak: Choice::NoPak,
        active_mode: Choice::Connected,
        active_pak: Choice::Rumble,
        next_mode: Choice::Auto,
        next_pak: Choice::NoPak,
        automatic: Choice::NoPak,
        ..Default::default()
    };
    show(Page::Memory, false, seat.clone());
    capture(&ui, "setup-memory");
    selected(&["Standard (4 MB) · Selected"]);
    setup_tap(&ui, Key::Return);
    assert_eq!(calls.borrow_mut().pop().unwrap().0, SetupAction::Back);

    show(Page::Connection, true, seat.clone());
    selected(&["Use profile · Selected"]);
    setup_tap(&ui, Key::Tab);
    setup_tap(&ui, Key::Tab);
    within_scroll(&ui, "SetupPanel", "Auto");
    selected(&["Use profile · Selected"]);
    capture(&ui, "setup-inherited");
    assert!(calls.borrow().is_empty());
    setup_tap(&ui, Key::Return);
    assert_eq!(
        &*calls.borrow(),
        &[(SetupAction::Choose, 2, Choice::Auto, "open".into())]
    );

    show(Page::Accessory, true, seat.clone());
    selected(&["No accessory · Selected"]);
    button(&ui, "Use profile");
    button(&ui, "Rumble Pak");

    // Neither of these settings has its own choice button.
    let card = SetupPort {
        pak: Choice::Numbered,
        number: 2,
        override_pak: true,
        ..seat.clone()
    };
    show(Page::Accessory, true, card);
    selected(&[]);
    capture(&ui, "setup-card");
    let back = || button(&ui, "Back").accessible_description().unwrap();
    let summary = back();
    assert!(summary.starts_with("Selected for this game · Card 2"));
    // Choosing the ordinary Controller Pak here would use a different card.
    button(&ui, "Controller Pak (Card 3)");
    assert!(summary.contains("Active setup · Connected · Rumble Pak"));
    assert!(summary.contains("Next launch · Auto · No accessory"));
    assert!(summary.contains("Window overrides the Pak"));
    assert!(summary.contains("clear port overrides in Game setup on Home"));
    for uncertain in [true, false] {
        ui.set_setup(SetupView {
            uncertain,
            conflict: if uncertain { 0 } else { 2 },
            first: 1,
            second: 3,
            ..ui.get_setup()
        });
        draw(&ui, false);
        assert!(!back().contains("Next launch"));
        assert!(back().contains(if uncertain {
            "earlier settings"
        } else {
            "controllers 1 and 3"
        }));
    }

    // The port-based setting still identifies its card after reopening.
    show(
        Page::Accessory,
        true,
        SetupPort {
            pak: Choice::Controller,
            ..seat.clone()
        },
    );
    selected(&["Controller Pak (Card 3) · Selected"]);
    assert!(back().starts_with("Selected for this game · Controller Pak (Card 3)"));

    let mut transfer = SetupPort {
        pak: Choice::Transfer,
        ..seat
    };
    show(Page::Accessory, false, transfer.clone());
    selected(&["Transfer Pak, no cartridge · Selected"]);
    transfer.cartridge = "Example.gb".into();
    show(Page::Accessory, false, transfer);
    capture(&ui, "setup-cartridge");
    selected(&[]);
    button(&ui, "Transfer Pak, no cartridge");
    assert!(back().contains("Example.gb"));
    ui.set_setup(SetupView {
        focus: SetupAction::GameBoy,
        status: SetupStatus::PickerFailed,
        ..ui.get_setup()
    });
    draw(&ui, false);
    assert!(back().contains("Couldn’t open the file chooser"));
    assert!(back().contains("Example.gb"));
    selected(&[]);
    ui.hide().unwrap();
}

#[test]
fn setup_announces_a_saved_choice_on_done_without_repeating_it_on_other_ports() {
    let ui = compact_setup();
    ui.set_text_size(14.);
    ui.window().set_size(LogicalSize::new(1060., 690.));
    ui.set_screen(Screen {
        paused: true,
        ..Default::default()
    });
    ui.set_setup(SetupView {
        game: true,
        status: SetupStatus::SavedGame,
        port: 1,
        focus: SetupAction::Connection,
        key: "saved".into(),
        ports: ModelRc::new(VecModel::from(vec![
            SetupPort {
                mode: SetupChoice::Inherit,
                pak: SetupChoice::Inherit,
                ..Default::default()
            };
            4
        ])),
        ..ui.get_setup()
    });
    draw(&ui, false);
    let note = |name| {
        button(&ui, name)
            .accessible_description()
            .unwrap_or_default()
    };
    let port = "Controller 1 · Use profile";
    let pak = "Pak 1 · Use profile";
    let called = std::rc::Rc::new(std::cell::Cell::new(None));
    let observed = called.clone();
    ui.on_setup_action(move |action, _, _, _| observed.set(Some(action)));
    inside(&ui, "Done");
    setup_tap(&ui, slint::platform::Key::Return);
    assert_eq!(called.get(), Some(SetupAction::Back));
    assert!(note("Done").contains("Saved for the next launch"));
    assert!(!note(port).contains("Saved"));
    assert!(!note(pak).contains("Saved"));

    // A conflict affects both ports. Keep the warning available on the rows.
    ui.set_setup(SetupView {
        key: "conflict".into(),
        conflict: 2,
        first: 1,
        second: 2,
        ..ui.get_setup()
    });
    draw(&ui, false);
    for target in ["Done", port, pak] {
        assert!(note(target).contains("Card 2 is assigned twice"));
    }
    ui.hide().unwrap();
}

#[test]
fn a_window_accessory_result_belongs_to_the_changed_pak() {
    let ui = compact_setup();
    ui.window().set_size(LogicalSize::new(1060., 1000.));
    ui.set_text_size(14.);
    let mut ports = vec![
        SetupPort {
            mode: SetupChoice::Auto,
            pak: SetupChoice::Auto,
            ..Default::default()
        };
        4
    ];
    ports[1].pak = SetupChoice::Voice;
    ui.set_setup(SetupView {
        status: SetupStatus::Changed,
        memory: SetupChoice::Auto,
        focus: SetupAction::Accessory,
        port: 1,
        ports: ModelRc::new(VecModel::from(ports)),
        ..ui.get_setup()
    });
    draw(&ui, false);
    let speaks_voice = |name| {
        button(&ui, name)
            .accessible_description()
            .unwrap_or_default()
            .contains("Back + Down")
    };
    assert!(speaks_voice("Pak 2 · Voice Recognition Unit"));
    for other in [
        "Controller 2 · Auto",
        "Pak 3 · Auto",
        "Console memory · Auto",
        "Done",
    ] {
        assert!(!speaks_voice(other), "{other}");
    }
    ui.hide().unwrap();
}

#[test]
fn mouse_warning_fits_at_double_text() {
    let ui = compact_setup();
    ui.set_setup(SetupView {
        page: SetupPage::Accessory,
        key: "mouse".into(),
        ..ui.get_setup()
    });
    draw(&ui, false);
    for _ in 0..2 {
        setup_tap(&ui, slint::platform::Key::Backtab);
    }
    within_scroll(&ui, "SetupPanel", "N64 Mouse");
    let mouse = button(&ui, "N64 Mouse");
    assert!(
        mouse
            .accessible_description()
            .unwrap()
            .contains("Replaces the controller and Pak")
    );
    ui.hide().unwrap();
}

#[test]
fn compact_setup_shows_the_chosen_pak_in_both_directions() {
    use slint::platform::Key;
    let ui = compact_setup();
    let start = ui.get_setup();
    for mode in ["long", "rtl"] {
        pseudolocale(&ui, mode).unwrap();
        ui.set_setup(start.clone());
        draw(&ui, true);
        ui.set_setup(SetupView {
            page: SetupPage::Accessory,
            key: "pak".into(),
            ports: ModelRc::new(VecModel::from(vec![
                SetupPort {
                    pak: SetupChoice::Transfer,
                    ..Default::default()
                };
                4
            ])),
            ..start.clone()
        });
        draw(&ui, true);
        capture(&ui, &format!("setup-{mode}-start"));
        let back = if mode == "rtl" {
            "\u{200f}⟦Båçk··⟧"
        } else {
            "⟦Båçk··⟧"
        };
        inside(&ui, back);
        for _ in 0..3 {
            tap_key(&ui, Key::Backtab);
            draw(&ui, true);
        }
        capture(&ui, &format!("setup-{mode}-choice"));
        let marked = ElementHandle::find_by_element_type_name(&ui, "Setting")
            .filter_map(|button| button.accessible_label())
            .find(|name| name.contains("Šéléçtéd"))
            .unwrap();
        assert!(marked.contains("çårtrîdgé"));
        within_scroll(&ui, "SetupPanel", &marked);
        for width in [960., 420.] {
            ui.window().set_size(LogicalSize::new(width, 400.));
            draw(&ui, true);
            within_scroll(&ui, "SetupPanel", &marked);
            inside(&ui, back);
        }
    }
    ui.hide().unwrap();
    slint::select_bundled_translation("").unwrap();
}

#[test]
fn compact_setup_returns_to_the_visible_port_after_back() {
    use slint::platform::Key;
    use std::{cell::RefCell, rc::Rc};

    let ui = compact_setup();
    let calls = Rc::new(RefCell::new(Vec::new()));
    let seen = calls.clone();
    ui.on_setup_action(move |action, port, _, key| seen.borrow_mut().push((action, port, key)));
    ui.set_text_size(24.);
    ui.set_screen(Screen {
        paused: true,
        ..Default::default()
    });
    let overview = SetupView {
        game: true,
        port: 3,
        expanded: true,
        storage: Storage::Sram,
        bytes: 32768,
        ports: ModelRc::new(VecModel::from(vec![
            SetupPort {
                active_mode: SetupChoice::Auto,
                active_pak: SetupChoice::NoPak,
                next_mode: SetupChoice::Auto,
                next_pak: SetupChoice::NoPak,
                automatic: SetupChoice::NoPak,
                ..Default::default()
            };
            4
        ])),
        ..ui.get_setup()
    };
    for (page, focus, row) in [
        (
            SetupPage::Connection,
            SetupAction::Connection,
            "Controller 4 · Use profile",
        ),
        (
            SetupPage::Accessory,
            SetupAction::Accessory,
            "Pak 4 · Use profile",
        ),
    ] {
        ui.set_setup(SetupView {
            page,
            focus,
            key: "open".into(),
            ..overview.clone()
        });
        draw(&ui, false);
        setup_tap(&ui, Key::Tab);
        ui.set_setup(SetupView {
            focus,
            key: "back".into(),
            ..overview.clone()
        });
        draw(&ui, false);
        draw(&ui, false);
        capture(
            &ui,
            if page == SetupPage::Connection {
                "setup-return-port"
            } else {
                "setup-return-pak"
            },
        );
        within_scroll(&ui, "SetupPanel", row);
        setup_tap(&ui, Key::Return);
        assert_eq!(calls.take(), [(focus, 3, "back".into())]);
    }
    ui.hide().unwrap();
}

#[test]
fn compact_setup_keeps_the_focused_action_in_view() {
    use slint::platform::Key;
    let ui = compact_setup();
    for label in [
        "Open profile folder",
        "Open buffered…",
        "Open paused…",
        "Open with cheats…",
        "Open with a patch…",
        "Restore previous card…",
        "Import cartridge save…",
    ] {
        setup_tap(&ui, Key::Backtab);
        within_scroll(&ui, "SetupPanel", label);
    }
    assert!(
        button(&ui, "Import cartridge save…")
            .accessible_description()
            .unwrap()
            .contains("immediately")
    );
    let list = ElementHandle::find_by_element_id(&ui, "SetupPanel::scroll")
        .next()
        .unwrap();
    let message = || {
        let feedback = button(&ui, "Done").accessible_description().unwrap();
        ElementHandle::find_by_accessible_label(&ui, &feedback)
            .next()
            .expect("setup feedback should be visible")
    };
    let mut overview = ui.get_setup();
    overview.key = "2".into();
    overview.focus = SetupAction::Save;
    overview.status = SetupStatus::Failed;
    ui.set_setup(overview);
    draw(&ui, false);
    assert!(
        message()
            .accessible_label()
            .unwrap()
            .contains("Couldn’t save")
    );
    let top = message().absolute_position().y;
    assert!((list.absolute_position().y..list.absolute_position().y + 8.).contains(&top));
    inside(&ui, "Done");
    setup_tap(&ui, Key::DownArrow);
    let moved = top - message().absolute_position().y;
    assert!(moved > 0. && moved < list.size().height);
    inside(&ui, "Done");

    // In a paused setup the two axes are distinct. Up and down read,
    // left and right move the focus between actions.
    use pinch64_player::{MenuCommand, Pending, Phase};
    ui.set_screen(Screen {
        paused: true,
        ..Default::default()
    });
    let mut game = ui.get_setup();
    game.key = "3".into();
    game.game = true;
    game.save_chip = SetupChoice::Auto;
    game.region = SetupChoice::Auto;
    game.status = SetupStatus::Ready;
    game.focus = SetupAction::Back;
    game.ports = ModelRc::new(VecModel::from(vec![
        SetupPort {
            mode: SetupChoice::Auto,
            ..Default::default()
        };
        4
    ]));
    ui.set_setup(game);
    draw(&ui, false);
    let route = |command| {
        app::menu::navigate(&ui, Phase::Paused, Pending::None, vec![command]);
        draw(&ui, false);
    };
    route(MenuCommand::ScrollUp);
    let first = message().absolute_position().y;
    route(MenuCommand::ScrollDown);
    assert!(message().absolute_position().y < first);
    route(MenuCommand::ScrollUp);
    assert_eq!(message().absolute_position().y, first);
    route(MenuCommand::Next);
    within_scroll(&ui, "SetupPanel", "Save chip · Auto");
    route(MenuCommand::Next);
    within_scroll(&ui, "SetupPanel", "TV region · Auto");
    route(MenuCommand::Next);
    within_scroll(&ui, "SetupPanel", "Controller 1 · Auto");
    ui.set_setup(SetupView::default());
    ui.set_members(ModelRc::new(VecModel::from(vec![
        StandardListViewItem::from("Test 123"),
    ])));
    ui.set_archive_key("archive".into());
    ui.set_screen(Screen {
        home: true,
        waiting: true,
        choosing: true,
        ..Default::default()
    });
    ui.set_recovery(RecoveryView {
        importing: true,
        ..Default::default()
    });
    draw(&ui, false);
    check_import(&ui, 400., "Cancel", &|s, _| s.to_owned());
    ui.hide().unwrap();
}

#[test]
fn a_game_with_unusable_saved_paks_offers_a_repair_that_asks_first() {
    let ui = compact_setup();
    // Only what the list shows can be found, so show all of it.
    ui.set_text_size(14.);
    ui.window().set_size(LogicalSize::new(420., 3000.));
    let shown = |text: &str| ElementHandle::find_by_accessible_label(&ui, text).count() == 1;
    let repair = "Repair this game’s setup…";
    let mut view = ui.get_setup();
    view.game = true;
    view.available = false;
    for (index, (fault, told, asked)) in [
        (
            SetupFault::None,
            "Couldn’t read the settings for this game. Check the profile folder before editing.",
            None,
        ),
        (
            SetupFault::Damaged,
            "This game’s saved connections and Paks are damaged. Repair them to change the ones below.",
            Some("are damaged"),
        ),
        (
            SetupFault::Newer,
            "A newer version of Pinch64 saved this game’s connections and Paks. Repair them to change the ones below.",
            Some("cancel and update Pinch64"),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        view.page = SetupPage::Overview;
        view.fault = fault;
        view.focus = SetupAction::AskRepair;
        view.key = format!("fault-{index}").into();
        ui.set_setup(view.clone());
        draw(&ui, false);
        assert!(shown(told));
        assert_eq!(shown(repair), asked.is_some());
        let port = button(&ui, "Controller 1 · Unavailable");
        assert_eq!(port.accessible_enabled(), Some(false));
        let Some(asked) = asked else { continue };
        within_scroll(&ui, "SetupPanel", repair);
        assert_eq!(
            button(&ui, repair).accessible_description().unwrap(),
            told
        );

        // The question starts on Cancel and has no other choices.
        view.page = SetupPage::Repair;
        ui.set_setup(view.clone());
        draw(&ui, false);
        assert!(shown("Repair this game’s setup?"));
        assert!(!shown("Use profile") && !shown("Auto (Use profile)"));
        inside(&ui, "Cancel");
        let actions = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        ui.on_setup_action({
            let actions = actions.clone();
            move |action, _, _, key| actions.borrow_mut().push((action, key))
        });
        setup_tap(&ui, slint::platform::Key::Return);
        assert_eq!(
            actions.take(),
            [(SetupAction::Back, view.key.clone())],
            "Cancel has the focus"
        );
        let confirm = button(&ui, "Use the profile’s setup");
        let detail = confirm.accessible_description().unwrap();
        assert!(detail.contains(asked) && detail.contains("choose that card again"));
        confirm.invoke_accessible_default_action();
        assert_eq!(
            actions.take(),
            [(SetupAction::ConfirmRepair, view.key.clone())]
        );
    }

    // Either result is told from Done.
    view.page = SetupPage::Overview;
    for (status, told) in [
        (SetupStatus::NotRepaired, "nothing changed"),
        (SetupStatus::Repaired, "in Paks… and save the choice"),
        (SetupStatus::RepairUnconfirmed, "storage could not confirm"),
    ] {
        view.available = status != SetupStatus::NotRepaired;
        view.fault = if view.available {
            SetupFault::None
        } else {
            SetupFault::Damaged
        };
        view.status = status;
        view.key = told.into();
        ui.set_setup(view.clone());
        draw(&ui, false);
        inside(&ui, "Done");
        let detail = button(&ui, "Done").accessible_description().unwrap();
        assert!(detail.contains(told), "{detail}");
        assert_eq!(shown(repair), !view.available);
    }
    ui.hide().unwrap();
}

fn check_import(ui: &AppWindow, height: f32, cancel: &str, label: &dyn Fn(&str, &str) -> String) {
    inside(ui, cancel);
    let import = label("Import save", "Împört·· šåvé··");
    inside(ui, &import);
    let action = button(ui, &import);
    let warning = action.accessible_description().unwrap();
    assert!(!warning.is_empty());
    let notice = ElementHandle::find_by_accessible_label(ui, &warning)
        .next()
        .unwrap();
    let list = ElementHandle::find_by_accessible_label(
        ui,
        &label("Games in this archive", "Gåméš·· îñ· thîš·· årçhîvé···"),
    )
    .next()
    .unwrap();
    assert!(notice.size().height > 0. && list.size().height >= 60.);
    assert!(notice.absolute_position().y + notice.size().height <= list.absolute_position().y);
    for control in [button(ui, cancel), action] {
        let y = control.absolute_position().y;
        assert!(list.absolute_position().y + list.size().height <= y);
        // The panel has at least 12 logical pixels of outer margin.
        assert!(y + control.size().height <= height - 11.);
    }
}

#[test]
fn compact_keyboard_has_full_translated_actions_and_visible_focus() {
    use slint::platform::Key;
    slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
        mock_time: true,
        threading: false,
        renderer_name: Some("software".into()),
    })))
    .unwrap();
    for mode in ["long", "rtl"] {
        let ui = AppWindow::new().unwrap();
        pseudolocale(&ui, mode).unwrap();
        let rtl = mode == "rtl";
        let label = |text: &str| {
            if rtl {
                format!("\u{200f}⟦{}⟧", text.replace(' ', " \u{200f}"))
            } else {
                format!("⟦{text}⟧")
            }
        };
        ui.set_text_size(35.);
        ui.window().set_size(LogicalSize::new(420., 400.));
        ui.set_screen(Screen {
            paused: true,
            ..Default::default()
        });
        let mut view = KeyboardView {
            showing: true,
            readable: true,
            key: "keyboard".into(),
            keys: ModelRc::new(VecModel::from(vec![slint::SharedString::from(" "); 32])),
            ..Default::default()
        };
        ui.set_keyboard(view.clone());
        ui.show().unwrap();
        draw(&ui, true);
        let reset = label("Réšét·· åll· kéýš··");
        let done = label("Döñé··");
        assert_eq!(center(&ui, &done) < center(&ui, &reset), rtl);
        let left = label("Léft-håñd··· kéýš··");
        ui.window()
            .dispatch_event(slint::platform::WindowEvent::KeyPressed {
                text: Key::Tab.into(),
            });
        ui.window()
            .dispatch_event(slint::platform::WindowEvent::KeyReleased {
                text: Key::Tab.into(),
            });
        draw(&ui, true);
        within_scroll(&ui, "KeyboardPanel", &left);
        inside(&ui, &left);
        capture(
            &ui,
            if rtl {
                "keyboard-compact-rtl-focus"
            } else {
                "keyboard-compact-long-focus"
            },
        );
        // Keep a real speed binding and a long, remapped conflicting hotkey.
        let mut keys = vec![slint::SharedString::from(" "); 32];
        keys[19] = "Tab".into();
        keys[26] = "F12".into();
        view.keys = ModelRc::new(VecModel::from(keys));
        ui.set_keyboard(view.clone());
        let fast = label(&format!("{} · Tab", label("Fåšt-förwård····")));
        app::menu::navigate(
            &ui,
            pinch64_player::Phase::Paused,
            pinch64_player::Pending::None,
            vec![pinch64_player::MenuCommand::Next; 21],
        );
        draw(&ui, true);
        within_scroll(&ui, "KeyboardPanel", &fast);
        button(&ui, &fast).invoke_accessible_default_action();
        view.capture = 20;
        ui.set_keyboard(view.clone());
        draw(&ui, true);
        let cancel = label("Çåñçél··");
        inside(&ui, &cancel);
        inside(&ui, &reset);
        assert_eq!(button(&ui, &reset).accessible_enabled(), Some(false));
        capture(
            &ui,
            if rtl {
                "keyboard-compact-rtl-capture"
            } else {
                "keyboard-compact-long-capture"
            },
        );
        // Even on a short page, keep at least an em in common so both
        // page boundaries cannot cut through the same word.
        let prompt = ElementHandle::find_by_element_id(&ui, "KeyboardPanel::feedback-text")
            .next()
            .unwrap();
        let scroll = ElementHandle::find_by_element_id(&ui, "KeyboardPanel::scroll")
            .next()
            .unwrap();
        let bottom = scroll.absolute_position().y + scroll.size().height;
        for page in 1..=32 {
            let before = prompt.absolute_position().y;
            if before + prompt.size().height <= bottom + 1. {
                break;
            }
            app::menu::navigate(
                &ui,
                pinch64_player::Phase::Paused,
                pinch64_player::Pending::None,
                vec![pinch64_player::MenuCommand::ScrollDown],
            );
            draw(&ui, true);
            let after = prompt.absolute_position().y;
            assert!(before > after);
            assert!(scroll.size().height - (before - after) >= ui.get_text_size());
            assert_eq!(ui.get_keyboard().capture, 20);
            capture(&ui, &format!("keyboard-paged-{mode}-{page}"));
        }
        assert!(prompt.absolute_position().y + prompt.size().height <= bottom + 1.);
        view.capture = 0;
        view.status = KeyboardStatus::Failed;
        ui.set_keyboard(view.clone());
        draw(&ui, true);
        inside(&ui, &done);
        inside(&ui, &reset);
        within_scroll(&ui, "KeyboardPanel", &fast);
        let title = ElementHandle::find_by_element_id(&ui, "KeyboardPanel::short-title")
            .next()
            .unwrap();
        let list = ElementHandle::find_by_element_id(&ui, "KeyboardPanel::scroll")
            .next()
            .unwrap();
        assert!(!title.accessible_label().unwrap().is_empty());
        assert!(
            title.absolute_position().y + title.size().height <= list.absolute_position().y + 1.
        );
        capture(
            &ui,
            if rtl {
                "keyboard-result-rtl"
            } else {
                "keyboard-result-long"
            },
        );
        view.status = KeyboardStatus::Taken;
        view.other_row = 27;
        ui.set_keyboard(view);
        draw(&ui, true);
        assert!(title.accessible_label().unwrap().contains("F12"));
        capture(&ui, &format!("keyboard-conflict-{mode}"));
        within_scroll(&ui, "KeyboardPanel", &fast);
        app::menu::navigate(
            &ui,
            pinch64_player::Phase::Paused,
            pinch64_player::Pending::None,
            vec![pinch64_player::MenuCommand::Next; 7],
        );
        draw(&ui, true);
        capture(
            &ui,
            if rtl {
                "keyboard-hotkey-rtl"
            } else {
                "keyboard-hotkey-long"
            },
        );
        let hotkey = i_slint_backend_testing::ElementQuery::from_root(&ui)
            .match_descendants()
            .find_all()
            .into_iter()
            .filter(|row| row.accessible_enabled() == Some(true))
            .filter_map(|row| row.accessible_label())
            .find(|text| text.contains("F12"))
            .unwrap();
        within_scroll(&ui, "KeyboardPanel", &hotkey);
        ui.hide().unwrap();
    }
    slint::select_bundled_translation("").unwrap();
}

#[test]
fn pseudolocales_and_double_text_preserve_the_player_controls() {
    slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
        mock_time: true,
        threading: false,
        renderer_name: Some("software".into()),
    })))
    .unwrap();
    for mode in ["double", "long", "rtl"] {
        for (width, height) in [(1060., 690.), (420., 400.)] {
            let ui = AppWindow::new().unwrap();
            if mode == "double" {
                ui.set_text_size(28.);
            } else {
                pseudolocale(&ui, mode).unwrap();
            }
            check(&ui, mode, width, height);
        }
    }
    slint::select_bundled_translation("").unwrap();
}

fn heading(ui: &AppWindow, label: &str) {
    let list = ElementHandle::find_by_element_id(ui, "SetupPanel::scroll")
        .next()
        .unwrap();
    assert!(
        ElementHandle::find_by_accessible_label(ui, label).any(|text| {
            let y = text.absolute_position().y;
            y >= 0. && y + text.size().height <= list.absolute_position().y + 1.
        }),
        "missing fixed heading {label}"
    );
}

#[test]
fn compact_setup_shows_both_import_consequences_in_either_direction() {
    use slint::platform::Key;
    let ui = compact_setup();
    for (page, label, warning, steps) in [
        (
            SetupPage::Overview,
            "Import cartridge save…",
            "Creates missing saves immediately.",
            7,
        ),
        (SetupPage::Cards, "Import cards…", "Copies on selection.", 1),
    ] {
        if page == SetupPage::Cards {
            ui.set_setup(SetupView {
                page,
                key: "2".into(),
                ..ui.get_setup()
            });
            draw(&ui, false);
        }
        let check = || {
            within_scroll(&ui, "SetupPanel", label);
            let row = button(&ui, label);
            assert!(row.accessible_description().unwrap().contains(warning));
        };
        for _ in 0..steps {
            setup_tap(&ui, Key::Backtab);
        }
        check();
        setup_tap(&ui, Key::Backtab);
        setup_tap(&ui, Key::Tab);
        check();
    }
    ui.hide().unwrap();
}

#[test]
fn setup_wheel_hides_import_under_the_pointer() {
    setup_wheel(false);
}

#[test]
fn setup_wheel_hides_import_over_the_scrollbar() {
    setup_wheel(true);
}

fn setup_wheel(over_bar: bool) {
    use slint::platform::{Key, WindowEvent};
    use std::cell::RefCell;
    use std::rc::Rc;
    let ui = compact_setup();
    ui.set_setup(SetupView {
        page: SetupPage::Cards,
        key: "2".into(),
        ..ui.get_setup()
    });
    draw(&ui, false);
    let called = Rc::new(RefCell::new(Vec::new()));
    let seen = called.clone();
    ui.on_setup_action(move |action, _, _, _| seen.borrow_mut().push(action));

    let label = "Import cards…";
    setup_tap(&ui, Key::Backtab);
    within_scroll(&ui, "SetupPanel", label);
    let list = ElementHandle::find_by_element_id(&ui, "SetupPanel::scroll")
        .next()
        .unwrap();
    let scroll = |delta_y| {
        let start = list.absolute_position();
        let x = if over_bar {
            list.size().width - 7.
        } else {
            22.
        };
        ui.window().dispatch_event(WindowEvent::PointerScrolled {
            position: slint::LogicalPosition::new(start.x + x, start.y + 30.),
            delta_x: 0.,
            delta_y,
        });
        draw(&ui, false);
    };
    let import = button(&ui, label);
    let hide = || {
        scroll(100_000.);
        let top = import.absolute_position().y - list.absolute_position().y;
        assert!(
            top >= list.size().height,
            "import is still visible at {top}"
        );
    };

    hide();
    setup_tap(&ui, Key::Return);
    assert!(called.borrow().is_empty(), "activated hidden import");
    within_scroll(&ui, "SetupPanel", label);

    ui.window().dispatch_event(WindowEvent::KeyPressed {
        text: Key::Space.into(),
    });
    hide();
    scroll(-100_000.);
    within_scroll(&ui, "SetupPanel", label);
    ui.window().dispatch_event(WindowEvent::KeyReleased {
        text: Key::Space.into(),
    });
    assert!(called.borrow().is_empty(), "revived a held activation");
    setup_tap(&ui, Key::Return);
    assert_eq!(called.take(), [SetupAction::ImportCards]);

    // A button taller than the list cannot fit, even after reveal.
    // Start at its label and allow a deliberate second press.
    ui.set_text_size(56.);
    draw(&ui, false);
    assert!(import.size().height > list.size().height);
    // Focus it again with the layout already at the larger size.
    setup_tap(&ui, Key::UpArrow);
    hide();
    setup_tap(&ui, Key::Backtab);
    let focused = import.absolute_position().y - list.absolute_position().y;
    assert!((-1.0..=5.0).contains(&focused), "focused at {focused}");

    hide();
    setup_tap(&ui, Key::Return);
    assert!(called.borrow().is_empty());
    let row_top = || import.absolute_position().y - list.absolute_position().y;
    assert!(
        (-1.0..=5.0).contains(&row_top()),
        "revealed at {}",
        row_top()
    );

    // The warning can fill the viewport after the label has left it.
    scroll(-100_000.);
    assert!(row_top() < -5.);
    assert!(row_top() + import.size().height >= list.size().height - 5.);
    setup_tap(&ui, Key::Return);
    assert!(called.borrow().is_empty(), "activated without the label");
    assert!((-1.0..=5.0).contains(&row_top()));
    setup_tap(&ui, Key::Return);
    assert_eq!(called.take(), [SetupAction::ImportCards]);
    ui.hide().unwrap();
}

#[test]
fn compact_setup_shows_pending_and_returns_to_a_safe_action() {
    use slint::platform::Key;
    use std::cell::RefCell;
    use std::rc::Rc;
    let ui = compact_setup();
    let called = Rc::new(RefCell::new(Vec::new()));
    let seen = called.clone();
    ui.on_setup_action(move |action, _, _, key| seen.borrow_mut().push((action, key)));
    let tap = |key| setup_tap(&ui, key);
    let show = |view| {
        ui.set_setup(view);
        draw(&ui, false);
    };
    for _ in 0..9 {
        tap(Key::Backtab);
    }
    within_scroll(&ui, "SetupPanel", "Save as defaults");
    show(SetupView {
        status: SetupStatus::Saving,
        key: "2".into(),
        focus: SetupAction::Save,
        ..ui.get_setup()
    });
    heading(&ui, "Saving settings…");
    tap(Key::Return);
    assert!(called.borrow().is_empty());
    for (i, status) in [SetupStatus::Failed, SetupStatus::SavedDefaults]
        .into_iter()
        .enumerate()
    {
        if i == 1 {
            for _ in 0..9 {
                tap(Key::Backtab);
            }
            within_scroll(&ui, "SetupPanel", "Save as defaults");
        }
        let key: slint::SharedString = (i + 3).to_string().into();
        show(SetupView {
            status,
            key: key.clone(),
            ..ui.get_setup()
        });
        tap(Key::Return);
        assert_eq!(called.take(), [(SetupAction::Back, key)]);
    }
    show(SetupView {
        page: SetupPage::Cards,
        status: SetupStatus::Ready,
        focus: SetupAction::Back,
        key: "5".into(),
        ..ui.get_setup()
    });
    tap(Key::Backtab);
    within_scroll(&ui, "SetupPanel", "Import cards…");
    show(SetupView {
        status: SetupStatus::Saving,
        key: "6".into(),
        ..ui.get_setup()
    });
    heading(&ui, "Saving cards…");
    tap(Key::Return);
    assert!(called.borrow().is_empty());
    let mut cards = ui.get_setup();
    cards.status = SetupStatus::Ready;
    cards.receipt.status = CardStatus::Created;
    cards.receipt.number = 1;
    cards.key = "7".into();
    show(cards);
    tap(Key::Return);
    assert_eq!(called.take(), [(SetupAction::Back, "7".into())]);
    ui.hide().unwrap();
}

#[test]
fn compact_setup_identifies_window_changes_while_scrolled() {
    use slint::platform::Key;
    let ui = compact_setup();
    for _ in 0..7 {
        setup_tap(&ui, Key::Backtab);
    }
    for (status, label) in [
        (SetupStatus::Cleared, "Port overrides cleared"),
        (SetupStatus::Reset, "Using built-in setup"),
        (SetupStatus::Changed, "Changed for this window"),
    ] {
        setup_tap(&ui, Key::Backtab);
        ui.set_setup(SetupView {
            status,
            key: label.into(),
            ..ui.get_setup()
        });
        draw(&ui, false);
        heading(&ui, label);
    }
    ui.hide().unwrap();
}
