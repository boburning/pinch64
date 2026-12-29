// SPDX-License-Identifier: GPL-3.0-or-later

//! Check actual control pixels with the headless software renderer. Native
//! desktop notifications and assistive technology require separate exercises.

use super::*;
use crate::surface_tests::{capture, has_ink, setting_edges};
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
    button_outline(ui, "Open game")
}

fn button_outline(ui: &AppWindow, name: &str) -> Vec<[u8; 3]> {
    let image = ui.window().take_snapshot().unwrap();
    let button = find(ui, name);
    let origin = button.absolute_position();
    let x = (origin.x + 16.) as usize;
    (0..6)
        .map(|i| {
            let p = image.as_slice()[(origin.y.round() as usize + i) * image.width() as usize + x];
            [p.r, p.g, p.b]
        })
        .collect()
}

fn software_window() -> AppWindow {
    slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
        mock_time: true,
        threading: false,
        renderer_name: Some("software".into()),
    })))
    .unwrap();
    AppWindow::new().unwrap()
}

#[test]
fn secondary_actions_show_hover_focus_and_held_input() {
    let ui = software_window();
    app::brand::connect(&ui, None);
    ui.set_open_with(OpenWithView {
        state: OpenWithState::Nowhere,
        ..Default::default()
    });
    ui.set_text_size(12.);
    ui.set_screen(Screen {
        home: true,
        ..Default::default()
    });
    ui.window().set_size(LogicalSize::new(800., 600.));
    let requests = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = requests.clone();
    ui.on_request(move |action| seen.borrow_mut().push(action));
    ui.show().unwrap();
    let theme = ui.global::<Theme>();
    let name = "Game setup…";
    let outline = || button_outline(&ui, name);
    for (dark, edge, focus, fill, pressed) in [
        (
            true,
            [129, 115, 134],
            [255, 208, 106],
            [48, 41, 54],
            [64, 51, 68],
        ),
        (
            false,
            [135, 116, 140],
            [99, 36, 109],
            [255, 253, 250],
            [239, 224, 237],
        ),
    ] {
        theme.set_dark(dark);
        theme.set_scheme_known(true);
        let idle = outline();
        assert_eq!(idle[0], edge);
        assert_eq!(idle[5], fill);
        capture(&ui, if dark { "home-dark" } else { "home-light" });
        let origin = find(&ui, name).absolute_position();
        let inside = slint::LogicalPosition::new(origin.x + 20., origin.y + 12.);
        let away = slint::LogicalPosition::new(2., 2.);
        let button = slint::platform::PointerEventButton::Left;
        let send = |event| ui.window().dispatch_event(event);
        send(WindowEvent::PointerMoved { position: inside });
        assert_ne!(outline(), idle);
        send(WindowEvent::PointerPressed {
            position: inside,
            button,
        });
        assert_eq!(outline()[5], pressed);
        send(WindowEvent::PointerMoved { position: away });
        assert_eq!(outline()[5], fill);
        send(WindowEvent::PointerMoved { position: inside });
        assert_eq!(outline()[5], pressed);
        send(WindowEvent::PointerReleased {
            position: away,
            button,
        });
        send(WindowEvent::PointerExited);
        assert!(requests.borrow().is_empty());
        tap(&ui, Key::Tab);
        let focused = outline();
        assert_eq!(focused, [focus, focus, focus, focus, fill, fill]);
        if dark {
            capture(&ui, "home-focus");
        }
        // Scheme discovery must keep the target, ring and keyboard feedback.
        theme.set_scheme_known(false);
        assert_eq!(outline(), focused);
        send(WindowEvent::KeyPressed {
            text: Key::Return.into(),
        });
        theme.set_scheme_known(true);
        assert_eq!(outline()[5], pressed);
        if dark {
            capture(&ui, "home-held");
        }
        assert!(requests.borrow().is_empty());
        send(WindowEvent::KeyReleased {
            text: Key::Return.into(),
        });
        assert_eq!(requests.take(), [Intent::Setup]);
        assert_eq!(outline(), focused);
        send(WindowEvent::KeyPressed {
            text: Key::Space.into(),
        });
        assert_eq!(outline()[5], pressed);
        tap(&ui, Key::Backtab);
        send(WindowEvent::KeyReleased {
            text: Key::Space.into(),
        });
        assert_eq!(outline(), idle);
        assert!(requests.borrow().is_empty());
    }
    theme.set_high_contrast(true);
    capture(&ui, "home-contrast");
    // Highlight, Window and Button can all be the same in Windows contrast
    // themes. The pointer must leave the keyboard focus cue intact.
    let paper = Color::from_rgb_u8(255, 255, 255);
    let ink = Color::from_rgb_u8(0, 0, 0);
    theme.set_system_colors(SystemColors {
        active: true,
        window: paper,
        text: ink,
        button: paper,
        button_text: ink,
        disabled: ink,
        highlight: paper,
        highlighted_text: ink,
    });
    for (key, border) in [(Key::Tab, 1), (Key::Backtab, 4)] {
        for (label, extra) in [("Open game", 0), (name, border)] {
            let mut expected = button_outline(&ui, label);
            assert_eq!(expected[extra], [255; 3]);
            let p = find(&ui, label).absolute_position();
            ui.window().dispatch_event(WindowEvent::PointerMoved {
                position: slint::LogicalPosition::new(p.x + 20., p.y + 12.),
            });
            expected[extra] = [0; 3];
            assert_eq!(button_outline(&ui, label), expected);
            ui.window().dispatch_event(WindowEvent::PointerExited);
            expected[extra] = [255; 3];
            assert_eq!(button_outline(&ui, label), expected);
        }
        tap(&ui, key);
    }
    ui.hide().unwrap();
}

#[test]
fn only_the_focused_footer_action_stands_out_beside_its_neighbor() {
    let ui = software_window();
    ui.set_text_size(14.);
    ui.set_screen(Screen {
        home: true,
        ..Default::default()
    });
    ui.window().set_size(LogicalSize::new(1060., 690.));
    let theme = ui.global::<Theme>();
    theme.set_dark(true);
    ui.set_keyboard(KeyboardView {
        showing: true,
        readable: true,
        key: "keys".into(),
        keys: ModelRc::new(VecModel::from(vec![slint::SharedString::from("F"); 19])),
        ..Default::default()
    });
    ui.show().unwrap();
    let check = |target, neighbor| {
        let edge = [129, 115, 134];
        let focus = [255, 208, 106];
        let fill = [48, 41, 54];
        assert_eq!(
            button_outline(&ui, target),
            [focus, focus, focus, focus, fill, fill]
        );
        assert_eq!(
            button_outline(&ui, neighbor),
            [edge, fill, fill, fill, fill, fill]
        );
    };
    check("Done", "Reset all keys");
    tap(&ui, Key::Backtab);
    check("Reset all keys", "Done");
    capture(&ui, "keyboard-focus");
    ui.set_keyboard(KeyboardView::default());
    ui.set_report(ReportView {
        step: ReportStep::Preview,
        content: "{}".into(),
        ..Default::default()
    });
    check("Close report", "Save report…");
    capture(&ui, "report-focus");
    tap(&ui, Key::Tab);
    check("Save report…", "Close report");
    ui.hide().unwrap();
}

#[test]
fn the_search_hint_and_clear_mark_use_the_control_color_pair() {
    let ui = software_window();
    let theme = ui.global::<Theme>();
    theme.set_high_contrast(true);
    ui.set_text_size(14.);
    ui.set_screen(Screen {
        home: true,
        ..Default::default()
    });
    ui.set_library(LibraryView {
        showing: true,
        folder: "Games".into(),
        status: LibraryStatus::Ready,
        ..Default::default()
    });
    ui.window().set_size(LogicalSize::new(900., 640.));
    ui.show().unwrap();

    let black = Color::from_rgb_u8(0, 0, 0);
    let white = Color::from_rgb_u8(255, 255, 255);
    for (window, text) in [(black, white), (white, black)] {
        theme.set_system_colors(SystemColors {
            active: true,
            window,
            text,
            button: text,
            button_text: window,
            disabled: text,
            highlight: text,
            highlighted_text: window,
        });
        let image = ui.window().take_snapshot().unwrap();
        let field = find(&ui, "Search games");
        let p = field.absolute_position();
        let (x, y) = (p.x.round() as usize, p.y.round() as usize);
        let size = field.size();
        let (w, h) = (size.width.round() as usize, size.height.round() as usize);
        // Exclude the field frame and any insertion caret.
        assert!(has_ink(&image, x + 20, y + 4, w / 2, h - 8), "hint");
        if window == black {
            capture(&ui, "search-contrast");
        }
        field.set_accessible_value("Signal");
        let image = ui.window().take_snapshot().unwrap();
        assert!(has_ink(&image, x + w - h - 4, y + 4, h, h - 8), "clear");
        if window == black {
            capture(&ui, "search-clear");
        }
        let position = slint::LogicalPosition::new(
            p.x + size.width - size.height / 2. - 4.,
            p.y + size.height / 2.,
        );
        let button = slint::platform::PointerEventButton::Left;
        ui.window()
            .dispatch_event(WindowEvent::PointerMoved { position });
        ui.window()
            .dispatch_event(WindowEvent::PointerPressed { position, button });
        ui.window()
            .dispatch_event(WindowEvent::PointerReleased { position, button });
        ui.window().dispatch_event(WindowEvent::PointerExited);
        assert_eq!(field.accessible_value().as_deref(), Some(""));
    }
}

#[test]
fn contrast_controls_keep_text_and_focus_visible() {
    let ui = software_window();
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
            assert_eq!(action_outline(&ui), [fill, fill, ink, ink, ink, fill]);
            let origin = find(&ui, "Open game").absolute_position();
            let position = slint::LogicalPosition::new(origin.x + 20., origin.y + 12.);
            ui.window()
                .dispatch_event(WindowEvent::PointerMoved { position });
            let hover = action_outline(&ui);
            assert!(hover[0][1] > fill[1], "the primary hover should brighten");
            assert_eq!(hover[2..5], [ink; 3]);
            let button = slint::platform::PointerEventButton::Left;
            ui.window()
                .dispatch_event(WindowEvent::PointerPressed { position, button });
            assert_eq!(action_outline(&ui), [fill, fill, ink, ink, ink, fill]);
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
        assert_eq!(action_outline(&ui), [fill, fill, ink, ink, ink, fill]);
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
            ..Default::default()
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

#[test]
fn true_black_preserves_system_contrast_and_returns_to_the_live_desktop() {
    use i_slint_backend_selector::with_global_context;
    use slint::private_unstable_api::re_exports::ColorScheme::{Dark, Light, Unknown};
    let ui = software_window();
    app::brand::connect(&ui, None);
    app::connect_appearance(&ui);
    let theme = ui.global::<Theme>();
    let desktop = |scheme| with_global_context(|c| c.set_color_scheme(scheme)).unwrap();
    let settle =
        || i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(20));
    let black = Color::from_rgb_u8(0, 0, 0);
    let white = Color::from_rgb_u8(255, 255, 255);
    ui.window().set_size(LogicalSize::new(800., 600.));
    ui.set_text_size(12.);
    ui.set_screen(Screen {
        home: true,
        volume: 100,
        text_size: 100,
        text_size_editable: true,
        launch_editable: true,
        speed_editable: true,
        display_editable: true,
        appearance_readable: true,
        ..Default::default()
    });
    desktop(Light);
    ui.show().unwrap();
    settle();
    let light = theme.get_background();
    assert!(light.red() > 220);
    theme.set_true_black(true);
    settle();
    let primary = action_outline(&ui);
    assert_eq!(primary[0], [255, 145, 121]);
    check_margin(&ui, "Open game", black);
    capture(&ui, "home-true-black");
    for scheme in [Dark, Unknown, Light] {
        desktop(scheme);
        settle();
        assert_eq!(theme.get_background(), black);
        assert_eq!(theme.get_header(), black);
        assert_eq!(theme.get_surface(), black);
        assert_eq!(action_outline(&ui), primary);
    }
    // The stock editor must stay legible and dark on a light desktop.
    ui.set_report(ReportView {
        step: ReportStep::Preview,
        content: r#"{"renderer": "software"}"#.into(),
        ..Default::default()
    });
    settle();
    readable(&ui, "Report contents");
    let editor = find(&ui, "Report contents");
    let pos = editor.absolute_position();
    let image = ui.window().take_snapshot().unwrap();
    let x = (pos.x + editor.size().width / 2.) as usize;
    let y = (pos.y + editor.size().height / 2.) as usize;
    let p = image.as_slice()[y * image.width() as usize + x];
    assert!(p.r.max(p.g).max(p.b) < 85);
    ui.set_report(ReportView::default());

    ui.set_settings(SettingsView {
        showing: true,
        return_focus: false,
    });
    settle();
    tap(&ui, Key::Tab);
    tap(&ui, Key::Tab);
    let focused = button_outline(&ui, "Appearance · True black");
    assert_eq!(focused[2], [255, 208, 106]);
    capture(&ui, "settings-true-black");
    let check_choice = |name: &str| {
        readable(&ui, name);
        let row = find(&ui, name);
        let image = ui.window().take_snapshot().unwrap();
        for (part, [x, y, width, height]) in
            ["caption", "value"].into_iter().zip(setting_edges(&row))
        {
            assert!(has_ink(&image, x, y, width, height), "{name} {part}");
        }
    };
    check_choice("Appearance · True black");
    theme.set_high_contrast(true);
    settle();
    assert_eq!(theme.get_background(), white);
    find(&ui, "Appearance · True black when high contrast is off");
    let window = Color::from_rgb_u8(10, 18, 26);
    theme.set_system_colors(SystemColors {
        active: true,
        window,
        text: white,
        button: white,
        button_text: black,
        disabled: white,
        highlight: white,
        highlighted_text: black,
    });
    assert_eq!(theme.get_surface(), window);
    check_choice("Appearance · True black when high contrast is off");
    theme.set_high_contrast(false);
    settle();
    assert_eq!(theme.get_surface(), black);
    assert_eq!(button_outline(&ui, "Appearance · True black"), focused);

    desktop(Dark);
    theme.set_true_black(false);
    settle();
    find(&ui, "Appearance · System");
    assert_eq!(theme.get_background(), Color::from_rgb_u8(28, 25, 32));
    desktop(Light);
    settle();
    assert_eq!(theme.get_background(), light);
    ui.hide().unwrap();
}

#[test]
fn true_black_changes_the_bars_without_tinting_or_moving_the_game() {
    use slint::Rgba8Pixel;
    let ui = software_window();
    ui.window().set_size(LogicalSize::new(800., 480.));
    // Fit an opaque 4:3 picture between two 80-pixel bars. Include dark
    // and bright pixels right up to the boundary on each side.
    let mut picture = slint::SharedPixelBuffer::new(640, 480);
    let (rows, rest) = picture.make_mut_slice().as_chunks_mut::<640>();
    assert!(rest.is_empty());
    for (y, row) in rows.iter_mut().enumerate() {
        row[..320].fill(Rgba8Pixel::new(1, 2, (y % 256) as u8, 255));
        row[320..].fill(Rgba8Pixel::new(231, 255, 197, 255));
    }
    ui.set_game_image(slint::Image::from_rgba8(picture.clone()));
    ui.set_screen(Screen {
        full: true,
        playing: true,
        picture_size: PictureSize::Fit,
        ..Default::default()
    });
    ui.show().unwrap();
    for enabled in [false, true, false] {
        ui.global::<Theme>().set_true_black(enabled);
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(20));
        let image = ui.window().take_snapshot().unwrap();
        assert_eq!((image.width(), image.height()), (800, 480));
        let bar = if enabled {
            Rgba8Pixel::new(0, 0, 0, 255)
        } else {
            Rgba8Pixel::new(11, 10, 14, 255)
        };
        let (rows, rest) = image.as_slice().as_chunks::<800>();
        let (expected, tail) = picture.as_slice().as_chunks::<640>();
        assert!(rest.is_empty() && tail.is_empty());
        assert_eq!((rows.len(), expected.len()), (480, 480));
        for (row, source) in rows.iter().zip(expected) {
            assert!(row[..80].iter().chain(&row[720..]).all(|p| *p == bar));
            assert_eq!(&row[80..720], source);
        }
    }
}
