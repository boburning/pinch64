// SPDX-License-Identifier: GPL-3.0-or-later

//! Check actual control pixels with the headless software renderer. Native
//! desktop notifications and assistive technology require separate exercises.

use super::*;
use i_slint_backend_testing::{ElementHandle, TestingBackend, TestingBackendOptions};
use slint::platform::{Key, WindowEvent};
use slint::{Color, LogicalSize, ModelRc, StandardListViewItem, VecModel};

fn find(ui: &AppWindow, name: &str) -> ElementHandle {
    ElementHandle::find_by_accessible_label(ui, name)
        .next()
        .unwrap_or_else(|| panic!("missing {name}"))
}

fn tap(ui: &AppWindow, key: Key) {
    ui.window()
        .dispatch_event(WindowEvent::KeyPressed { text: key.into() });
    ui.window()
        .dispatch_event(WindowEvent::KeyReleased { text: key.into() });
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(350));
}

// Sample the body of the row. Exclude borders, selection markers and
// scrollbars. Allow for different fonts and antialiasing across hosts.
fn readable(ui: &AppWindow, name: &str) {
    let image = ui.window().take_snapshot().unwrap();
    let item = find(ui, name);
    let p = item.absolute_position();
    let size = item.size();
    let mut dark = 0;
    let mut bright = 0;
    for y in (p.y + 3.) as usize..(p.y + size.height - 3.) as usize {
        for x in (p.x + 24.) as usize..(p.x + size.width - 24.) as usize {
            let pixel = image.as_slice()[y * image.width() as usize + x];
            dark += usize::from(pixel.r.max(pixel.g).max(pixel.b) < 85);
            bright += usize::from(pixel.r.min(pixel.g).min(pixel.b) > 170);
        }
    }
    assert!(
        dark > 25 && bright > 25,
        "{name} has {dark} dark, {bright} light pixels"
    );
}

// Sample both pixels just above the list or editor. The control itself
// paints its own colors, independent of a custom Windows contrast palette.
fn check_margin(ui: &AppWindow, name: &str, expected: Color) {
    let image = ui.window().take_snapshot().unwrap();
    let item = find(ui, name);
    let origin = item.absolute_position();
    let x = (origin.x + item.size().width / 2.).round() as usize;
    let top = origin.y.round() as usize;
    for y in top - 2..top {
        let pixel = image.as_slice()[y * image.width() as usize + x];
        assert_eq!(
            [pixel.r, pixel.g, pixel.b],
            [expected.red(), expected.green(), expected.blue()],
            "{name} at ({x}, {y})"
        );
    }
}

fn action_outline(ui: &AppWindow) -> Vec<[u8; 3]> {
    let image = ui.window().take_snapshot().unwrap();
    let button = find(ui, "Open game");
    let origin = button.absolute_position();
    let x = (origin.x + 16.) as usize;
    (0..6)
        .map(|i| {
            let p = image.as_slice()[(origin.y.round() as usize + i) * image.width() as usize + x];
            [p.r, p.g, p.b]
        })
        .collect()
}

#[test]
fn contrast_controls_keep_text_and_focus_visible() {
    slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
        mock_time: true,
        threading: false,
        renderer_name: Some("software".into()),
    })))
    .unwrap();
    let ui = AppWindow::new().unwrap();
    let theme = ui.global::<Theme>();
    ui.set_screen(Screen {
        home: true,
        ..Default::default()
    });
    ui.window().set_size(LogicalSize::new(720., 520.));
    ui.show().unwrap();
    // A portal can report a scheme after Home already has focus.
    for known in [false, true] {
        theme.set_scheme_known(known);
        for (dark, fill, ink) in [
            (true, [255, 145, 121], [36, 24, 45]),
            (false, [158, 39, 41], [255, 255, 255]),
        ] {
            theme.set_dark(dark);
            assert_eq!(action_outline(&ui), [fill, fill, ink, ink, fill, fill]);
            let origin = find(&ui, "Open game").absolute_position();
            let position = slint::LogicalPosition::new(origin.x + 20., origin.y + 12.);
            ui.window()
                .dispatch_event(WindowEvent::PointerMoved { position });
            let hover = action_outline(&ui);
            assert!(hover[0][1] > fill[1], "the primary hover should brighten");
            assert_eq!(hover[2], ink);
            let button = slint::platform::PointerEventButton::Left;
            ui.window()
                .dispatch_event(WindowEvent::PointerPressed { position, button });
            assert_eq!(action_outline(&ui), [fill, fill, ink, ink, fill, fill]);
            ui.window()
                .dispatch_event(WindowEvent::PointerReleased { position, button });
            ui.window().dispatch_event(WindowEvent::PointerExited);
            tap(&ui, Key::Tab);
            assert_eq!(action_outline(&ui), [fill; 6]);
            tap(&ui, Key::Backtab);
        }
    }
    theme.set_high_contrast(true);
    // The primary fill must extend beyond the focus ring on both sides.
    for (dark, fill, ink) in [
        (true, [255, 255, 0], [0, 0, 0]),
        (false, [0, 0, 122], [255, 255, 255]),
    ] {
        theme.set_dark(dark);
        assert_eq!(action_outline(&ui), [fill, fill, ink, ink, fill, fill]);
        tap(&ui, Key::Tab);
        assert_eq!(action_outline(&ui), [fill; 6]);
        tap(&ui, Key::Backtab);
    }

    // A system contrast palette need not match the widget color scheme.
    let black = Color::from_rgb_u8(0, 0, 0);
    let white = Color::from_rgb_u8(255, 255, 255);
    let first = "First cartridge";
    let second = "Second cartridge";
    ui.set_members(ModelRc::new(VecModel::from(vec![
        StandardListViewItem::from(first),
        StandardListViewItem::from(second),
    ])));
    let first = "1 of 2. First cartridge";
    let second = "2 of 2. Second cartridge";
    let silver = Color::from_rgb_u8(192, 192, 192);
    for (window, text, highlight, highlighted_text) in [
        (black, white, white, black),
        (white, black, black, white),
        (white, black, silver, black),
        (black, white, black, white),
        (white, black, white, black),
    ] {
        theme.set_system_colors(SystemColors {
            active: true,
            window,
            text,
            button: window,
            button_text: text,
            disabled: text,
            highlight,
            highlighted_text,
        });
        ui.set_screen(Screen {
            home: true,
            waiting: true,
            choosing: true,
            ..Default::default()
        });
        ui.window().take_snapshot().unwrap();
        tap(&ui, Key::Home);
        assert_eq!(find(&ui, first).accessible_item_selected(), Some(true));
        assert_eq!(find(&ui, second).accessible_item_selected(), Some(false));
        readable(&ui, first);
        readable(&ui, second);
        check_margin(&ui, "Games in this archive", text);
        tap(&ui, Key::Tab);
        check_margin(&ui, "Games in this archive", window);
        if highlight == window {
            // After Tab the list has lost focus. When selection and
            // surface colors match, the outline still marks the choice.
            let image = ui.window().take_snapshot().unwrap();
            for (label, expected) in [(first, highlighted_text), (second, window)] {
                let row = find(&ui, label);
                let p = row.absolute_position();
                let y = (p.y + row.size().height / 2.).round() as usize;
                let x = p.x.round() as usize;
                let pixel = image.as_slice()[y * image.width() as usize + x];
                assert_eq!(
                    [pixel.r, pixel.g, pixel.b],
                    [expected.red(), expected.green(), expected.blue()],
                    "{label}"
                );
            }
        }

        // Button and window palettes can have *opposite* contrast.
        let original = theme.get_system_colors();
        let mut opposite = original.clone();
        opposite.button = text;
        opposite.button_text = window;
        theme.set_system_colors(opposite);
        let row = find(&ui, second);
        let mut position = row.absolute_position();
        position.x += 50.;
        position.y += 10.;
        ui.window()
            .dispatch_event(WindowEvent::PointerMoved { position });
        readable(&ui, second);
        ui.window().dispatch_event(WindowEvent::PointerExited);
        theme.set_system_colors(original);
        ui.set_screen(Screen {
            home: true,
            ..Default::default()
        });
        ui.set_report(ReportView {
            step: ReportStep::Preview,
            content: r#"{"game": "synthetic", "renderer": "software"}"#.into(),
            return_focus: false,
        });
        // Initial focus is on Close report. The editor is translucent here.
        readable(&ui, "Report contents");
        check_margin(&ui, "Report contents", window);
        tap(&ui, Key::Backtab);
        check_margin(&ui, "Report contents", text);
        ui.set_report(ReportView::default());
    }

    // In the last palette, Highlight is nearly as light as Window.
    // Instructions on Window still need its black text.
    for (reconnect, label) in [
        (-1, "Left stick moved on controller 1."),
        (
            0,
            "Connect a gamepad and press its bottom face button to use it on controller 1.",
        ),
    ] {
        ui.set_gamepads(GamepadView {
            showing: true,
            key: "3".into(),
            page: GamepadPage::Assignments,
            reconnect,
            selected: -1,
            moved_count: 1,
            moved_ports: "1".into(),
            ..Default::default()
        });
        readable(&ui, label);
    }
    ui.hide().unwrap();
}
