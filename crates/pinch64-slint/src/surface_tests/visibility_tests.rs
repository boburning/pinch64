// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use i_slint_backend_testing::{TestingBackend, TestingBackendOptions};
use pinch64_player::{MenuCommand, Pending, Phase};
use slint::platform::{Key, WindowEvent};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

pub(super) fn testing_backend() {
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

#[test]
fn a_clicked_game_can_leave_the_list() {
    use slint::platform::PointerEventButton::Left as button;
    testing_backend();
    for label in ["Continue", "Forget"] {
        let ui = AppWindow::new().unwrap();
        ui.window().set_size(LogicalSize::new(1060., 690.));
        ui.set_screen(Screen {
            home: true,
            ..Default::default()
        });
        ui.set_recent_games(slint::ModelRc::new(slint::VecModel::from(vec![
            crate::RecentGame {
                label: "Alpha.z64".into(),
                found: label == "Continue",
                continues: label == "Continue",
                ..Default::default()
            },
        ])));
        let clicks = Rc::new(Cell::new(0));
        // The player opens a game or forgets it before the click returns.
        let (weak, count) = (ui.as_weak(), clicks.clone());
        let leave = move |_| {
            count.set(count.get() + 1);
            let ui = weak.unwrap();
            ui.set_screen(Screen {
                waiting: true,
                ..ui.get_screen()
            });
            ui.set_recent_games(slint::ModelRc::default());
        };
        if label == "Continue" {
            ui.on_continue_recent(leave);
        } else {
            ui.on_forget_recent(leave);
        }
        ui.show().unwrap();
        draw(&ui);
        let position = {
            let row = ElementHandle::find_by_accessible_label(&ui, label).next();
            let (at, size) = row
                .map(|row| (row.absolute_position(), row.size()))
                .unwrap();
            slint::LogicalPosition::new(at.x + size.width / 2., at.y + size.height / 2.)
        };
        for event in [
            WindowEvent::PointerMoved { position },
            WindowEvent::PointerPressed { position, button },
            WindowEvent::PointerReleased { position, button },
        ] {
            ui.window().dispatch_event(event);
        }
        draw(&ui);
        assert_eq!(clicks.get(), 1, "{label}");
    }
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
fn fullscreen_frame_advance_and_volume_feedback_remain_readable_together() {
    let ui = compact();
    let mut picture = slint::SharedPixelBuffer::new(320, 240);
    picture
        .make_mut_slice()
        .fill(slint::Rgba8Pixel::new(28, 120, 210, 255));
    ui.set_game_image(slint::Image::from_rgba8(picture));
    ui.show().unwrap();
    let volume = "Volume 90%";
    let status = "Frame advance: 3 fields. F9 steps, Esc pauses.";
    let no_field = "Frame advance: 3 fields. Last step reached no field. F9 steps, Esc pauses.";
    let named =
        |label: &str| ElementHandle::find_by_accessible_label(&ui, label).collect::<Vec<_>>();
    let playing = Screen {
        playing: true,
        full: true,
        picture_size: crate::PictureSize::Stretch,
        ..Default::default()
    };
    for (width, height, size) in [
        (420., 400., 14.),
        (420., 400., 35.),
        (420., 400., 56.),
        (640., 480., 56.),
    ] {
        ui.window().set_size(LogicalSize::new(width, height));
        ui.set_text_size(size);
        for high_contrast in [false, true] {
            ui.global::<Theme>().set_high_contrast(high_contrast);
            let render = |screen| {
                ui.set_screen(screen);
                draw(&ui);
                ui.window().take_snapshot().unwrap()
            };
            let ordinary = render(playing.clone());
            let alone = render(Screen {
                notice: volume.into(),
                ..playing.clone()
            });
            assert_eq!(named(volume).len(), 1);
            let original_top = named(volume).first().unwrap().absolute_position().y;
            assert_ne!(alone.as_slice(), ordinary.as_slice());
            assert!(named(status).is_empty());
            for (blank, label) in [(false, status), (true, no_field)] {
                let held = Screen {
                    holding: true,
                    held_fields: 3,
                    held_blank: blank,
                    ..playing.clone()
                };
                let hold_only = render(held.clone());
                let both = render(Screen {
                    notice: volume.into(),
                    ..held.clone()
                });
                let rect = |name: &str| {
                    let items = named(name);
                    assert_eq!(items.len(), 1);
                    let item = &items[0];
                    let p = item.absolute_position();
                    let s = item.size();
                    assert!(p.x >= 0. && p.y >= 0.);
                    assert!(s.width > 0. && s.height > 0.);
                    assert!(p.x + s.width <= width && p.y + s.height <= height);
                    [p.x, p.y, p.x + s.width, p.y + s.height]
                };
                let hold = rect(label);
                let feedback = rect(volume);
                assert!(hold[3] <= feedback[1], "{size}px: {label} covers volume");
                // The renderer must actually draw readable light text and
                // a dark backing in each separately visible text region.
                for [left, top, right, bottom] in [hold, feedback] {
                    let mut light = 0;
                    let mut dark = 0;
                    for y in top.ceil() as usize..bottom.floor() as usize {
                        for x in left.ceil() as usize..right.floor() as usize {
                            let at = y * both.width() as usize + x;
                            let pixel = both.as_slice()[at];
                            light += usize::from(pixel.r.min(pixel.g).min(pixel.b) > 170);
                            dark += usize::from(pixel.r.max(pixel.g).max(pixel.b) < 85);
                            if top == hold[1] {
                                assert_eq!(pixel, hold_only.as_slice()[at]);
                            }
                        }
                    }
                    assert!(
                        light > 25 && dark > 25,
                        "{size}px: {light} light, {dark} dark"
                    );
                }
                let badges = ["AppWindow::hold-badge", "AppWindow::feedback-badge"].map(|id| {
                    let item = ElementHandle::find_by_element_id(&ui, id).next().unwrap();
                    let p = item.absolute_position();
                    let s = item.size();
                    [p.x, p.y, p.x + s.width, p.y + s.height]
                });
                for (index, pixel) in both.as_slice().iter().enumerate() {
                    let x = (index % both.width() as usize) as f32;
                    let y = (index / both.width() as usize) as f32;
                    if !badges.iter().any(|[l, t, r, b]| {
                        x >= l.floor() && x < r.ceil() && y >= t.floor() && y < b.ceil()
                    }) {
                        assert_eq!(*pixel, ordinary.as_slice()[index]);
                    }
                }
                // Notice expiry only removes feedback; the held frame and
                // its status do not move. A subsequent notice can reappear.
                let expired = render(held);
                assert_eq!(expired.as_slice(), hold_only.as_slice());
                assert!(named(volume).is_empty());
                assert!(!named(label).is_empty());
            }
            // A further F9 result arrives while the same volume notice
            // is still projected, including a step with no new field.
            let stepping = Screen {
                holding: true,
                held_fields: 3,
                notice: volume.into(),
                ..playing.clone()
            };
            render(stepping.clone());
            render(Screen {
                held_blank: true,
                ..stepping
            });
            assert!(named(status).is_empty());
            assert_eq!(named(no_field).len(), 1);
            assert_eq!(named(volume).len(), 1);
            assert_eq!(render(playing.clone()).as_slice(), ordinary.as_slice());
            render(Screen {
                notice: volume.into(),
                ..playing.clone()
            });
            assert_eq!(
                named(volume).first().unwrap().absolute_position().y,
                original_top
            );
        }
    }
    ui.global::<Theme>().set_high_contrast(false);
    ui.window().set_size(LogicalSize::new(640., 480.));
    ui.set_text_size(28.);
    ui.set_screen(Screen {
        full: false,
        holding: true,
        held_fields: 3,
        held_blank: true,
        notice: volume.into(),
        ..playing
    });
    draw(&ui);
    assert_eq!(named(no_field).len(), 1);
    assert_eq!(named(volume).len(), 1);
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
        let background = ElementHandle::find_by_element_id(&ui, "AppWindow::banner")
            .next()
            .unwrap();
        assert!(save.absolute_position().y >= background.absolute_position().y);
        assert!(
            stage.absolute_position().y + 8. < background.absolute_position().y,
            "stage starts at {} and save warning starts at {} (holding {holding})",
            stage.absolute_position().y,
            background.absolute_position().y
        );
        assert!(save.absolute_position().y + save.size().height <= pad.absolute_position().y + 1.);
        assert!(pad.absolute_position().y + pad.size().height <= 400.);
    }
    ui.hide().unwrap();
}

#[test]
fn a_warning_does_not_cover_the_missing_picture_message() {
    let ui = compact();
    ui.show().unwrap();
    let sizes = [(26., false), (14., true), (28., false), (35., true)];
    for (silent, (size, stacked)) in [false, true]
        .into_iter()
        .flat_map(|silent| sizes.map(|size| (silent, size)))
    {
        let alert = if silent {
            "No sound. Check your system’s playback device."
        } else {
            "Progress changed outside Pinch64. Pause for recovery steps."
        };
        ui.set_text_size(size);
        let render = |no_picture, refused| {
            ui.set_screen(Screen {
                playing: true,
                holding: true,
                held_blank: true,
                no_picture,
                refused,
                save_blocked: !silent,
                conflict: !silent,
                no_audio: silent,
                pad_missing: stacked,
                primary_missing: stacked,
                memory_conflict: stacked,
                missing_pak: if stacked { 2 } else { 0 },
                ..Default::default()
            });
            draw(&ui);
            ui.window().take_snapshot().unwrap()
        };
        let plain = render(false, false);
        for refused in [false, true] {
            let waiting = render(true, refused);
            let sentence = if refused {
                "This game can’t start. Its file may be damaged or changed. Try another copy of it."
            } else {
                "Waiting for a picture from the game."
            };
            let shown = ElementHandle::find_by_accessible_label(&ui, sentence).collect::<Vec<_>>();
            // The refusal is final, so a screen reader hears it too.
            let polite = Some(i_slint_backend_testing::AccessibleLiveness::Polite);
            let spoken = shown.iter().any(|e| e.accessible_live_region() == polite);
            assert_eq!((shown.is_empty(), spoken), (false, refused));
            let warning = ElementHandle::find_by_accessible_label(&ui, alert)
                .next()
                .unwrap();
            // The banner can trim its inset at large sizes. Check every row
            // from its real edge, including any partially covered pixel.
            let background = ElementHandle::find_by_element_id(&ui, "AppWindow::banner")
                .next()
                .unwrap();
            assert!(background.absolute_position().y <= warning.absolute_position().y);
            let top = background.absolute_position().y.floor() as usize;
            let split = top * waiting.width() as usize;
            let (picture, banner) = waiting.as_slice().split_at(split);
            let (before, original) = plain.as_slice().split_at(split);
            assert!(
                picture
                    .iter()
                    .zip(before)
                    .any(|(a, b)| a.r.abs_diff(b.r) > 90),
                "{size}px, silent {silent}: waiting message is missing"
            );
            assert!(
                banner == original,
                "{size}px, silent {silent}: waiting message behind warning"
            );
        }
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
    let read_to_end = || {
        for pages in 1..=20 {
            route(ScrollDown);
            if top() + headings.size().height <= notice.size().height + 1. {
                return pages;
            }
        }
        panic!("cannot read the end of the report notice")
    };
    read_to_end();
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

    // When preparation fails there is no report to review.
    ui.set_report(ReportView {
        step: ReportStep::Failed,
        ..Default::default()
    });
    draw(&ui);
    inside(&ui, "Close report");
    inside(&ui, "Save report…");
    assert_eq!(
        button(&ui, "Save report…").accessible_enabled(),
        Some(false)
    );
    assert!(
        ElementHandle::find_by_accessible_label(&ui, "Report contents")
            .next()
            .is_none()
    );
    assert!(top().abs() <= 1.);
    let height = notice.size().height;
    assert!(
        notice.absolute_position().y + height
            <= button(&ui, "Close report").absolute_position().y + 1.
    );
    let pages = read_to_end();
    for _ in 0..pages {
        route(ScrollUp);
    }
    assert!(top().abs() <= 1.);
    ui.set_text_size(30.);
    draw(&ui);
    assert!(top().abs() <= 1.);
    assert!(headings.size().height <= notice.size().height + 1.);
    capture(&ui, "report-unavailable");
    route(Activate);
    assert_eq!(requests.take(), [(ReportAction::Back, "".into())]);
    ui.hide().unwrap();
}

#[test]
fn the_resting_menu_shows_where_more_actions_remain() {
    testing_backend();
    let ui = AppWindow::new().unwrap();
    ui.window().set_size(LogicalSize::new(800., 520.));
    ui.on_desktop_text(|| 14.);
    ui.set_screen(Screen {
        paused: true,
        can_resume: true,
        text_size: 100,
        ..Default::default()
    });
    ui.set_progress(ProgressView {
        focus: Intent::Resume,
        ready: true,
        ..Default::default()
    });
    ui.show().unwrap();
    draw(&ui);
    let list = ElementHandle::find_by_element_id(&ui, "SessionPanel::scroll")
        .next()
        .unwrap();
    // Look for contrasting ink in each arrow position, away from the
    // thumb. Don't depend on individual antialiased pixels or text metrics.
    let check = |expected: [bool; 2]| {
        let image = ui.window().take_snapshot().unwrap();
        let bounds = list.size();
        let pos = list.absolute_position();
        let scale = ui.window().scale_factor();
        let side = (14. * scale).round() as usize;
        let x = ((pos.x + bounds.width) * scale).round() as usize - side;
        let ink = |edge: f32| has_ink(&image, x, (edge * scale).round() as usize, side, side);
        assert_eq!([ink(pos.y), ink(pos.y + bounds.height - 14.)], expected);
    };
    for (scale_factor, width, height, text) in [(1.25, 420., 400., 28.), (1., 800., 520., 14.)] {
        let size = LogicalSize::new(width, height);
        // Slint 1.19's testing adapter stores the supplied size at 1×.
        // Give the software buffer its physical extent, then the layout
        // the logical viewport that a native resize would report.
        ui.window().set_size(size.to_physical(scale_factor));
        ui.window()
            .dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor });
        ui.window().dispatch_event(WindowEvent::Resized { size });
        ui.set_text_size(text);
        draw(&ui);
        for (dark, contrast) in [(true, false), (false, false), (false, true), (true, true)] {
            ui.global::<Theme>().set_dark(dark);
            ui.global::<Theme>().set_high_contrast(contrast);
            check([false, true]);
        }
    }
    // Automatic scrolling may leave just the empty padding offscreen.
    keystroke(&ui, Key::Backtab);
    within_scroll(&ui, "SessionPanel", "Diagnostics…");
    check([true, false]);
    keystroke(&ui, Key::Tab);
    within_scroll(&ui, "SessionPanel", "Resume");
    check([false, true]);
    wheel(&ui, &list, false, -80.);
    check([true, true]);
    capture(&ui, "pause-middle-contrast");
    wheel(&ui, &list, false, -10_000.);
    check([true, false]);
    ui.window().set_size(LogicalSize::new(1280., 1080.));
    draw(&ui);
    within_scroll(&ui, "SessionPanel", "Resume");
    within_scroll(&ui, "SessionPanel", "Diagnostics…");
    check([false, false]);
    ui.hide().unwrap();
}

#[test]
fn pause_shows_gamepads_with_the_reconnect_hint() {
    testing_backend();
    for (width, height, missing, text_size, name) in [
        (1060., 690., false, 100, "pause-menu"),
        (1280., 800., true, 150, "pause-reconnect"),
    ] {
        let ui = AppWindow::new().unwrap();
        ui.window().set_size(LogicalSize::new(width, height));
        ui.on_desktop_text(|| 14.);
        ui.set_screen(Screen {
            paused: true,
            can_resume: true,
            pad_missing: missing,
            primary_missing: missing,
            text_size,
            text_size_editable: true,
            volume: 100,
            ..Default::default()
        });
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
        draw(&ui);
        capture(&ui, name);
        within_scroll(&ui, "SessionPanel", "Resume");
        within_scroll(&ui, "SessionPanel", "Gamepads…");
        if missing {
            let hint = ElementHandle::find_by_accessible_label(
                &ui,
                "To reconnect gamepad 1, hold Back and press the bottom face button on the returning gamepad. You can also open Gamepads.",
            )
            .next()
            .unwrap();
            let list = ElementHandle::find_by_element_id(&ui, "SessionPanel::scroll")
                .next()
                .unwrap();
            assert!(hint.size().height > 0.);
            assert!(hint.absolute_position().y >= list.absolute_position().y);
            assert!(
                hint.absolute_position().y + hint.size().height
                    <= button(&ui, "Resume").absolute_position().y
            );
        } else {
            within_scroll(&ui, "SessionPanel", "Text size · 100%");
            // The taller Windows heading used to clip this button.
            within_scroll(&ui, "SessionPanel", "Speed and rewind…");
            ui.window().set_size(LogicalSize::new(1280., 800.));
            draw(&ui);
            within_scroll(&ui, "SessionPanel", "Resume");
            within_scroll(&ui, "SessionPanel", "Diagnostics…");
        }
        keystroke(&ui, Key::Return);
        assert_eq!(requests.take(), [Intent::Resume]);
        ui.hide().unwrap();
    }
}

#[test]
fn paused_panels_keep_the_same_dim_picture() {
    testing_backend();
    let ui = AppWindow::new().unwrap();
    ui.window().set_size(LogicalSize::new(1060., 690.));
    let bright = slint::Rgba8Pixel::new(248, 0, 0, 255);
    let mut picture = slint::SharedPixelBuffer::new(4, 3);
    picture.make_mut_slice().fill(bright);
    ui.set_game_image(slint::Image::from_rgba8(picture));
    ui.show().unwrap();
    // Well inside the picture, clear of any menu, badge or title.
    let edge = || {
        draw(&ui);
        let image = ui.window().take_snapshot().unwrap();
        image.as_slice()[image.as_slice().len() / 2 + 48]
    };
    let playing = Screen {
        playing: true,
        picture_size: crate::PictureSize::Stretch,
        ..Default::default()
    };
    ui.set_screen(playing.clone());
    assert_eq!(edge(), bright);
    let paused = Screen {
        paused: true,
        playing: false,
        can_resume: true,
        ..playing.clone()
    };
    ui.set_screen(paused.clone());
    let dim = edge();
    assert!(dim.r > dim.b && dim.r < bright.r);
    ui.set_gamepads(GamepadView {
        showing: true,
        ..Default::default()
    });
    assert_eq!(edge(), dim);
    ui.set_room(crate::RoomPanelView {
        playing: true,
        menu: true,
        paused: true,
        ..Default::default()
    });
    assert_eq!(edge(), dim);
    ui.set_gamepads(GamepadView::default());
    assert_eq!(edge(), dim);
    // This player can open the room menu without stopping the game.
    ui.set_screen(playing.clone());
    ui.set_room(crate::RoomPanelView {
        paused: false,
        ..ui.get_room()
    });
    assert_eq!(edge(), dim);
    ui.set_room(crate::RoomPanelView::default());
    ui.set_screen(Screen {
        interrupted: true,
        playing: false,
        ..playing.clone()
    });
    ui.set_report(ReportView {
        step: ReportStep::Preview,
        ..Default::default()
    });
    assert_eq!(edge(), dim);
    ui.set_report(ReportView::default());
    // The short pause during a quick load has no menu.
    ui.set_screen(Screen {
        quick: true,
        ..paused
    });
    assert_eq!(edge(), bright);
    ui.set_screen(playing);
    assert_eq!(edge(), bright);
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

    for resize in [false, true] {
        ui.window().dispatch_event(WindowEvent::KeyPressed {
            text: Key::Space.into(),
        });
        hide();
        if resize {
            // Slint reveals the focused row when the window is resized.
            ui.window().set_size(LogicalSize::new(420., 416.));
            draw(&ui);
        } else {
            wheel(&ui, &list, over_bar, 100_000.);
        }
        within_scroll(&ui, "SessionPanel", label);
        ui.window().dispatch_event(WindowEvent::KeyReleased {
            text: Key::Space.into(),
        });
        assert!(requests.borrow().is_empty(), "revived a held action");
    }
    activate();
    assert_eq!(requests.take(), [Intent::EndGame]);
    ui.hide().unwrap();
}

#[test]
fn long_pause_menu_notices_are_readable_without_a_pointer() {
    main_menu_notices_are_readable_without_a_pointer(false, false);
}

#[test]
fn long_home_menu_notices_are_readable_without_a_pointer() {
    main_menu_notices_are_readable_without_a_pointer(true, false);
}

#[test]
fn long_translated_pause_notices_are_readable_without_a_pointer() {
    main_menu_notices_are_readable_without_a_pointer(false, true);
}

fn main_menu_notices_are_readable_without_a_pointer(home: bool, translated: bool) {
    testing_backend();
    let ui = AppWindow::new().unwrap();
    if translated {
        pseudolocale(&ui, "long").unwrap();
    }
    ui.window().set_size(LogicalSize::new(420., 400.));
    ui.set_text_size(28.);
    let (phase, list_id, action, intent, first, last) = if home {
        let status = ["Couldn’t read this game. Check the file and try again."; 8].join("\n");
        ui.set_screen(Screen {
            home: true,
            status: status.clone().into(),
            ..Default::default()
        });
        (
            Phase::Home,
            "AppWindow::home",
            "Open game",
            Intent::OpenGame,
            status.clone(),
            status,
        )
    } else {
        ui.set_screen(Screen {
            paused: true,
            can_resume: true,
            pad_missing: true,
            primary_missing: true,
            no_audio: true,
            rejected_write: true,
            ..Default::default()
        });
        ui.set_progress(ProgressView {
            focus: Intent::Resume,
            ready: true,
            ..Default::default()
        });
        (Phase::Paused, "SessionPanel::scroll", "Resume", Intent::Resume,
                "To reconnect gamepad 1, hold Back and press the bottom face button on the returning gamepad. You can also open Gamepads.".to_owned(),
                "The cartridge was busy and rejected some save writes. The game may have retried. Keep an earlier backup until you check your progress after reopening.".to_owned())
    };
    let action = if translated {
        "⟦Réšümé··⟧"
    } else {
        action
    };
    let first = if translated {
        "réçöññéçt".to_owned()
    } else {
        first
    };
    let last = if translated {
        "réöpéñîñg".to_owned()
    } else {
        last
    };
    let notices = |needle: &str| {
        i_slint_backend_testing::ElementQuery::from_root(&ui)
            .match_descendants()
            .find_all()
            .into_iter()
            .find(|e| {
                e.accessible_role() == Some(i_slint_backend_testing::AccessibleRole::Text)
                    && e.accessible_label().as_deref().is_some_and(|label| {
                        if translated {
                            label.contains(needle)
                        } else {
                            label == needle
                        }
                    })
            })
    };
    let requests = Rc::new(RefCell::new(Vec::new()));
    let seen = requests.clone();
    ui.on_request(move |intent| seen.borrow_mut().push(intent));
    let weak = ui.as_weak();
    ui.on_move_focus(move |forward| app::menu::move_focus(&weak.unwrap(), forward));
    ui.show().unwrap();
    draw(&ui);
    let list = ElementHandle::find_by_element_id(&ui, list_id)
        .next()
        .unwrap();
    within_list(&ui, list_id, action);
    assert!(ui.get_menu_reads_arrows());
    let row = button(&ui, action);
    let origin = || row.absolute_position().y - list.absolute_position().y;
    let extent = list.size().height;
    let start = origin();
    assert!(start >= -1. && start + row.size().height <= extent + 1.);
    // Modified page keys are not menu commands.
    ui.window().dispatch_event(WindowEvent::KeyPressed {
        text: Key::Control.into(),
    });
    keystroke(&ui, Key::PageUp);
    ui.window().dispatch_event(WindowEvent::KeyReleased {
        text: Key::Control.into(),
    });
    assert!((origin() - start).abs() <= 1.);
    assert!(requests.borrow().is_empty());
    // A held action must not fire on release after reading begins.
    ui.window().dispatch_event(WindowEvent::KeyPressed {
        text: Key::Return.into(),
    });
    keystroke(&ui, Key::PageUp);
    assert!(
        origin() > start + 1.,
        "Page Up did not read earlier text on {list_id}"
    );
    ui.window().dispatch_event(WindowEvent::KeyReleased {
        text: Key::Return.into(),
    });
    assert!(requests.borrow().is_empty());
    // The page steps must overlap and reach the first line. The list
    // viewport sweeps a continuous interval in content coordinates.
    let route = |command| app::menu::navigate(&ui, phase, Pending::None, vec![command]);
    let read_to_top = |ascend: &dyn Fn()| {
        let mut previous = origin();
        for _ in 0..64 {
            ascend();
            draw(&ui);
            let next = origin();
            assert!(
                next >= previous - 1. && next - previous < extent,
                "gap or reversal on {list_id}: {previous} -> {next}"
            );
            if (next - previous).abs() <= 1. {
                return;
            }
            previous = next;
        }
        panic!("did not reach top");
    };
    read_to_top(&|| route(MenuCommand::ScrollUp));
    let first = notices(&first).expect("first notice can be seen");
    assert!(
        first.absolute_position().y >= list.absolute_position().y - 1.
            && first.absolute_position().y < list.absolute_position().y + extent,
        "first line not visible"
    );
    assert!(
        origin() >= extent,
        "focused action unexpectedly visible while reading earlier text"
    );
    assert!(requests.borrow().is_empty());
    let mut previous = origin();
    let mut reached_end = false;
    for _ in 0..64 {
        if let Some(end) = notices(&last) {
            let bottom = end.absolute_position().y + end.size().height - list.absolute_position().y;
            if bottom > 0. && bottom <= extent + 1. {
                reached_end = true;
                break;
            }
        }
        route(MenuCommand::ScrollDown);
        draw(&ui);
        let next = origin();
        assert!(
            next <= previous + 1. && previous - next < extent,
            "gap or reversal on {list_id}: {previous} -> {next}"
        );
        previous = next;
    }
    assert!(reached_end, "last notice line never visible on {list_id}");
    assert!(requests.borrow().is_empty());
    // A fresh activation on the hidden action only reveals it. Release
    // and activate again; then the same action, not its neighbour, acts.
    read_to_top(&|| keystroke(&ui, Key::UpArrow));
    route(MenuCommand::Activate);
    assert!(requests.borrow().is_empty());
    within_list(&ui, list_id, action);
    route(MenuCommand::Activate);
    assert_eq!(requests.take(), [intent]);
    // A roomier layout can fit the same notices and first action; return
    // to ordinary vertical focus navigation without any extra stop. At
    // compact size, removing the underlying notice (for example, after
    // reconnecting and fixing audio) must do the same, not resume play.
    let neighbour = if home {
        Intent::Setup
    } else {
        Intent::Fullscreen
    };
    ui.window().set_size(LogicalSize::new(1060., 1800.));
    draw(&ui);
    route(MenuCommand::ScrollDown);
    route(MenuCommand::Activate);
    assert_eq!(requests.take(), [neighbour]);
    route(MenuCommand::ScrollUp);
    route(MenuCommand::Activate);
    assert_eq!(requests.take(), [intent]);
    ui.window().set_size(LogicalSize::new(420., 400.));
    draw(&ui);
    route(MenuCommand::ScrollUp);
    draw(&ui);
    ui.set_screen(Screen {
        home,
        paused: !home,
        can_resume: !home,
        ..Default::default()
    });
    draw(&ui);
    assert!(
        requests.borrow().is_empty(),
        "clearing notice activated a command"
    );
    // Home still routes arrows for the file hint. Once the long
    // result clears it fits, so Down moves to Game setup immediately.
    assert_eq!(ui.get_menu_reads_arrows(), home);
    route(MenuCommand::ScrollDown);
    route(MenuCommand::Activate);
    assert_eq!(requests.take(), [neighbour]);
    route(MenuCommand::ScrollUp);
    route(MenuCommand::Activate);
    assert_eq!(requests.take(), [intent]);
    ui.hide().unwrap();
    if translated {
        slint::select_bundled_translation("").unwrap();
    }
}

#[test]
fn main_menu_reading_keeps_controller_routing_current_before_a_frame() {
    testing_backend();
    for (home, short_notice) in [(true, false), (false, false), (true, true), (false, true)] {
        let ui = AppWindow::new().unwrap();
        ui.window().set_size(LogicalSize::new(420., 400.));
        ui.set_text_size(28.);
        let ordinary = Screen {
            home,
            paused: !home,
            can_resume: !home,
            status: if short_notice {
                "Ready".into()
            } else {
                Default::default()
            },
            ..Default::default()
        };
        let long = Screen {
            status: ["Check progress before starting another action."; 12]
                .join("\n")
                .into(),
            ..ordinary.clone()
        };
        ui.set_screen(ordinary.clone());
        if !home {
            ui.set_progress(ProgressView {
                focus: Intent::Resume,
                ready: true,
                ..Default::default()
            });
        }
        let requests = Rc::new(RefCell::new(Vec::new()));
        let seen = requests.clone();
        ui.on_request(move |intent| seen.borrow_mut().push(intent));
        let weak = ui.as_weak();
        ui.on_move_focus(move |forward| app::menu::move_focus(&weak.unwrap(), forward));
        ui.show().unwrap();
        draw(&ui);
        let phase = if home { Phase::Home } else { Phase::Paused };
        let (action, next) = if home {
            (Intent::OpenGame, Intent::Setup)
        } else {
            (Intent::Resume, Intent::Fullscreen)
        };
        let route = |command| app::menu::navigate(&ui, phase, Pending::None, vec![command]);
        // Observer projection can change the notice and immediately route
        // a controller edge; no render or mock time in between.
        ui.set_screen(long.clone());
        route(MenuCommand::ScrollUp);
        draw(&ui);
        route(MenuCommand::Activate);
        if requests.borrow().is_empty() {
            route(MenuCommand::Activate);
        }
        assert_eq!(
            requests.take(),
            [action],
            "new long notice changed focused command (home {home})"
        );
        assert!(ui.get_menu_reads_arrows());
        ui.set_screen(ordinary.clone());
        route(MenuCommand::ScrollDown);
        draw(&ui);
        route(MenuCommand::Activate);
        assert_eq!(
            requests.take(),
            [next],
            "cleared notice caused stale page routing (home {home})"
        );
        // Neither the first action nor its preferred model row is focused
        // now. Layout measurement and direction dispatch must still keep
        // this command when another long notice is projected.
        ui.set_screen(long.clone());
        route(MenuCommand::ScrollUp);
        draw(&ui);
        route(MenuCommand::Activate);
        if requests.borrow().is_empty() {
            route(MenuCommand::Activate);
        }
        assert_eq!(
            requests.take(),
            [next],
            "long notice moved focus from another row (home {home})"
        );
        ui.set_screen(ordinary);
        route(MenuCommand::ScrollUp);
        draw(&ui);
        route(MenuCommand::Activate);
        assert_eq!(
            requests.take(),
            [action],
            "clearing from another row (home {home})"
        );
        ui.hide().unwrap();
    }
}

#[test]
fn home_notice_reading_does_not_steal_folder_navigation() {
    testing_backend();
    let ui = AppWindow::new().unwrap();
    ui.set_text_size(28.);
    ui.window().set_size(LogicalSize::new(420., 400.));
    ui.set_screen(Screen {
        home: true,
        status: ["Couldn’t read this game. Check the file and try again."; 8]
            .join("\n")
            .into(),
        ..Default::default()
    });
    ui.show().unwrap();
    draw(&ui);
    assert!(ui.get_menu_reads_arrows());
    // The in-app picker owns Up/Down while it covers Home, even before
    // Home's long notice has been removed from the underlying model.
    ui.set_folder_rows(ModelRc::new(VecModel::from(vec![
        StandardListViewItem::from("Alpha"),
        StandardListViewItem::from("Beta"),
    ])));
    ui.set_folders(FolderView {
        showing: true,
        folder: "/games".into(),
        title: "Choose a game".into(),
        files: true,
        count: 2,
        selected: 0,
        status: FolderStatus::Ready,
        key: "1".into(),
        ..Default::default()
    });
    assert!(!ui.get_menu_reads_arrows());
    draw(&ui);
    let route = |command| app::menu::navigate(&ui, Phase::Home, Pending::None, vec![command]);
    route(MenuCommand::ScrollDown);
    draw(&ui);
    let row = ElementHandle::find_by_accessible_label(&ui, "2 of 2. Beta")
        .next()
        .unwrap();
    assert_eq!(row.accessible_item_selected(), Some(true));
    route(MenuCommand::ScrollUp);
    draw(&ui);
    let row = ElementHandle::find_by_accessible_label(&ui, "1 of 2. Alpha")
        .next()
        .unwrap();
    assert_eq!(row.accessible_item_selected(), Some(true));
    ui.hide().unwrap();
}

#[test]
fn close_report_is_presented_with_the_result_when_it_becomes_available() {
    let ui = compact();
    ui.show().unwrap();
    for (step, content, message) in [
        (
            ReportStep::Preview,
            "{}",
            "No game names, paths or saves. Review before sharing.",
        ),
        (
            ReportStep::Failed,
            "",
            "Couldn’t prepare the report. Reopen Diagnostics to try again.",
        ),
    ] {
        ui.set_report(ReportView {
            step: ReportStep::Preparing,
            ..Default::default()
        });
        draw(&ui);
        let pending = button(&ui, "Close report");
        assert_eq!(pending.accessible_enabled(), Some(false));
        assert!(
            ElementHandle::find_by_accessible_label(&ui, "Preparing report…")
                .next()
                .is_some()
        );

        ui.set_report(ReportView {
            step,
            content: content.into(),
            ..Default::default()
        });
        // The outgoing button must never become a focus target, even
        // before Slint removes it on the next frame.
        assert_ne!(pending.accessible_enabled(), Some(true));
        draw(&ui);
        assert!(!pending.is_valid());
        let close = button(&ui, "Close report");
        assert_eq!(close.accessible_enabled(), Some(true));
        assert_eq!(close.accessible_description().unwrap(), message);

        ui.set_report(ReportView::default());
        draw(&ui);
    }
}

#[test]
fn outgoing_save_description_clears_when_the_report_closes() {
    let ui = compact();
    ui.show().unwrap();
    ui.set_report(ReportView {
        step: ReportStep::Saved,
        content: "{}".into(),
        ..Default::default()
    });
    draw(&ui);
    let save = button(&ui, "Save report…");
    assert_eq!(save.accessible_description().unwrap(), "Report saved.");

    // The outgoing button can still send a description change while
    // the accessibility adapter switches back to the previous page.
    ui.set_report(ReportView::default());
    assert!(save.accessible_description().is_none_or(|s| s.is_empty()));
    draw(&ui);

    ui.set_report(ReportView {
        step: ReportStep::Failed,
        ..Default::default()
    });
    draw(&ui);
    assert_eq!(
        button(&ui, "Close report")
            .accessible_description()
            .unwrap(),
        "Couldn’t prepare the report. Reopen Diagnostics to try again."
    );
}

#[test]
fn opening_pause_with_long_notices_keeps_resume_in_view() {
    let ui = compact();
    ui.set_screen(Screen {
        paused: true,
        can_resume: true,
        pad_missing: true,
        no_audio: true,
        ..Default::default()
    });
    ui.set_progress(ProgressView {
        focus: Intent::Resume,
        ready: true,
        ..Default::default()
    });
    ui.show().unwrap();
    ui.window().take_snapshot().unwrap();
    within_scroll(&ui, "SessionPanel", "Resume");
    draw(&ui);
    within_scroll(&ui, "SessionPanel", "Resume");
    // Paging can put the same focused action outside the visible subtree.
    let action = button(&ui, "Resume");
    let detail = || {
        assert_eq!(action.accessible_label().unwrap(), "Resume");
        action.accessible_description().unwrap_or_default()
    };
    assert_eq!(
        detail(),
        "Gamepad disconnected. You can also open Gamepads."
    );

    // The instruction can be completely above the viewport at this size.
    let mut screen = ui.get_screen();
    screen.primary_missing = true;
    ui.set_screen(screen.clone());
    draw(&ui);
    let reconnect = "To reconnect gamepad 1, hold Back and press the bottom face button on the returning gamepad. You can also open Gamepads.";
    assert_eq!(detail(), reconnect);
    tap_key(&ui, Key::PageUp);
    draw(&ui);
    assert_eq!(detail(), reconnect);

    screen.buffered = true;
    ui.set_screen(screen.clone());
    assert!(detail().contains("same save file"));
    screen.rejected_write = true;
    ui.set_screen(screen.clone());
    assert!(detail().contains("rejected some save writes"));
    let mut progress = ui.get_progress();
    progress.warning.port = 1;
    progress.warning.card = 4;
    ui.set_progress(progress);
    assert_eq!(action.accessible_label().unwrap(), "Review card warning…");
    let warning = action.accessible_description().unwrap();
    assert!(warning.contains("Card 4") && warning.contains("format"));
    assert!(!warning.contains("reconnect"));
    ui.set_progress(ProgressView::default());
    ui.set_screen(Screen {
        paused: true,
        can_resume: true,
        ..Default::default()
    });
    assert!(detail().is_empty());
    ui.hide().unwrap();
}

#[test]
fn a_new_pause_action_takes_one_press_before_the_next_scroll_frame() {
    use MenuCommand::{Activate, Next, Previous};
    use i_slint_backend_testing::{MotionPreference, set_motion_preference};

    let ui = compact();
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
    let requests = Rc::new(RefCell::new(Vec::new()));
    let seen = requests.clone();
    ui.on_request(move |intent| seen.borrow_mut().push(intent));
    let reports = Rc::new(RefCell::new(Vec::new()));
    let seen = reports.clone();
    ui.on_report_action(move |action, _| seen.borrow_mut().push(action));
    ui.show().unwrap();
    draw(&ui);

    // The callbacks log actions without replacing the page. Do not
    // advance mock time between a move and the following press.
    for motion in [MotionPreference::NoPreference, MotionPreference::Reduced] {
        set_motion_preference(motion);
        keystroke(&ui, Key::Backtab);
        within_scroll(&ui, "SessionPanel", "Diagnostics…");
        tap_key(&ui, Key::Tab);
        ui.window().take_snapshot().unwrap();
        if motion == MotionPreference::NoPreference {
            capture(&ui, "pause-wrap");
        }
        within_scroll(&ui, "SessionPanel", "Resume");
        tap_key(&ui, Key::Return);
        assert_eq!(requests.take(), [Intent::Resume]);

        tap_key(&ui, Key::Backtab);
        within_scroll(&ui, "SessionPanel", "Diagnostics…");
        tap_key(&ui, Key::Space);
        assert_eq!(reports.take(), [ReportAction::Show]);

        for command in [Next, Previous, Next] {
            app::menu::navigate(&ui, Phase::Paused, Pending::None, vec![command, Activate]);
        }
        assert_eq!(reports.take(), [ReportAction::Show]);
        assert_eq!(requests.take(), [Intent::Resume, Intent::Resume]);
        draw(&ui);
        within_scroll(&ui, "SessionPanel", "Resume");
    }

    // Reactivation keeps the same target. Leave the user's scroll
    // position alone until a fresh press asks to reveal Diagnostics.
    keystroke(&ui, Key::Backtab);
    let list = ElementHandle::find_by_element_id(&ui, "SessionPanel::scroll")
        .next()
        .unwrap();
    wheel(&ui, &list, false, 100_000.);
    window_activation(&ui, false);
    draw(&ui);
    window_activation(&ui, true);
    draw(&ui);
    within_scroll(&ui, "SessionPanel", "Resume");
    keystroke(&ui, Key::Return);
    assert!(reports.borrow().is_empty());
    within_scroll(&ui, "SessionPanel", "Diagnostics…");
    keystroke(&ui, Key::Return);
    assert_eq!(reports.take(), [ReportAction::Show]);
    ui.hide().unwrap();
}

#[test]
fn rapid_menu_navigation_keeps_diagnostics_in_view_after_a_full_lap() {
    use MenuCommand::{Next, Previous};

    testing_backend();
    // The fourteenth step wraps to Resume. Give the two groups the same time
    // regardless of how many strokes arrive between updates.
    for (command, first, second) in [(Next, 13, 14), (Next, 14, 13), (Previous, 1, 14)] {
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
    within_scroll(&ui, "SessionPanel", "Review save problem…");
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
        if review.size().height <= list.size().height {
            within_scroll(&ui, "SessionPanel", label);
        }
    };
    starts_in_view();

    // Move back without waiting for another frame.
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
fn a_large_warning_leaves_both_answers_in_sight() {
    use Question::*;

    testing_backend();
    for (question, size, name) in [
        (EndUnkept, 38., "End game anyway"),
        (CloseUnkept, 42., "Close anyway"),
        (End, 56., "End session"),
        (CopyEnd, 56., "Copy saves and end"),
        (Restart, 56., "Restart game"),
        (Replace, 56., "Replace state"),
        (Card, 56., "Resume and risk erasing saves"),
        (PictureDamaged, 56., "Use the settings for every game"),
        (PictureNewer, 56., "Use the settings for every game"),
        (
            PictureDelete,
            56.,
            "Delete this game’s own picture settings",
        ),
    ] {
        let ui = AppWindow::new().unwrap();
        ui.window().set_size(LogicalSize::new(420., 400.));
        ui.on_desktop_text(move || size / 2.);
        ui.set_screen(Screen {
            paused: true,
            text_size: 200,
            ..Default::default()
        });
        ui.set_progress(ProgressView {
            showing: matches!(question, CopyEnd | Restart | Replace),
            programming: matches!(question, CopyEnd | Restart | End),
            question,
            warning: if question == Card {
                CardWarning {
                    port: 1,
                    card: 3,
                    ..Default::default()
                }
            } else {
                CardWarning::default()
            },
            key: "large".into(),
            slot: 2,
            saved: "2026-12-21 11:09".into(),
            has_state: true,
            unkept: true,
            ..Default::default()
        });
        let approvals = Rc::new(RefCell::new(Vec::new()));
        let seen = approvals.clone();
        ui.on_confirm(move |key| seen.borrow_mut().push(key.to_string()));
        ui.show().unwrap();
        draw(&ui);
        let cancel = if question == Card {
            "Stay paused"
        } else {
            "Cancel"
        };
        inside(&ui, cancel);
        inside(&ui, name);
        let safe = button(&ui, cancel);
        let action = button(&ui, name);
        assert_eq!(action.accessible_enabled(), Some(false));
        if question == CopyEnd {
            // The full answer takes two lines on the taller page. Resize
            // the same question without replacing its action or arming it.
            for (height, heading, frame) in [
                (690., "Copy and end during a save?", "warning-copy-tall"),
                (400., "Copy earlier saves and end?", "warning-copy-short"),
            ] {
                ui.window().set_size(LogicalSize::new(420., height));
                draw(&ui);
                assert!(
                    ElementHandle::find_by_accessible_label(&ui, heading)
                        .next()
                        .is_some()
                );
                assert_eq!(action.accessible_label().unwrap(), name);
                assert_eq!(action.accessible_enabled(), Some(false));
                inside(&ui, cancel);
                inside(&ui, name);
                capture(&ui, frame);
            }
        }
        let warning = safe.accessible_description().unwrap();
        assert_eq!(action.accessible_description().unwrap(), warning);
        if matches!(question, PictureDamaged | PictureNewer | PictureDelete) {
            assert!(warning.contains("Wider 3D view, saves and other games don’t change."));
        }
        let text = ElementHandle::find_by_accessible_label(&ui, &warning)
            .next()
            .unwrap();
        let list = ElementHandle::find_by_element_id(&ui, "SessionPanel::scroll")
            .next()
            .unwrap();
        let offset = || text.absolute_position().y - list.absolute_position().y;
        let height = list.size().height;
        assert!(offset() >= -1. && offset() + size <= height);
        assert!(list.absolute_position().y + height <= safe.absolute_position().y);
        assert!(safe.absolute_position().y + safe.size().height <= action.absolute_position().y);
        if question == EndUnkept {
            capture(&ui, "warning-end-pending");
        }

        ui.set_progress(ProgressView {
            ready: true,
            ..ui.get_progress()
        });
        draw(&ui);
        assert_eq!(action.accessible_enabled(), Some(true));
        if question == PictureNewer {
            let first = offset();
            wheel(&ui, &list, false, -20.);
            let partial = offset();
            assert!(partial < first && partial > first - size);
            keystroke(&ui, Key::DownArrow);
            assert!(offset() < partial && first - offset() <= height);
            keystroke(&ui, Key::UpArrow);
            assert!((offset() - first).abs() < 1.);
        }
        // The single-line answer uses the same font. Check that no
        // warning line falls between two stops, including fonts with
        // extra space between lines. Layout rounds each box up.
        let label = safe
            .query_descendants()
            .match_id("Button::label")
            .find_first()
            .unwrap();
        assert!(label.size().height > 0.);
        let lines = (text.size().height / label.size().height).round() as usize;
        assert!(lines > 0);
        let line = text.size().height / lines as f32;
        let mut stops = vec![offset()];
        let presses = (text.size().height / size).ceil() as usize + 1;
        for _ in 0..presses {
            if offset() + text.size().height <= height + 1. {
                break;
            }
            let start = offset();
            app::menu::navigate(
                &ui,
                Phase::Paused,
                Pending::None,
                vec![MenuCommand::ScrollDown],
            );
            let travel = start - offset();
            stops.push(offset());
            assert!(
                travel > 0. && travel <= height + 1.,
                "{question:?} moved {travel} in {height}"
            );
        }
        assert!(offset() + text.size().height <= height + 1.);
        for row in 0..lines {
            assert!(
                stops.iter().any(|y| {
                    let top = y + row as f32 * line;
                    top >= -1. && top + line <= height + 1.
                }),
                "{question:?} skipped line {row} of {lines}"
            );
        }
        // Reading leaves focus on the safe answer. Tab once to consent.
        keystroke(&ui, Key::Tab);
        inside(&ui, cancel);
        inside(&ui, name);
        match question {
            EndUnkept => capture(&ui, "warning-end-read"),
            Card => capture(&ui, "warning-card-read"),
            PictureDelete => capture(&ui, "warning-delete-read"),
            _ => {}
        }
        assert!(approvals.borrow().is_empty());
        keystroke(&ui, Key::Return);
        assert_eq!(approvals.take(), ["large"]);
        ui.hide().unwrap();
    }
}

#[test]
fn a_long_translation_keeps_the_card_question_readable() {
    let ui = compact();
    pseudolocale(&ui, "long").unwrap();
    ui.set_text_size(56.);
    ui.set_screen(Screen {
        paused: true,
        ..Default::default()
    });
    ui.set_progress(ProgressView {
        question: Question::Card,
        warning: CardWarning {
            port: 1,
            card: 3,
            ..Default::default()
        },
        ready: true,
        ..Default::default()
    });
    ui.show().unwrap();
    draw(&ui);
    inside(&ui, "⟦Štåý·· påüšéd··⟧");
    inside(&ui, "⟦Réšümé·· åñd· rîšk·· éråšîñg··· šåvéš··⟧");
    let list = ElementHandle::find_by_element_id(&ui, "SessionPanel::scroll")
        .next()
        .unwrap();
    assert!(list.size().height >= 56.);
    capture(&ui, "warning-long-card");
    ui.hide().unwrap();
    slint::select_bundled_translation("").unwrap();
}

#[test]
fn canceling_end_keeps_resume_in_sight_with_end_game() {
    cancel_end(24., 0, "end-canceled");
}

#[test]
fn canceling_after_reading_a_long_warning_reveals_end_game() {
    // Cancel partway through the message, without scrolling back up.
    cancel_end(42., 3, "end-read-canceled");
}

fn cancel_end(size: f32, steps: usize, frame: &str) {
    let ui = compact();
    ui.set_text_size(size);
    ui.set_screen(Screen {
        paused: true,
        can_resume: true,
        ..Default::default()
    });
    ui.set_progress(ProgressView {
        question: Question::EndUnkept,
        ready: true,
        ..Default::default()
    });
    let requests = Rc::new(RefCell::new(Vec::new()));
    let log = requests.clone();
    ui.on_request(move |intent| log.borrow_mut().push(intent));
    ui.show().unwrap();
    draw(&ui);
    if steps > 0 {
        let detail = button(&ui, "Cancel").accessible_description().unwrap();
        let text = ElementHandle::find_by_accessible_label(&ui, &detail)
            .next()
            .unwrap();
        for _ in 0..steps {
            keystroke(&ui, Key::DownArrow);
        }
        assert!(
            text.absolute_position().y < 0.,
            "did not scroll into the warning"
        );
    }
    keystroke(&ui, Key::Return);
    assert_eq!(requests.take(), [Intent::Back]);
    ui.set_progress(ProgressView {
        focus: Intent::EndGame,
        ..Default::default()
    });
    let check = || {
        within_scroll(&ui, "SessionPanel", "End game");
        within_scroll(&ui, "SessionPanel", "Resume");
    };
    ui.window().take_snapshot().unwrap();
    check();
    capture(&ui, frame);
    draw(&ui);
    check();
    assert!(requests.borrow().is_empty());
    keystroke(&ui, Key::Return);
    assert_eq!(requests.take(), [Intent::EndGame]);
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
fn the_controls_guide_opens_on_the_game_keys() {
    // The player's own bindings, not the defaults.
    const KEYS: [(&str, &str); 19] = [
        ("Stick left", "1"),
        ("Stick right", "2"),
        ("Stick down", "3"),
        ("Stick up", "4"),
        ("D-pad up", "5"),
        ("D-pad down", "6"),
        ("D-pad left", "7"),
        ("D-pad right", "8"),
        ("A", "Q"),
        ("B", "W"),
        ("L", "E"),
        ("R", "R"),
        ("Z", "T"),
        ("C up", "Y"),
        ("C down", "U"),
        ("C left", "I"),
        ("C right", "O"),
        ("Start", "P"),
        ("Half tilt", "9"),
    ];
    testing_backend();
    let ui = AppWindow::new().unwrap();
    ui.window().set_size(LogicalSize::new(1060., 690.));
    ui.set_screen(Screen {
        home: true,
        ..Default::default()
    });
    ui.set_keyboard(KeyboardView {
        showing: true,
        controls: true,
        readable: true,
        key: "1".into(),
        keys: ModelRc::new(VecModel::from(
            KEYS.iter()
                .map(|&(_, key)| key)
                .chain([
                    "Tab", "F8", "F2", "F1", "F9", "F10", "F11", "F7", "F3", "F4", "F5", "F6", "`",
                ])
                .map(slint::SharedString::from)
                .collect::<Vec<_>>(),
        )),
        ..Default::default()
    });
    ui.show().unwrap();
    draw(&ui);
    let row = |name: &str, key: &str| {
        ElementHandle::find_by_accessible_label(&ui, &format!("{name} · {key}"))
            .next()
            .unwrap_or_else(|| panic!("{name}"))
    };
    let list = || {
        ElementHandle::find_by_element_id(&ui, "ControlsPanel::scroll")
            .next()
            .unwrap()
    };
    assert!(
        ElementHandle::find_by_accessible_label(
            &ui,
            "By default, the left stick is the N64 stick and the right stick presses the C buttons. The bottom face button is A, the left face button is B, the left trigger is Z, and the bumpers are L and R. The Start button, called Menu or + on some gamepads, is Start, and the D-pad is the D-pad. Change them under Gamepads… on Home or in the pause menu.",
        )
        .next()
        .is_some()
    );
    // Every key is whole on the page before any scrolling.
    for rtl in [false, true] {
        ui.global::<Theme>().set_rtl(rtl);
        draw(&ui);
        for (name, key) in KEYS {
            let (line, list) = (row(name, key), list());
            let top = line.absolute_position().y;
            assert!(top >= list.absolute_position().y, "{name}");
            assert!(
                top + line.size().height <= list.absolute_position().y + list.size().height,
                "{name}"
            );
        }
        let (a, b) = (
            row("A", "Q").absolute_position(),
            row("B", "W").absolute_position(),
        );
        assert_eq!(a.y, b.y);
        assert_eq!(b.x < a.x, rtl);
    }
    // Large text in a narrow window gives each key the whole width.
    ui.window().set_size(LogicalSize::new(420., 900.));
    ui.set_text_size(35.);
    draw(&ui);
    let (a, b) = (row("A", "Q"), row("B", "W"));
    assert_eq!(a.absolute_position().x, b.absolute_position().x);
    assert!(a.absolute_position().y + a.size().height <= b.absolute_position().y);
    assert!(a.size().width > list().size().width / 2.);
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
    let check = |name| {
        let list = ElementHandle::find_by_element_id(&ui, "AppWindow::home")
            .next()
            .unwrap();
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
        "Settings…",
        "Diagnostics…",
    ] {
        // Check both the first frame and the settled position.
        ui.window().take_snapshot().unwrap();
        check(name);
        draw(&ui);
        check(name);
        tap_key(&ui, Key::Tab);
    }
    ui.hide().unwrap();
}

#[test]
fn home_pairs_fit_in_reading_order_and_the_first_folder_fits_large_text() {
    testing_backend();
    let ui = AppWindow::new().unwrap();
    app::brand::connect(&ui, None);
    ui.set_screen(Screen {
        home: true,
        ..Default::default()
    });
    ui.set_open_with(OpenWithView {
        state: OpenWithState::Nowhere,
        ..Default::default()
    });
    ui.set_text_size(12.);
    ui.window().set_size(LogicalSize::new(800., 600.));
    ui.show().unwrap();
    for rtl in [false, true] {
        ui.global::<Theme>().set_rtl(rtl);
        draw(&ui);
        let mut bottom = 0.;
        for (first, second) in [
            ("Open game", "Game setup…"),
            ("Games folder…", "Play with another player…"),
            ("Gamepads…", "Controls…"),
            ("Settings…", "Diagnostics…"),
            ("Open N64 files with Pinch64", "Check for updates"),
        ] {
            inside(&ui, first);
            inside(&ui, second);
            let (a, b) = (button(&ui, first), button(&ui, second));
            let (left, right) = if rtl { (&b, &a) } else { (&a, &b) };
            assert!(
                left.absolute_position().x + left.size().width < right.absolute_position().x,
                "{first}"
            );
            assert!(
                a.absolute_position().y > bottom && b.absolute_position().y > bottom,
                "{first}"
            );
            bottom = (a.absolute_position().y + a.size().height)
                .max(b.absolute_position().y + b.size().height);
        }
    }
    ui.global::<Theme>().set_rtl(false);
    ui.window().set_size(LogicalSize::new(420., 400.));
    ui.set_text_size(24.);
    draw(&ui);
    capture(&ui, "home-compact");
    let open = button(&ui, "Open game");
    assert!(
        open.absolute_position().y + open.size().height
            < button(&ui, "Game setup…").absolute_position().y
    );

    ui.set_library(LibraryView {
        showing: true,
        status: LibraryStatus::Ready,
        ..Default::default()
    });
    draw(&ui);
    capture(&ui, "folder-compact");
    for name in ["Choose folder…", "Done"] {
        inside(&ui, name);
    }
    let heading = ElementHandle::find_by_accessible_label(&ui, "Games folder")
        .next()
        .unwrap();
    assert!(heading.absolute_position().y >= 0.);
    assert!(
        heading.absolute_position().y + heading.size().height
            < button(&ui, "Choose folder…").absolute_position().y
    );
    let actions = Rc::new(RefCell::new(Vec::new()));
    let seen = actions.clone();
    ui.on_library_action(move |action, _, _| seen.borrow_mut().push(action));
    for command in [
        MenuCommand::Activate,
        MenuCommand::Next,
        MenuCommand::Activate,
    ] {
        app::menu::navigate(&ui, Phase::Home, Pending::None, vec![command]);
        draw(&ui);
    }
    assert_eq!(
        actions.take(),
        [LibraryAction::ChooseFolder, LibraryAction::Back]
    );
    ui.hide().unwrap();
}

#[test]
fn home_feedback_keeps_the_current_command_visible_without_arming_it() {
    testing_backend();
    for (width, height) in [(1060., 690.), (420., 400.)] {
        let ui = AppWindow::new().unwrap();
        ui.window().set_size(LogicalSize::new(width, height));
        ui.set_text_size(28.);
        let home = Screen {
            home: true,
            ..Default::default()
        };
        ui.set_screen(home.clone());
        let requests = Rc::new(RefCell::new(Vec::new()));
        let seen = requests.clone();
        ui.on_request(move |intent| seen.borrow_mut().push(intent));
        ui.show().unwrap();
        draw(&ui);
        within_list(&ui, "AppWindow::home", "Open game");
        // A result may arrive while a previously visible command is held.
        // The layout must not activate it when the old press is released.
        ui.window().dispatch_event(WindowEvent::KeyPressed {
            text: Key::Return.into(),
        });
        ui.set_recovery(RecoveryView {
            status: RecoveryStatus::Imported,
            ..Default::default()
        });
        // Check the first rendered frame, without waiting for animated focus.
        ui.window().take_snapshot().unwrap();
        within_list(&ui, "AppWindow::home", "Open game");
        let result =
            "Cartridge save imported. Open the game to continue. Controller Paks are separate.";
        assert_eq!(
            button(&ui, "Open game").accessible_description().unwrap(),
            result
        );
        assert!(
            ElementHandle::find_by_accessible_label(&ui, result)
                .next()
                .is_some()
        );
        ui.window().dispatch_event(WindowEvent::KeyReleased {
            text: Key::Return.into(),
        });
        assert!(requests.borrow().is_empty());
        keystroke(&ui, Key::Return);
        assert_eq!(requests.take(), [Intent::OpenGame]);
        // The release may arrive before a draw or a deferred change handler.
        ui.window().dispatch_event(WindowEvent::KeyPressed {
            text: Key::Space.into(),
        });
        ui.set_settings_warning("Check the profile settings.".into());
        ui.window().dispatch_event(WindowEvent::KeyReleased {
            text: Key::Space.into(),
        });
        assert!(
            requests.borrow().is_empty(),
            "old release before rendering new feedback"
        );
        ui.window().take_snapshot().unwrap();
        within_list(&ui, "AppWindow::home", "Open game");
        keystroke(&ui, Key::Return);
        assert_eq!(requests.take(), [Intent::OpenGame]);
        // Stay on a different command when an explanation grows above it.
        keystroke(&ui, Key::Tab);
        within_list(&ui, "AppWindow::home", "Game setup…");
        let error = ["Couldn’t read this game. Check the file and try again."; 16].join("\n");
        ui.set_screen(Screen {
            status: error.clone().into(),
            ..home.clone()
        });
        ui.window().take_snapshot().unwrap();
        within_list(&ui, "AppWindow::home", "Game setup…");
        assert!(
            button(&ui, "Open game")
                .accessible_description()
                .unwrap()
                .contains(&error)
        );
        app::menu::navigate(&ui, Phase::Home, Pending::None, vec![MenuCommand::Activate]);
        assert_eq!(requests.take(), [Intent::Setup]);
        // Deliberately scroll to the top to read the long feedback. The
        // next press must reveal the same command rather than invoke it.
        let list = ElementHandle::find_by_element_id(&ui, "AppWindow::home")
            .next()
            .unwrap();
        let row = button(&ui, "Game setup…");
        wheel(&ui, &list, false, 100_000.);
        assert!(row.absolute_position().y - list.absolute_position().y > list.size().height);
        app::menu::navigate(&ui, Phase::Home, Pending::None, vec![MenuCommand::Activate]);
        assert!(requests.borrow().is_empty());
        within_list(&ui, "AppWindow::home", "Game setup…");
        app::menu::navigate(&ui, Phase::Home, Pending::None, vec![MenuCommand::Activate]);
        assert_eq!(requests.take(), [Intent::Setup]);
        ui.hide().unwrap();
    }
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
fn a_dated_slot_and_result_keep_the_focused_action_in_sight() {
    use i_slint_backend_testing::{MotionPreference, set_motion_preference};

    let ui = compact();
    ui.set_text_size(24.);
    ui.set_screen(Screen {
        paused: true,
        ..Default::default()
    });
    let requested = Rc::new(std::cell::Cell::new(None));
    let log = requested.clone();
    ui.on_request(move |intent| log.set(Some(intent)));
    ui.show().unwrap();
    for motion in [MotionPreference::NoPreference, MotionPreference::Reduced] {
        set_motion_preference(motion);
        let mut page = ProgressView {
            showing: true,
            slot: 2,
            slots: 5,
            focus: Intent::Back,
            ..Default::default()
        };
        ui.set_progress(page.clone());
        inside(&ui, "Back to pause menu");
        draw(&ui);
        for _ in 0..2 {
            tap_key(&ui, Key::Tab);
            draw(&ui);
        }
        within_scroll(&ui, "SessionPanel", "Save state");
        tap_key(&ui, Key::Return);
        assert_eq!(requested.take(), Some(Intent::Capture));

        // A fast save can complete between two observations. Its result
        // and the wrapped date now take up space above the focused row.
        page.focus = Intent::Capture;
        page.has_state = true;
        page.saved = "2026-12-22 17:05".into();
        page.status = PointStatus::Captured;
        ui.set_progress(page.clone());
        draw(&ui);
        within_scroll(&ui, "SessionPanel", "Replace state…");
        if motion == MotionPreference::NoPreference {
            capture(&ui, "slot-saved");
        }
        tap_key(&ui, Key::Return);
        assert_eq!(requested.take(), Some(Intent::Capture));
        page.key = "42".into();
        page.question = Question::Replace;
        ui.set_progress(page.clone());
        draw(&ui);
        inside(&ui, "Cancel");
        keystroke(&ui, Key::DownArrow);
        keystroke(&ui, Key::Return);
        assert_eq!(requested.take(), Some(Intent::Back));
        page.question = Question::None;
        page.status = PointStatus::Idle;
        page.replacement_canceled = true;
        ui.set_progress(page.clone());
        draw(&ui);
        let shown = |name| {
            ElementHandle::find_by_accessible_label(&ui, name)
                .next()
                .is_some()
        };
        let canceled = "Save to slot 2 canceled.";
        assert!(shown(canceled) && !shown("State saved."));
        assert_eq!(
            button(&ui, "Replace state…")
                .accessible_description()
                .as_deref(),
            Some(canceled)
        );
        within_scroll(&ui, "SessionPanel", "Replace state…");
        if motion == MotionPreference::NoPreference {
            capture(&ui, "slot-canceled");
        }
        page.status = PointStatus::CapturedUnkept;
        page.unkept = true;
        ui.set_progress(page.clone());
        draw(&ui);
        assert!(shown(canceled));
        assert_eq!(
            button(&ui, "Back to pause menu")
                .accessible_description()
                .as_deref(),
            Some(
                "State saved until you end the game. It couldn’t be written to the profile folder."
            )
        );
        within_scroll(
            &ui,
            "SessionPanel",
            "State slot 2 of 5 · Saved 2026-12-22 17:05, only until you end the game",
        );
        within_scroll(&ui, "SessionPanel", "Replace state…");
        tap_key(&ui, Key::Return);
        assert_eq!(requested.take(), Some(Intent::Capture));
        // The slot label shortens when a deliberate retry can be written.
        // Keep its date with the result even as content above it vanishes.
        page.replacement_canceled = false;
        page.question = Question::Replace;
        ui.set_progress(page.clone());
        draw(&ui);
        page.question = Question::None;
        page.status = PointStatus::Capturing;
        ui.set_progress(page.clone());
        draw(&ui);
        page.status = PointStatus::Captured;
        page.unkept = false;
        page.saved = "2026-12-22 17:06".into();
        ui.set_progress(page);
        draw(&ui);
        within_scroll(
            &ui,
            "SessionPanel",
            "State slot 2 of 5 · Saved 2026-12-22 17:06",
        );
        within_scroll(&ui, "SessionPanel", "Replace state…");
        assert!(shown("State saved.") && !shown(canceled));
        ui.set_progress(ProgressView::default());
        draw(&ui);
    }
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
fn enlarged_keyboard_rows_scroll_once_per_tab() {
    let ui = compact();
    ui.window().set_size(LogicalSize::new(420., 600.));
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
    ui.show().unwrap();
    draw(&ui);
    // Fit one whole row with a little space to spare. The font also
    // changes how much room the instructions leave, especially on Windows.
    let list = ElementHandle::find_by_element_id(&ui, "KeyboardPanel::scroll")
        .next()
        .unwrap();
    let left = button(&ui, "Left-hand keys");
    // Neither a resting cue nor Fluent's 14px track may cover the row.
    let right = left.absolute_position().x + left.size().width;
    assert!(right <= list.absolute_position().x + list.size().width - 14.);
    let row = left.size().height;
    let outside = 600. - list.size().height;
    ui.window()
        .set_size(LogicalSize::new(420., outside + row + 16.));
    draw(&ui);
    assert!(row + 4. <= list.size().height && list.size().height < 2. * row);
    // A second scroll can push the focused row past the top.
    for label in ["Left-hand keys", "Right-hand keys", "Stick left · F"] {
        keystroke(&ui, Key::Tab);
        within_scroll(&ui, "KeyboardPanel", label);
    }
    keystroke(&ui, Key::Backtab);
    within_scroll(&ui, "KeyboardPanel", "Right-hand keys");
    keystroke(&ui, Key::Tab);
    // While listening, the user can scroll away. Cancel should reveal
    // the original mapping, even though the instructions change height.
    let mapping = button(&ui, "Stick left · F");
    let mut editing = ui.get_keyboard();
    editing.capture = 1;
    ui.set_keyboard(editing.clone());
    draw(&ui);
    wheel(&ui, &list, true, -100_000.);
    assert!(mapping.absolute_position().y + mapping.size().height <= list.absolute_position().y);
    editing.capture = 0;
    editing.status = KeyboardStatus::Canceled;
    ui.set_keyboard(editing);
    draw(&ui);
    within_scroll(&ui, "KeyboardPanel", "Stick left · F");
    ui.hide().unwrap();
}

#[test]
fn reset_shows_its_scope_before_a_key_press_or_click() {
    use i_slint_backend_testing::AccessibleLiveness;

    let ui = compact();
    ui.set_screen(Screen {
        home: true,
        ..Default::default()
    });
    ui.set_keyboard(KeyboardView {
        showing: true,
        readable: true,
        key: "keyboard".into(),
        keys: ModelRc::new(VecModel::from(vec![slint::SharedString::from("F"); 32])),
        ..Default::default()
    });
    let requests = Rc::new(RefCell::new(Vec::new()));
    let seen = requests.clone();
    ui.on_keyboard_action(move |action, _, _| seen.borrow_mut().push(action));
    ui.show().unwrap();
    draw(&ui);
    for (unreadable, label, scope, short) in [
        (
            false,
            "Reset all keys",
            "Resets game keys, speed keys and hotkeys for this profile.",
            "Game keys, speed keys, hotkeys",
        ),
        (
            true,
            "Reset game keys",
            "Resets only game keys. Can’t read speed keys or hotkeys.",
            "Game keys only",
        ),
    ] {
        let mut view = ui.get_keyboard();
        view.speed_unreadable = unreadable;
        view.status = KeyboardStatus::Ready;
        ui.set_keyboard(view);
        draw(&ui);
        let reset = button(&ui, label);
        let before = reset.absolute_position();
        let check = |title: &str| {
            draw(&ui);
            inside(&ui, label);
            inside(&ui, "Done");
            assert_eq!(reset.absolute_position(), before);
            assert_eq!(reset.accessible_description().as_deref(), Some(scope));
            let heading = ElementHandle::find_by_accessible_label(&ui, title)
                .next()
                .unwrap();
            let list = ElementHandle::find_by_element_id(&ui, "KeyboardPanel::scroll")
                .next()
                .unwrap();
            assert!(heading.absolute_position().y > 0.);
            assert!(
                heading.absolute_position().y + heading.size().height <= list.absolute_position().y
            );
        };
        let position = slint::LogicalPosition::new(before.x + 20., before.y + 12.);
        let hover = || {
            ui.window()
                .dispatch_event(WindowEvent::PointerMoved { position })
        };
        hover();
        check(scope);
        ui.window().dispatch_event(WindowEvent::PointerExited);
        keystroke(&ui, Key::Backtab);
        check(scope);
        capture(
            &ui,
            if unreadable {
                "keyboard-reset-game"
            } else {
                "keyboard-reset-all"
            },
        );
        keystroke(&ui, Key::Tab);
        draw(&ui);
        assert!(
            ElementHandle::find_by_accessible_label(&ui, scope)
                .next()
                .is_none()
        );

        // A failed first write leaves every custom mapping at stake on retry.
        let announcement = |message: &str| {
            let mut active = ElementHandle::find_by_element_type_name(&ui, "KeyboardPanel")
                .next()
                .unwrap()
                .query_descendants()
                .match_predicate(|e| e.accessible_live_region() == Some(AccessibleLiveness::Polite))
                .find_all();
            assert_eq!(active.len(), 1);
            let node = active.pop().unwrap();
            assert_eq!(node.accessible_label().as_deref(), Some(message));
            node
        };
        keystroke(&ui, Key::Backtab);
        reset.invoke_accessible_default_action();
        assert_eq!(requests.take(), [KeyboardAction::Reset]);
        let mut view = ui.get_keyboard();
        view.status = KeyboardStatus::Failed;
        ui.set_keyboard(view.clone());
        draw(&ui);
        let error = "Couldn’t save. Check the profile folder. Your keys are unchanged.";
        let first = announcement(error);
        keystroke(&ui, Key::Tab);
        hover();
        check(short);
        let failure = "Not saved · Keys unchanged";
        assert!(
            ElementHandle::find_by_accessible_label(&ui, failure)
                .next()
                .is_some()
        );
        ui.window().dispatch_event(WindowEvent::PointerExited);
        keystroke(&ui, Key::Backtab);
        check(short);
        assert_eq!(
            first.accessible_live_region(),
            Some(AccessibleLiveness::Polite)
        );
        // Retrying with the same error speaks it on a different node.
        keystroke(&ui, Key::Return);
        assert_eq!(requests.take(), [KeyboardAction::Reset]);
        check(short);
        assert_eq!(
            first.accessible_live_region(),
            Some(AccessibleLiveness::Off)
        );
        announcement(error);
        keystroke(&ui, Key::Tab);

        // A click from Done can move focus and complete the retry in one
        // frame. Report the new result once, without the cached failure.
        hover();
        draw(&ui);
        let mouse = slint::platform::PointerEventButton::Left;
        ui.window().dispatch_event(WindowEvent::PointerPressed {
            position,
            button: mouse,
        });
        ui.window().dispatch_event(WindowEvent::PointerReleased {
            position,
            button: mouse,
        });
        assert_eq!(requests.take(), [KeyboardAction::Reset]);
        let (status, message) = if unreadable {
            (
                KeyboardStatus::GameKeysReset,
                "Game keys restored. Couldn’t read speed keys or hotkeys. Check the profile folder.",
            )
        } else {
            (KeyboardStatus::Reset, "Default keys restored.")
        };
        view.status = status;
        ui.set_keyboard(view);
        check(short);
        announcement(message);
        ui.window().dispatch_event(WindowEvent::PointerExited);
        keystroke(&ui, Key::Tab);
        keystroke(&ui, Key::Return);
        assert_eq!(requests.take(), [KeyboardAction::Back]);
    }
    ui.hide().unwrap();
}

#[test]
fn enlarged_keyboard_keeps_footer_and_mapping_reachable() {
    let ui = compact();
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
    let requests = Rc::new(RefCell::new(Vec::new()));
    let seen = requests.clone();
    ui.on_keyboard_action(move |action, row, _| seen.borrow_mut().push((action, row)));
    ui.show().unwrap();
    draw(&ui);
    for (status, capture_key, name) in [
        (KeyboardStatus::Ready, 0, "keyboard-compact-ready"),
        (KeyboardStatus::LeftHand, 0, "keyboard-compact-layout"),
        (
            KeyboardStatus::RightHand,
            0,
            "keyboard-compact-right-layout",
        ),
        (KeyboardStatus::Saved, 0, "keyboard-compact-saved"),
        (KeyboardStatus::Taken, 0, "keyboard-compact-conflict"),
        (
            KeyboardStatus::Unsupported,
            0,
            "keyboard-compact-unsupported",
        ),
        (KeyboardStatus::Saving, 0, "keyboard-compact-saving"),
        (KeyboardStatus::Failed, 0, "keyboard-compact-failed"),
        (
            KeyboardStatus::SpeedFailed,
            0,
            "keyboard-compact-speed-failed",
        ),
        (
            KeyboardStatus::SpeedUnreadable,
            0,
            "keyboard-compact-speed-unreadable",
        ),
        (KeyboardStatus::Ready, 20, "keyboard-compact-capture"),
        (KeyboardStatus::Canceled, 0, "keyboard-compact-canceled"),
    ] {
        view.status = status;
        view.capture = capture_key;
        ui.set_keyboard(view.clone());
        draw(&ui);
        capture(&ui, name);
        inside(&ui, "Reset all keys");
        let exit = if capture_key > 0 { "Cancel" } else { "Done" };
        inside(&ui, exit);
        let list = ElementHandle::find_by_element_id(&ui, "KeyboardPanel::scroll")
            .next()
            .unwrap();
        assert!(
            list.absolute_position().y + list.size().height
                <= button(&ui, exit).absolute_position().y + 1.
        );
        assert_eq!(
            button(&ui, exit).accessible_enabled(),
            Some(status != KeyboardStatus::Saving)
        );
        assert_eq!(
            button(&ui, "Reset all keys").accessible_enabled(),
            Some(status != KeyboardStatus::Saving && capture_key == 0)
        );
        // Keep progress in the scroll body. A disabled Done must not
        // leave "Saving" behind in the reader's description cache.
        let feedback = button(&ui, exit).accessible_description();
        wheel(&ui, &list, true, 100_000.);
        let message = ElementHandle::find_by_element_id(&ui, "KeyboardPanel::feedback-text")
            .next()
            .unwrap();
        if status == KeyboardStatus::Saving {
            assert_eq!(
                message.accessible_label().as_deref(),
                Some("Saving keyboard settings…")
            );
            assert!(feedback.unwrap_or_default().is_empty());
        } else {
            assert_eq!(message.accessible_label().unwrap(), feedback.unwrap());
        }
        let list_top = list.absolute_position().y;
        let list_bottom = list_top + list.size().height;
        assert!(message.absolute_position().y >= list_top - 1.);
        let bottom = || message.absolute_position().y + message.size().height;
        // Do not just jump all the way past it: reveal the end of the text.
        for _ in 0..32 {
            if bottom() <= list_bottom + 1. {
                break;
            }
            if capture_key > 0 {
                keystroke(&ui, Key::PageDown);
                assert_eq!(ui.get_keyboard().capture, capture_key);
                assert_eq!(ui.get_keyboard().status, status);
            } else {
                wheel(&ui, &list, true, -24.);
            }
        }
        assert!(bottom() > list_top && bottom() <= list_bottom + 1.);
        if capture_key > 0 {
            capture(&ui, "keyboard-compact-capture-prompt-end");
            for _ in 0..8 {
                keystroke(&ui, Key::PageUp);
            }
            assert!(message.absolute_position().y >= list_top - 1.);
            assert_eq!(ui.get_keyboard().capture, capture_key);
            inside(&ui, "Cancel");
        }
        assert!(requests.borrow().is_empty());
    }
    // Reopen at Ready. One controller batch must focus and activate the
    // mapping, even with large instructions before it in the scroll body.
    ui.set_keyboard(KeyboardView::default());
    draw(&ui);
    view.status = KeyboardStatus::Ready;
    ui.set_keyboard(view.clone());
    draw(&ui);
    app::menu::navigate(
        &ui,
        Phase::Paused,
        Pending::None,
        vec![MenuCommand::Next, MenuCommand::Activate],
    );
    draw(&ui);
    assert_eq!(requests.take(), [(KeyboardAction::LeftHand, 0)]);
    within_scroll(&ui, "KeyboardPanel", "Left-hand keys");
    capture(&ui, "keyboard-compact-focused");
    // Page Up reveals the explanation. The hidden mapping cannot fire until
    // its first key press reveals it again.
    for _ in 0..4 {
        keystroke(&ui, Key::PageUp);
    }
    keystroke(&ui, Key::Space);
    assert!(requests.borrow().is_empty());
    within_scroll(&ui, "KeyboardPanel", "Left-hand keys");
    keystroke(&ui, Key::Space);
    assert_eq!(requests.take(), [(KeyboardAction::LeftHand, 0)]);
    keystroke(&ui, Key::Tab);
    within_scroll(&ui, "KeyboardPanel", "Right-hand keys");
    keystroke(&ui, Key::Tab);
    within_scroll(&ui, "KeyboardPanel", "Stick left · Space");
    keystroke(&ui, Key::Backtab);
    within_scroll(&ui, "KeyboardPanel", "Right-hand keys");
    keystroke(&ui, Key::Tab);
    keystroke(&ui, Key::Space);
    assert_eq!(requests.take(), [(KeyboardAction::Choose, 0)]);
    view.capture = 1;
    ui.set_keyboard(view.clone());
    draw(&ui);
    inside(&ui, "Cancel");
    button(&ui, "Reset all keys").invoke_accessible_default_action();
    assert!(requests.borrow().is_empty());
    keystroke(&ui, Key::Return);
    assert_eq!(requests.take(), [(KeyboardAction::Back, 0)]);
    view.capture = 0;
    view.status = KeyboardStatus::Canceled;
    ui.set_keyboard(view.clone());
    draw(&ui);
    within_scroll(&ui, "KeyboardPanel", "Stick left · Space");
    keystroke(&ui, Key::Space);
    assert_eq!(requests.take(), [(KeyboardAction::Choose, 0)]);
    view.capture = 1;
    ui.set_keyboard(view.clone());
    draw(&ui);
    keystroke(&ui, Key::Escape);
    assert_eq!(requests.take(), [(KeyboardAction::Back, 0)]);
    view.capture = 0;
    view.status = KeyboardStatus::Canceled;
    ui.set_keyboard(view.clone());
    draw(&ui);
    for (width, height) in [(800., 600.), (420., 400.)] {
        ui.window().set_size(LogicalSize::new(width, height));
        draw(&ui);
        within_scroll(&ui, "KeyboardPanel", "Stick left · Space");
        inside(&ui, "Done");
        inside(&ui, "Reset all keys");
    }
    // Walk to a genuinely long shortcut label with the actual gamepad
    // dispatch. Its complete wrapped row must fit, not just its beginning.
    for _ in 0..26 {
        app::menu::navigate(&ui, Phase::Paused, Pending::None, vec![MenuCommand::Next]);
    }
    draw(&ui);
    let long = "GameShark button · Space";
    within_scroll(&ui, "KeyboardPanel", long);
    inside(&ui, long);
    capture(&ui, "keyboard-compact-long-binding");
    app::menu::navigate(
        &ui,
        Phase::Paused,
        Pending::None,
        vec![MenuCommand::Activate],
    );
    draw(&ui);
    assert_eq!(requests.take(), [(KeyboardAction::Choose, 26)]);
    // Rewind accepts the same physical keys as fast-forward but can't toggle.
    app::menu::navigate(
        &ui,
        Phase::Paused,
        Pending::None,
        vec![MenuCommand::Next; 5],
    );
    keystroke(&ui, Key::Return);
    assert_eq!(requests.take(), [(KeyboardAction::Choose, 31)]);
    view.capture = 32;
    view.status = KeyboardStatus::Ready;
    ui.set_keyboard(view);
    draw(&ui);
    let prompt = button(&ui, "Cancel").accessible_description().unwrap();
    assert!(prompt.contains("Tab") && prompt.contains("punctuation") && prompt.contains("Rewind"));
    assert!(!prompt.contains("Shift"));
    inside(&ui, "Cancel");
    let title = ElementHandle::find_by_accessible_label(&ui, "Key for Rewind")
        .next()
        .unwrap();
    let hint = ElementHandle::find_by_accessible_label(&ui, "Scroll · PgUp/PgDn, D-pad")
        .next()
        .unwrap();
    let top = title.absolute_position().y;
    assert!(top + title.size().height <= hint.absolute_position().y + 1.);
    capture(&ui, "keyboard-compact-rewind");
    let message = ElementHandle::find_by_accessible_label(&ui, &prompt)
        .next()
        .unwrap();
    let start = message.absolute_position().y;
    for command in [MenuCommand::ScrollDown, MenuCommand::ScrollUp] {
        app::menu::navigate(&ui, Phase::Paused, Pending::None, vec![command]);
        draw(&ui);
        assert_eq!(title.absolute_position().y, top);
        let y = message.absolute_position().y;
        if command == MenuCommand::ScrollDown {
            assert!(y < start);
        } else {
            assert!((y - start).abs() < 1.);
        }
        assert_eq!(ui.get_keyboard().capture, 32);
        assert!(requests.borrow().is_empty());
    }
    app::menu::navigate(
        &ui,
        Phase::Paused,
        Pending::None,
        vec![MenuCommand::Activate],
    );
    assert_eq!(requests.take(), [(KeyboardAction::Back, 0)]);
    ui.hide().unwrap();
}

#[test]
fn a_key_conflict_stays_visible_with_its_mapping() {
    use MenuCommand::{Activate, Next};

    let ui = compact();
    ui.set_text_size(24.);
    ui.set_screen(Screen {
        paused: true,
        ..Default::default()
    });
    let mut keys = vec![slint::SharedString::from("X"); 32];
    keys[19] = "Tab".into();
    keys[20] = "F8".into();
    keys[21] = "F2".into();
    keys[31] = "`".into();
    let mut view = KeyboardView {
        showing: true,
        readable: true,
        key: "initial".into(),
        keys: ModelRc::new(VecModel::from(keys)),
        ..Default::default()
    };
    ui.set_keyboard(view.clone());
    let requests = Rc::new(RefCell::new(Vec::new()));
    let seen = requests.clone();
    ui.on_keyboard_action(move |action, row, _| seen.borrow_mut().push((action, row)));
    ui.show().unwrap();
    draw(&ui);
    let navigate = |commands| app::menu::navigate(&ui, Phase::Paused, Pending::None, commands);
    navigate(vec![Next; 22]);
    navigate(vec![Activate]);
    assert_eq!(requests.take(), [(KeyboardAction::Choose, 19)]);
    view.capture = 20;
    view.key = "capture".into();
    ui.set_keyboard(view.clone());
    draw(&ui);
    inside(&ui, "Cancel");
    view.capture = 0;
    view.status = KeyboardStatus::Taken;
    view.other_row = 22;
    view.key = "result".into();
    ui.set_keyboard(view.clone());
    let mapping = "Fast-forward · Tab";
    let reason = "Quick save uses F2. Change its key first.";
    for (w, h, size, name) in [
        (420., 400., 24., "keyboard-conflict-narrow"),
        (1060., 690., 24., "keyboard-conflict-wide"),
        (420., 400., 35., "keyboard-conflict-large"),
    ] {
        ui.set_text_size(size);
        ui.window().set_size(LogicalSize::new(w, h));
        draw(&ui);
        within_scroll(&ui, "KeyboardPanel", mapping);
        inside(&ui, "Reset all keys");
        inside(&ui, "Done");
        assert_eq!(
            button(&ui, mapping).accessible_description().as_deref(),
            Some(reason)
        );
        // The neighboring action keeps its scope, never the mapping error.
        assert_eq!(
            button(&ui, "Reset all keys")
                .accessible_description()
                .as_deref(),
            Some("Resets game keys, speed keys and hotkeys for this profile.")
        );
        let list = ElementHandle::find_by_element_id(&ui, "KeyboardPanel::scroll")
            .next()
            .unwrap();
        capture(&ui, name);
        let header = |label| {
            let text = ElementHandle::find_by_accessible_label(&ui, label)
                .next()
                .unwrap_or_else(|| panic!("hidden {label} at {w}×{h}, {size}px"));
            let y = text.absolute_position().y;
            let bottom = y + text.size().height;
            assert!(
                y > 0. && bottom > y && bottom < list.absolute_position().y,
                "missing result {label} at {w}×{h}, {size}px"
            );
            (y, bottom)
        };
        if size > 30. {
            header("F2 in use by Quick save");
        } else {
            let (_, end) = header("Keyboard · Controller 1");
            let (start, _) = header(reason);
            assert!(start > end, "result overlaps the heading at {w}×{h}");
        }
        // Reaching for Reset must leave the current mapping error readable.
        let pos = button(&ui, "Reset all keys").absolute_position();
        ui.window().dispatch_event(WindowEvent::PointerMoved {
            position: slint::LogicalPosition::new(pos.x + 20., pos.y + 12.),
        });
        draw(&ui);
        capture(&ui, &format!("{name}-reset"));
        let (_, end) = header("Game keys, speed keys, hotkeys");
        let (start, _) = header(if size > 30. {
            "F2 in use by Quick save"
        } else {
            reason
        });
        assert!(start >= end);
        within_scroll(&ui, "KeyboardPanel", mapping);
        assert_eq!(button(&ui, "Reset all keys").absolute_position(), pos);
        ui.window().dispatch_event(WindowEvent::PointerExited);
        draw(&ui);
    }
    assert!(
        button(&ui, "Done")
            .accessible_description()
            .unwrap_or_default()
            .is_empty()
    );
    // Check neighboring actions where they are exposed to accessibility.
    navigate(vec![Next]);
    draw(&ui);
    assert!(
        button(&ui, "Slow motion · F8")
            .accessible_description()
            .unwrap_or_default()
            .is_empty()
    );
    navigate(vec![MenuCommand::Previous]);
    draw(&ui);
    // Scrolling the long explanation must not change the return target.
    let list = ElementHandle::find_by_element_id(&ui, "KeyboardPanel::scroll")
        .next()
        .unwrap();
    wheel(&ui, &list, true, 100_000.);
    let detail = ElementHandle::find_by_accessible_label(&ui, reason)
        .next()
        .unwrap();
    assert!(detail.absolute_position().y >= list.absolute_position().y - 1.);
    assert!(detail.absolute_position().y < list.absolute_position().y + list.size().height);
    navigate(vec![Activate]);
    assert!(requests.borrow().is_empty());
    within_scroll(&ui, "KeyboardPanel", mapping);
    navigate(vec![Activate]);
    assert_eq!(requests.take(), [(KeyboardAction::Choose, 19)]);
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

fn announcers(ui: &AppWindow, text: &str) -> Vec<ElementHandle> {
    use i_slint_backend_testing::AccessibleLiveness;

    ElementHandle::find_by_accessible_label(ui, text)
        .filter(|e| e.accessible_live_region() == Some(AccessibleLiveness::Polite))
        .collect()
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
fn moving_down_to_a_reset_shows_what_it_does() {
    testing_backend();
    for game_start in [GameStart::Damaged, GameStart::Newer] {
        let ui = AppWindow::new().unwrap();
        ui.window().set_size(LogicalSize::new(420., 400.));
        ui.set_screen(Screen {
            paused: true,
            can_resume: true,
            launch_editable: true,
            game_start,
            game_start_editable: true,
            ..Default::default()
        });
        ui.set_progress(ProgressView {
            settings: crate::SettingsPage::Starting,
            focus: Intent::ResumeGames,
            ready: true,
            ..Default::default()
        });
        let asked = Rc::new(RefCell::new(None));
        let seen = asked.clone();
        ui.on_request(move |intent| *seen.borrow_mut() = Some(intent));
        ui.show().unwrap();
        draw(&ui);
        // From the shared choice, one row on.
        let presses = |intent: Intent| {
            keystroke(&ui, Key::Space);
            asked.take() == Some(intent)
        };
        assert!(presses(Intent::ResumeGames));
        keystroke(&ui, Key::Tab);
        draw(&ui);
        draw(&ui);
        let note = ElementHandle::find_by_element_type_name(&ui, "Text")
            .find(|note| {
                note.accessible_label()
                    .is_some_and(|text| text.contains("it opens like every game"))
            })
            .unwrap();
        let list = ElementHandle::find_by_element_id(&ui, "SessionPanel::scroll")
            .next()
            .unwrap();
        let y = note.absolute_position().y - list.absolute_position().y;
        assert!(y >= -1. && y + note.size().height <= list.size().height + 1.);
        assert!(presses(Intent::GameStart));
        ui.hide().unwrap();
    }
}

#[test]
fn read_a_paused_games_reset_and_warning_before_acting() {
    use MenuCommand::{Activate, Next, Previous, ScrollDown, ScrollUp};

    let ui = compact();
    let weak = ui.as_weak();
    ui.on_move_focus(move |forward| app::menu::move_focus(&weak.unwrap(), forward));
    let requests = Rc::new(RefCell::new(Vec::new()));
    let seen = requests.clone();
    ui.on_request(move |intent| seen.borrow_mut().push(intent));
    ui.set_screen(Screen {
        paused: true,
        can_resume: true,
        launch_editable: true,
        game_start: GameStart::Newer,
        game_start_editable: true,
        ..Default::default()
    });
    ui.set_progress(ProgressView {
        settings: crate::SettingsPage::Starting,
        focus: Intent::ResumeGames,
        ready: true,
        ..Default::default()
    });
    ui.show().unwrap();
    draw(&ui);
    let route = |command| {
        app::menu::navigate(&ui, Phase::Paused, Pending::None, vec![command]);
        draw(&ui);
    };
    route(Next);
    draw(&ui);
    let row = button(
        &ui,
        "When this game opens · Reset the setting of a newer version",
    );
    let list = ElementHandle::find_by_element_id(&ui, "SessionPanel::scroll")
        .next()
        .unwrap();
    let top = || row.absolute_position().y - list.absolute_position().y;
    let tail = || top() + row.size().height - list.size().height;
    assert!(list.size().height >= 100., "{}", list.size().height);
    assert!(top() >= -1.);
    // Even a shortened setting name needs space beside the focus border.
    capture(&ui, "starting-reset");
    let position = row.absolute_position();
    let image = ui.window().take_snapshot().unwrap();
    let x = position.x.round() as usize;
    let y = position.y.round() as usize;
    assert!(!has_ink(&image, x + 6, y + 7, 4, 90));
    // A movement can read a covered line, never confirm a reset.
    ui.window().dispatch_event(WindowEvent::KeyPressed {
        text: Key::Return.into(),
    });
    keystroke(&ui, Key::PageUp);
    ui.window().dispatch_event(WindowEvent::KeyReleased {
        text: Key::Return.into(),
    });
    assert!(top() > 5.);
    let description = row.accessible_description().unwrap();
    assert!(description.contains("A newer version"));
    let note = ElementHandle::find_by_accessible_label(&ui, &description)
        .next()
        .unwrap();
    let start = || note.absolute_position().y - list.absolute_position().y;
    for _ in 0..24 {
        if start() >= -1. {
            break;
        }
        route(ScrollUp);
    }
    assert!(start().abs() <= 1., "{}", start());
    for _ in 0..32 {
        if tail() <= 1. {
            break;
        }
        route(ScrollDown);
    }
    assert!(tail().abs() <= 1., "{}", tail());
    // Return to the start of the explanation, then reveal the button.
    keystroke(&ui, Key::PageUp);
    for _ in 0..24 {
        if start() >= -1. {
            break;
        }
        route(ScrollUp);
    }
    route(Activate);
    assert!(top() >= -1. && requests.borrow().is_empty());
    route(Next);
    route(Previous);
    route(Activate);
    assert_eq!(requests.take(), [Intent::GameStart]);
    ui.hide().unwrap();
}

#[test]
fn a_controller_can_read_settings_when_only_back_is_enabled() {
    use crate::SettingsPage;
    testing_backend();
    for (settings, first, last) in [
        (
            SettingsPage::Picture,
            "Picture settings · Couldn’t use this game’s",
            "Game resolution (changes on reopening) · Original",
        ),
        (
            SettingsPage::Speed,
            "Fast-forward limit · Unlimited",
            "Rewind · Off",
        ),
    ] {
        let ui = AppWindow::new().unwrap();
        ui.set_text_size(35.);
        ui.window().set_size(LogicalSize::new(420., 400.));
        ui.set_screen(Screen {
            paused: true,
            picture_scope: crate::PictureScope::Unreadable,
            ..Default::default()
        });
        ui.set_progress(ProgressView {
            settings,
            focus: Intent::Back,
            ready: true,
            ..Default::default()
        });
        let requests = Rc::new(RefCell::new(Vec::new()));
        let seen = requests.clone();
        ui.on_request(move |intent| seen.borrow_mut().push(intent));
        ui.show().unwrap();
        draw(&ui);
        let list = ElementHandle::find_by_element_id(&ui, "SessionPanel::scroll")
            .next()
            .unwrap();
        let route = |command| {
            app::menu::navigate(&ui, Phase::Paused, Pending::None, vec![command]);
            draw(&ui);
        };
        for (label, down) in [(last, true), (first, false)] {
            let reached = || {
                ElementHandle::find_by_accessible_label(&ui, label).any(|row| {
                    assert_eq!(row.accessible_enabled(), Some(false));
                    let y = row.absolute_position().y - list.absolute_position().y;
                    if down {
                        y + row.size().height <= list.size().height + 1.
                    } else {
                        y >= -1.
                    }
                })
            };
            assert!(!reached());
            for _ in 0..48 {
                route(if down {
                    MenuCommand::ScrollDown
                } else {
                    MenuCommand::ScrollUp
                });
                if reached() {
                    break;
                }
            }
            assert!(reached(), "could not read {label}");
        }
        route(MenuCommand::Activate);
        assert_eq!(requests.take(), [Intent::Back]);
        ui.hide().unwrap();
    }
}

#[test]
fn read_the_skipped_defaults_around_like_every_game() {
    let ui = compact();
    let weak = ui.as_weak();
    ui.on_move_focus(move |forward| app::menu::move_focus(&weak.unwrap(), forward));
    ui.set_screen(Screen {
        paused: true,
        speed_editable: true,
        launch_editable: false,
        game_start: GameStart::LikeOthers,
        game_start_editable: true,
        ..Default::default()
    });
    ui.set_progress(ProgressView {
        settings: crate::SettingsPage::Starting,
        focus: Intent::Background,
        ready: true,
        ..Default::default()
    });
    ui.show().unwrap();
    draw(&ui);
    let list = ElementHandle::find_by_element_id(&ui, "SessionPanel::scroll")
        .next()
        .unwrap();
    let route = |command| {
        app::menu::navigate(&ui, Phase::Paused, Pending::None, vec![command]);
        draw(&ui);
    };
    let read = |label: &str| {
        let mut covered = 0.;
        for _ in 0..16 {
            if let Some(row) = ElementHandle::find_by_accessible_label(&ui, label).next() {
                assert_eq!(row.accessible_enabled(), Some(false));
                let y = row.absolute_position().y - list.absolute_position().y;
                assert!(y + covered >= -1., "skipped part of {label}");
                covered = list.size().height - y;
                if covered + 1. >= row.size().height {
                    return;
                }
            }
            route(MenuCommand::ScrollDown);
        }
        panic!("could not reach the end of {label}");
    };
    read("When a game opens · Start from the beginning");
    route(MenuCommand::Next);
    draw(&ui);
    button(&ui, "When this game opens · Like every game");
    read("When Pinch64 starts · Show Home");
    ui.hide().unwrap();
}

#[test]
fn read_past_a_disabled_launch_choice_in_either_direction() {
    testing_backend();
    for shared in [true, false] {
        let ui = AppWindow::new().unwrap();
        ui.set_text_size(35.);
        ui.window().set_size(LogicalSize::new(420., 400.));
        ui.set_screen(Screen {
            paused: true,
            speed_editable: true,
            launch_editable: shared,
            game_start: GameStart::Unreadable,
            ..Default::default()
        });
        ui.set_progress(ProgressView {
            settings: crate::SettingsPage::Starting,
            focus: if shared {
                Intent::ResumeGames
            } else {
                Intent::Background
            },
            ready: true,
            ..Default::default()
        });
        let weak = ui.as_weak();
        ui.on_move_focus(move |forward| app::menu::move_focus(&weak.unwrap(), forward));
        let asked = Rc::new(RefCell::new(Vec::new()));
        let seen = asked.clone();
        ui.on_request(move |intent| seen.borrow_mut().push(intent));
        ui.show().unwrap();
        draw(&ui);
        let first = button(
            &ui,
            if shared {
                "When a game opens · Start from the beginning"
            } else {
                "In another window · Pause"
            },
        );
        let list = ElementHandle::find_by_element_id(&ui, "SessionPanel::scroll")
            .next()
            .unwrap();
        let y = || first.absolute_position().y;
        let top = || list.absolute_position().y;
        // A clipped element is absent from Slint's search until it enters the view.
        let label = "When this game opens · Couldn’t use its setting";
        let end_visible = || {
            ElementHandle::find_by_accessible_label(&ui, label).any(|row| {
                row.absolute_position().y + row.size().height <= top() + list.size().height + 1.
            })
        };
        let start_visible = || {
            ElementHandle::find_by_element_type_name(&ui, "Text").any(|note| {
                note.accessible_label()
                    .is_some_and(|why| why.contains("couldn’t open this game’s own setting"))
                    && note.absolute_position().y >= top() - 1.
            })
        };
        let route = |command| {
            app::menu::navigate(&ui, Phase::Paused, Pending::None, vec![command]);
            draw(&ui);
        };
        for down in [true, false] {
            if !down {
                // Move directly to the next usable action. The disabled
                // row and its explanation should be reachable from there too.
                route(MenuCommand::Next);
                draw(&ui);
            }
            for _ in 0..32 {
                let was = y();
                route(if down {
                    MenuCommand::ScrollDown
                } else {
                    MenuCommand::ScrollUp
                });
                let step = (y() - was) * if down { -1. } else { 1. };
                assert!(step > 0. && step <= list.size().height / 2. + 1., "{step}");
                if down && end_visible() {
                    break;
                }
                if !down && start_visible() {
                    break;
                }
            }
            if down {
                assert!(end_visible());
                let row = button(&ui, label);
                assert_eq!(row.accessible_enabled(), Some(false));
                assert!(
                    row.accessible_description()
                        .unwrap()
                        .contains("couldn’t open")
                );
            } else {
                assert!(start_visible());
            }
        }
        assert!(asked.borrow().is_empty());
        ui.hide().unwrap();
    }
}

#[test]
fn moving_down_to_softer_flashing_shows_its_limits() {
    testing_backend();
    for (width, height) in [(420., 400.), (640., 480.)] {
        for soften_flashing in [false, true] {
            let ui = AppWindow::new().unwrap();
            ui.window().set_size(LogicalSize::new(width, height));
            ui.set_screen(Screen {
                paused: true,
                can_resume: true,
                display_editable: true,
                soften_flashing,
                picture_scope: crate::PictureScope::EveryGame,
                ..Default::default()
            });
            ui.set_progress(ProgressView {
                settings: crate::SettingsPage::Picture,
                focus: Intent::PictureSize,
                ready: true,
                ..Default::default()
            });
            let asked = Rc::new(RefCell::new(None));
            let seen = asked.clone();
            ui.on_request(move |intent| *seen.borrow_mut() = Some(intent));
            ui.show().unwrap();
            draw(&ui);
            // From Picture size, move past Crop, Scaling and Television lines.
            for _ in 0..4 {
                keystroke(&ui, Key::Tab);
                draw(&ui);
                draw(&ui);
            }
            let label = if soften_flashing {
                "Soften flashing · On"
            } else {
                "Soften flashing · Off"
            };
            let row = button(&ui, label);
            let why = row.accessible_description().unwrap();
            let note = ElementHandle::find_by_accessible_label(&ui, &why)
                .next()
                .unwrap();
            let list = ElementHandle::find_by_element_id(&ui, "SessionPanel::scroll")
                .next()
                .unwrap();
            for element in [note, row] {
                let y = element.absolute_position().y - list.absolute_position().y;
                assert!(y >= -1. && y + element.size().height <= list.size().height + 1.);
            }
            keystroke(&ui, Key::Space);
            assert_eq!(asked.take(), Some(Intent::PictureFlashing));
            ui.hide().unwrap();
        }
    }
}

#[test]
fn read_both_ways_through_the_flashing_warning() {
    let ui = compact();
    let weak = ui.as_weak();
    ui.on_move_focus(move |forward| app::menu::move_focus(&weak.unwrap(), forward));
    ui.set_screen(Screen {
        paused: true,
        can_resume: true,
        display_editable: true,
        picture_scope: crate::PictureScope::EveryGame,
        ..Default::default()
    });
    ui.set_progress(ProgressView {
        settings: crate::SettingsPage::Picture,
        focus: Intent::PictureSize,
        ready: true,
        ..Default::default()
    });
    let asked = Rc::new(RefCell::new(Vec::new()));
    let seen = asked.clone();
    ui.on_request(move |intent| seen.borrow_mut().push(intent));
    ui.show().unwrap();
    draw(&ui);
    // Tab still moves directly from Television lines to Soften flashing.
    for _ in 0..4 {
        keystroke(&ui, Key::Tab);
        draw(&ui);
    }
    let row = button(&ui, "Soften flashing · Off");
    let warning = row.accessible_description().unwrap();
    let list = ElementHandle::find_by_element_id(&ui, "SessionPanel::scroll")
        .next()
        .unwrap();
    let height = list.size().height;
    // Read towards Television lines, then back down. A clipped note
    // disappears from Slint's search. Check every slice for gaps.
    for (key, destination) in [
        (Key::UpArrow, "Television lines · Off"),
        (Key::DownArrow, "Soften flashing · Off"),
    ] {
        let mut covered = 0.;
        for _ in 0..24 {
            if let Some(note) = ElementHandle::find_by_accessible_label(&ui, &warning).next() {
                let y = note.absolute_position().y - list.absolute_position().y;
                let size = note.size().height;
                let offset = if key == Key::UpArrow {
                    height - y - size
                } else {
                    y
                };
                assert!(offset + covered >= -1., "skipped part of the warning");
                covered = height - offset;
                if covered + 1. >= size {
                    break;
                }
            }
            keystroke(&ui, key);
        }
        let note = ElementHandle::find_by_accessible_label(&ui, &warning)
            .next()
            .unwrap();
        assert!(covered + 1. >= note.size().height);
        keystroke(&ui, key);
        draw(&ui);
        button(&ui, destination);
    }
    assert!(asked.borrow().is_empty());
    keystroke(&ui, Key::Space);
    assert_eq!(asked.take(), [Intent::PictureFlashing]);
    ui.hide().unwrap();
}

#[test]
fn larger_text_can_read_the_flashing_warning_and_act() {
    testing_backend();
    for text_size in [35., 56.] {
        let ui = AppWindow::new().unwrap();
        ui.set_text_size(text_size);
        ui.window().set_size(LogicalSize::new(420., 400.));
        ui.set_screen(Screen {
            paused: true,
            can_resume: true,
            display_editable: true,
            picture_scope: crate::PictureScope::EveryGame,
            ..Default::default()
        });
        ui.set_progress(ProgressView {
            settings: crate::SettingsPage::Picture,
            focus: Intent::PictureSize,
            ready: true,
            ..Default::default()
        });
        let asked = Rc::new(RefCell::new(Vec::new()));
        let seen = asked.clone();
        ui.on_request(move |intent| seen.borrow_mut().push(intent));
        ui.show().unwrap();
        draw(&ui);
        for _ in 0..4 {
            keystroke(&ui, Key::Tab);
            draw(&ui);
            draw(&ui);
        }
        let row = button(&ui, "Soften flashing · Off");
        let why = row.accessible_description().unwrap();
        let list = ElementHandle::find_by_element_id(&ui, "SessionPanel::scroll")
            .next()
            .unwrap();
        // At very large text sizes the note can be taller than the list.
        // Its first and last lines must each be reachable without changing
        // the setting. The wheel keeps the actual button's keyboard focus.
        let height = list.size().height;
        assert!(height > 0.);
        let (mut start, mut end) = (false, false);
        for _ in 0..80 {
            // Slint's search excludes completely clipped elements.
            if let Some(note) = ElementHandle::find_by_accessible_label(&ui, &why).next() {
                let y = note.absolute_position().y - list.absolute_position().y;
                start |= y >= -1. && y < height;
                end |= y + note.size().height > 0. && y + note.size().height <= height + 1.;
            }
            if start && end {
                break;
            }
            wheel(&ui, &list, false, height / 3.);
        }
        assert!(start && end, "warning cannot be scrolled at {text_size}px");
        assert!(asked.borrow().is_empty());
        keystroke(&ui, Key::Space);
        draw(&ui);
        // A first press on a scrolled-off button only brings it into view.
        if asked.borrow().is_empty() {
            keystroke(&ui, Key::Space);
        }
        assert_eq!(asked.take(), [Intent::PictureFlashing]);
        ui.hide().unwrap();
    }
}

#[test]
fn the_wider_view_names_its_scope_before_the_explanation_is_visible() {
    testing_backend();
    for (width, height, text) in [(420., 400., 28.), (1060., 690., 14.)] {
        let ui = AppWindow::new().unwrap();
        ui.window().set_size(LogicalSize::new(width, height));
        ui.set_text_size(text);
        ui.set_screen(Screen {
            paused: true,
            can_resume: true,
            display_editable: true,
            picture_scope: crate::PictureScope::OwnKept,
            wider_view_editable: true,
            wider_view: crate::WiderView::Off,
            ..Default::default()
        });
        ui.set_progress(ProgressView {
            settings: crate::SettingsPage::Picture,
            focus: Intent::PictureScope,
            ready: true,
            ..Default::default()
        });
        let requests = Rc::new(RefCell::new(Vec::new()));
        let seen = requests.clone();
        ui.on_request(move |intent| seen.borrow_mut().push(intent));
        ui.show().unwrap();
        draw(&ui);
        draw(&ui);
        // Pass Delete and the six settings shared between scopes.
        for _ in 0..8 {
            keystroke(&ui, Key::Tab);
            draw(&ui);
        }
        draw(&ui);
        let label = "Wider 3D view for this game · Off";
        within_scroll(&ui, "SessionPanel", label);
        if width == 420. {
            capture(&ui, "picture-wider-scope");
        } else {
            // The explanation of stretching fits with the action here.
            let row = button(&ui, label);
            let why = row.accessible_description().unwrap();
            assert!(why.contains("look stretched"));
            let note = ElementHandle::find_by_accessible_label(&ui, &why)
                .next()
                .expect("visible before activating");
            let list = ElementHandle::find_by_element_id(&ui, "SessionPanel::scroll")
                .next()
                .unwrap();
            assert!(note.absolute_position().y >= row.absolute_position().y + row.size().height);
            assert!(
                note.absolute_position().y + note.size().height
                    <= list.absolute_position().y + list.size().height + 1.
            );
            capture(&ui, "picture-wider-caution");
        }
        keystroke(&ui, Key::Return);
        assert_eq!(requests.take(), [Intent::PictureWider]);
        ui.set_screen(Screen {
            wider_view: crate::WiderView::On,
            ..ui.get_screen()
        });
        draw(&ui);
        keystroke(&ui, Key::Tab);
        draw(&ui);
        draw(&ui);
        let label = "Keep scores and menus in shape for this game · Off";
        within_scroll(&ui, "SessionPanel", label);
        assert!(
            button(&ui, label)
                .accessible_description()
                .unwrap()
                .contains("Some games look worse")
        );
        keystroke(&ui, Key::Return);
        assert_eq!(requests.take(), [Intent::PictureFlat]);
        ui.set_screen(Screen {
            flat_shape: true,
            ..ui.get_screen()
        });
        draw(&ui);
        let on = button(&ui, "Keep scores and menus in shape for this game · On");
        on.invoke_accessible_default_action();
        assert_eq!(requests.take(), [Intent::PictureFlat]);
        ui.hide().unwrap();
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
        launch_editable: true,
        game_start_editable: true,
        wider_view_editable: true,
        wider_view: crate::WiderView::On,
        picture_scope: crate::PictureScope::ThisGame,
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
                Intent::PictureDelete,
                Intent::PictureSize,
                Intent::PictureCrop,
                Intent::PictureScaling,
                Intent::PictureLines,
                Intent::PictureFlashing,
                Intent::PictureResolution,
                Intent::PictureWider,
                Intent::PictureFlat,
            ],
        ),
        (
            Page::Starting,
            &[
                Intent::Background,
                Intent::ResumeGames,
                Intent::GameStart,
                Intent::ReopenLast,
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
        let opener = match page {
            Page::Speed => Intent::Speed,
            Page::Starting => Intent::Starting,
            _ => Intent::Picture,
        };
        show(Page::None, opener);
        keystroke(&ui, Key::Space);
        assert_eq!(requests.take(), [opener]);
    }
    let paused = Screen {
        picture_scope: crate::PictureScope::EveryGame,
        wider_view: crate::WiderView::Off,
        ..paused
    };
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
                "Couldn’t use this game’s",
            ],
        ),
        (
            (false, Lines::Off, false, 0, Size::Fit, Scope::OwnKept),
            ["Off", "Off", "Smooth", "Off", "Fit", "Every game"],
        ),
        (
            (false, Lines::Off, false, 0, Size::Fit, Scope::Damaged),
            ["Off", "Off", "Smooth", "Off", "Fit", "Repair this game’s…"],
        ),
        (
            (false, Lines::Off, false, 0, Size::Fit, Scope::Newer),
            ["Off", "Off", "Smooth", "Off", "Fit", "Repair this game’s…"],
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
        let list = ElementHandle::find_by_element_id(&ui, "SessionPanel::scroll")
            .next()
            .unwrap();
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
            // Accessibility queries omit scrolled-off rows. The longer
            // warning can put the last picture choices below the viewport.
            let direction = if row == "Soften flashing" {
                -100_000.
            } else {
                100_000.
            };
            wheel(&ui, &list, false, direction);
            let mut row = ElementHandle::find_by_accessible_label(&ui, &label).next();
            if row.is_none() {
                wheel(&ui, &list, false, -direction);
                row = ElementHandle::find_by_accessible_label(&ui, &label).next();
            }
            let row = row.unwrap_or_else(|| panic!("no {label}"));
            let usable = !label.contains("Couldn’t");
            assert_eq!(row.accessible_enabled(), Some(usable), "{label}");
            // The row explains itself to a screen reader too.
            let why = row.accessible_description().unwrap_or_default();
            let expected = match picture_scope {
                Scope::OwnKept => "Your choices for this game are saved",
                Scope::Damaged => "are damaged",
                Scope::Newer => "A newer version",
                Scope::Unreadable => "couldn’t open",
                _ => "",
            };
            if label.starts_with("Soften flashing") {
                assert_eq!(
                    why,
                    "The first flashes, small flashes and alternating patterns can remain. If flashing can harm you, relying on this option is unsafe."
                );
                assert!(
                    ElementHandle::find_by_accessible_label(&ui, &why)
                        .next()
                        .is_some()
                );
            }
            if label.starts_with("Picture settings") {
                assert!(why.contains(expected) && why.is_empty() == expected.is_empty());
                if matches!(
                    picture_scope,
                    Scope::Damaged | Scope::Newer | Scope::Unreadable
                ) {
                    assert!(why.contains("settings for every game apply here and are read-only"));
                }
                if !why.is_empty() {
                    let text = ElementHandle::find_by_accessible_label(&ui, &why).next();
                    assert!(text.is_some(), "{why}");
                }
            }
        }
    }
    // Only a game with its own has something to delete. A canceled question
    // returns the focus to the row.
    for (picture_scope, offered) in [
        (Scope::ThisGame, true),
        (Scope::EveryGame, false),
        (Scope::OwnKept, true),
        (Scope::Damaged, false),
        (Scope::Unreadable, false),
    ] {
        ui.set_screen(Screen {
            picture_scope,
            ..paused.clone()
        });
        show(Page::None, Intent::Picture);
        show(Page::Picture, Intent::PictureDelete);
        let row = ElementHandle::find_by_accessible_label(
            &ui,
            "Delete this game’s own picture settings…",
        )
        .next();
        assert_eq!(row.is_some(), offered);
        if let Some(row) = row {
            let list = ElementHandle::find_by_element_id(&ui, "SessionPanel::scroll")
                .next()
                .unwrap();
            let y = row.absolute_position().y - list.absolute_position().y;
            assert!(y >= -1. && y + row.size().height <= list.size().height + 1.);
            keystroke(&ui, Key::Space);
            assert_eq!(requests.take(), [Intent::PictureDelete]);
        }
    }
    use crate::GameResolution as Resolution;
    for (resolution, value) in [
        (Resolution::Original, "Original"),
        (Resolution::Double, "Double"),
        (Resolution::OriginalNext, "Original when reopened"),
        (Resolution::DoubleNext, "Double when reopened"),
        (Resolution::DoubleRefused, "Double couldn’t start"),
    ] {
        ui.set_screen(Screen {
            resolution,
            ..paused.clone()
        });
        draw(&ui);
        let label = if value.ends_with("when reopened") {
            format!("Game resolution · {value}")
        } else {
            format!("Game resolution (changes on reopening) · {value}")
        };
        let row = ElementHandle::find_by_accessible_label(&ui, &label).next();
        let row = row.unwrap_or_else(|| panic!("no {label}"));
        assert_eq!(row.accessible_enabled(), Some(true), "{label}");
        assert!(
            row.accessible_description()
                .unwrap()
                .contains("faster graphics card")
        );
        // Saving temporarily disables the row. A changed description
        // here would announce the explanation again before the result.
        let before = row.accessible_description();
        ui.set_screen(Screen {
            waiting: true,
            display_editable: false,
            ..ui.get_screen()
        });
        draw(&ui);
        assert_eq!(row.accessible_label().as_deref(), Some(label.as_str()));
        assert_eq!(row.accessible_description(), before);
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
    show(Page::Starting, Intent::Background);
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
    // What a game does when it opens can change if its file can be read.
    for (resumes, reopens, launch_editable, intent, label) in [
        (
            false,
            true,
            true,
            Intent::ResumeGames,
            "When a game opens · Start from the beginning",
        ),
        (
            true,
            false,
            true,
            Intent::ResumeGames,
            "When a game opens · Continue where you left off",
        ),
        (
            false,
            false,
            false,
            Intent::ResumeGames,
            "When a game opens · Start from the beginning",
        ),
        (
            true,
            false,
            true,
            Intent::ReopenLast,
            "When Pinch64 starts · Show Home",
        ),
        (
            false,
            true,
            true,
            Intent::ReopenLast,
            "When Pinch64 starts · Continue in your last game",
        ),
        (
            false,
            false,
            false,
            Intent::ReopenLast,
            "When Pinch64 starts · Show Home",
        ),
    ] {
        ui.set_screen(Screen {
            resumes,
            reopens,
            launch_editable,
            ..paused.clone()
        });
        draw(&ui);
        let row = ElementHandle::find_by_accessible_label(&ui, label).next();
        let row = row.unwrap();
        assert_eq!(row.accessible_enabled(), Some(launch_editable));
        row.invoke_accessible_default_action();
        assert_eq!(requests.take(), [intent][..usize::from(launch_editable)]);
    }
    // The open game has its own choice, or a way back to the shared one.
    for (game_start, editable, label) in [
        (GameStart::LikeOthers, true, "Like every game"),
        (GameStart::LeftOff, true, "Continue where you left off"),
        (GameStart::Beginning, true, "Start from the beginning"),
        (GameStart::Damaged, true, "Reset its damaged setting"),
        (
            GameStart::Newer,
            true,
            "Reset the setting of a newer version",
        ),
        (GameStart::Unreadable, false, "Couldn’t use its setting"),
    ] {
        ui.set_screen(Screen {
            game_start,
            game_start_editable: editable,
            ..paused.clone()
        });
        draw(&ui);
        let label = format!("When this game opens · {label}");
        let row = ElementHandle::find_by_accessible_label(&ui, &label).next();
        let row = row.unwrap();
        assert_eq!(row.accessible_enabled(), Some(editable));
        let told = row.accessible_description().unwrap_or_default();
        // What is wrong also stands on the page.
        let cause = match game_start {
            GameStart::Damaged => "is damaged",
            GameStart::Newer => "A newer version",
            GameStart::Unreadable => "couldn’t open",
            _ => "",
        };
        assert!(told.contains(cause), "{told}");
        assert_eq!(told.is_empty(), cause.is_empty());
        if !told.is_empty() {
            let mut note = ElementHandle::find_by_accessible_label(&ui, &told);
            assert!(note.next().is_some(), "{told}");
        }
        row.invoke_accessible_default_action();
        assert_eq!(
            requests.take(),
            [Intent::GameStart][..usize::from(editable)]
        );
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
    // The wider view is a choice for the open game, whatever the others are.
    use crate::WiderView;
    for (wider_view, editable, value, cause) in [
        (WiderView::Off, true, "Off", "look stretched"),
        (WiderView::On, true, "On", "look stretched"),
        (
            WiderView::Damaged,
            true,
            "Reset its damaged setting",
            "is damaged",
        ),
        (
            WiderView::Newer,
            true,
            "Reset the setting of a newer version",
            "A newer version",
        ),
        (
            WiderView::Unreadable,
            false,
            "Couldn’t use its setting",
            "couldn’t open",
        ),
    ] {
        ui.set_screen(paused.clone());
        show(Page::None, Intent::Picture);
        show(Page::Picture, Intent::PictureWider);
        // The page opens with the row in view: a press on a hidden row would
        // only scroll to it.
        keystroke(&ui, Key::Space);
        assert_eq!(requests.take(), [Intent::PictureWider]);
        ui.set_screen(Screen {
            wider_view,
            wider_view_editable: editable,
            display_editable: false,
            ..paused.clone()
        });
        draw(&ui);
        if wider_view != WiderView::On {
            assert!(
                ElementHandle::find_by_accessible_label(
                    &ui,
                    "Keep scores and menus in shape for this game · Off"
                )
                .next()
                .is_none()
            );
        }
        let label = format!("Wider 3D view for this game · {value}");
        let row = button(&ui, &label);
        assert_eq!(row.accessible_enabled(), Some(editable));
        let told = row.accessible_description().unwrap();
        assert!(told.contains(cause), "{told}");
        row.invoke_accessible_default_action();
        assert_eq!(
            requests.take(),
            [Intent::PictureWider][..usize::from(editable)]
        );
    }
    ui.set_screen(paused.clone());
    show(Page::None, Intent::Picture);
    show(Page::Picture, Intent::PictureScope);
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
fn the_other_games_say_how_they_would_open() {
    use crate::{RecentGame, RecentPicture, SettingsPage, SwitchGame};
    testing_backend();
    let ui = AppWindow::new().unwrap();
    let game = |row, label: &str, found, continues| SwitchGame {
        row,
        first: row == 1,
        game: RecentGame {
            label: label.into(),
            found,
            continues,
            ..Default::default()
        },
    };
    ui.set_switch_games(ModelRc::new(VecModel::from(vec![
        game(1, "Alpha.z64", true, true),
        game(2, "Beta.z64", true, false),
        game(4, "Gone.z64", false, false),
    ])));
    let chosen = Rc::new(RefCell::new(Vec::new()));
    let seen = chosen.clone();
    ui.on_switch_game(move |row, continues| seen.borrow_mut().push((row, continues)));
    let looked = Rc::new(RefCell::new(Vec::new()));
    let seen = looked.clone();
    ui.on_look_at_recent(move |row| seen.borrow_mut().push(row));
    let find = |label: &str| ElementHandle::find_by_accessible_label(&ui, label).next();
    let show = |settings, can_switch, keeps_place| {
        ui.set_screen(Screen {
            paused: true,
            can_resume: true,
            can_switch,
            keeps_place,
            ..Default::default()
        });
        ui.set_progress(ProgressView {
            settings,
            focus: Intent::SwitchGames,
            ready: true,
            ..Default::default()
        });
        draw(&ui);
        draw(&ui);
    };
    ui.show().unwrap();
    for (width, height) in [(1060., 690.), (420., 400.)] {
        ui.window().set_size(LogicalSize::new(width, height));
        show(SettingsPage::None, false, false);
        assert!(find("Switch games…").is_none());
        show(SettingsPage::None, true, false);
        assert!(find("Switch games…").is_some());

        show(SettingsPage::Switch, true, true);
        // The first one has the focus.
        looked.take();
        keystroke(&ui, Key::Space);
        keystroke(&ui, Key::Tab);
        assert_eq!(looked.take(), [2]);
        keystroke(&ui, Key::Space);
        assert_eq!(chosen.take(), [(1, true), (2, false)]);
        for (label, usable) in [
            ("Alpha.z64 · Continue", true),
            ("Beta.z64 · From its beginning", true),
            ("Gone.z64 (not found)", false),
        ] {
            let row = find(label).unwrap_or_else(|| panic!("no {label}"));
            assert_eq!(row.accessible_enabled(), Some(usable), "{label}");
        }
        show(SettingsPage::None, true, true);
    }
    // A look for the files changes a row, and the focus stays on the other.
    show(SettingsPage::Switch, true, true);
    keystroke(&ui, Key::Tab);
    let rows = ui.get_switch_games();
    for found in [false, true] {
        let mut first = rows.row_data(0).unwrap();
        (first.game.found, first.first) = (found, found);
        rows.set_row_data(0, first);
        draw(&ui);
    }
    chosen.take();
    keystroke(&ui, Key::Space);
    assert_eq!(chosen.take(), [(2, false)]);
    show(SettingsPage::None, true, true);
    // A game that isn't there doesn't take the focus.
    for (row, first) in [(0, false), (1, true)] {
        let mut other = rows.row_data(row).unwrap();
        (other.game.found, other.first) = (first, first);
        rows.set_row_data(row, other);
    }
    show(SettingsPage::Switch, true, true);
    keystroke(&ui, Key::Space);
    assert_eq!(chosen.take(), [(2, false)]);
    show(SettingsPage::None, true, true);
    // Back takes the focus from a game that goes missing, each time.
    let backs = Rc::new(RefCell::new(0));
    let seen = backs.clone();
    ui.on_request(move |intent| *seen.borrow_mut() += i32::from(intent == Intent::Back));
    for times in 1..=2 {
        let mut other = rows.row_data(1).unwrap();
        (other.game.found, other.first) = (true, true);
        rows.set_row_data(1, other.clone());
        show(SettingsPage::Switch, true, true);
        (other.game.found, other.first) = (false, false);
        rows.set_row_data(1, other);
        draw(&ui);
        draw(&ui);
        keystroke(&ui, Key::Space);
        assert!(chosen.take().is_empty());
        assert_eq!(*backs.borrow(), times);
        show(SettingsPage::None, true, true);
    }
    // The page says what becomes of the open game, and whose picture it is.
    ui.window().set_size(LogicalSize::new(1060., 690.));
    ui.set_recent_picture(RecentPicture {
        game: "Alpha.z64".into(),
        picture: slint::Image::from_rgba8(slint::SharedPixelBuffer::new(4, 3)),
        left_off: true,
        ..Default::default()
    });
    for (keeps, text) in [
        (true, "This game ends first. You can continue it later."),
        (
            false,
            "This game ends first, and Pinch64 doesn’t keep this point of it. Its saves are kept.",
        ),
    ] {
        show(SettingsPage::Switch, true, keeps);
        assert!(find(text).is_some(), "{keeps}");
        assert!(find("Picture of Alpha.z64").is_some());
    }
}

#[test]
fn the_page_shows_the_picture_of_the_current_state() {
    let ui = compact();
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
    let named = |label: &str| ElementHandle::find_by_accessible_label(&ui, label).next();
    let list = || {
        let list = ElementHandle::find_by_element_id(&ui, "SessionPanel::scroll");
        let list = list.into_iter().next().unwrap();
        (list.absolute_position().y, list.size().height)
    };
    let show = |has_state, question, image| {
        ui.set_state_picture(image);
        ui.set_progress(ProgressView {
            has_state,
            saved: if has_state {
                "2026-12-22 17:05".into()
            } else {
                Default::default()
            },
            question,
            key: "1".into(),
            ..page.clone()
        });
        draw(&ui);
        draw(&ui);
    };
    ui.show().unwrap();
    // The desktop's own text size and some that a person can choose.
    for text in [0., 20., 35., 56.] {
        ui.set_text_size(text);
        // Too small for the picture, but not for the rest of the panel.
        ui.window().set_size(LogicalSize::new(1060., 550.));
        let label = "Picture of the state in slot 2";
        let pages = [
            (
                false,
                Question::None,
                slint::Image::default(),
                Some("Empty"),
            ),
            (
                true,
                Question::None,
                slint::Image::default(),
                Some("No picture"),
            ),
            (true, Question::None, picture(), Some(label)),
            (true, Question::Replace, picture(), Some(label)),
            (true, Question::Restart, picture(), None),
        ];
        let without = pages.clone().map(|(has_state, question, image, shown)| {
            show(has_state, question, image);
            assert!(shown.is_none_or(|shown| named(shown).is_none()));
            list().1
        });
        // The picture is above the list and takes nothing from it.
        for size in [(1060., 690.), (700., 620.)] {
            ui.window().set_size(LogicalSize::new(size.0, size.1));
            for (page, before) in pages.iter().zip(without) {
                let (has_state, question, image, shown) = page.clone();
                show(has_state, question, image);
                let (top, height) = list();
                assert!(height >= before, "{height} {before} {text}");
                let Some(shown) = shown else {
                    assert!(named(label).is_none());
                    continue;
                };
                let shown = named(shown).unwrap_or_else(|| panic!("missing {shown}"));
                assert!(shown.absolute_position().y + shown.size().height <= top);
                inside(
                    &ui,
                    match question {
                        Question::None => "Back to pause menu",
                        _ => "Cancel",
                    },
                );
            }
        }
    }
    // At 200% the first width with a preview can wrap both headings.
    // One more pixel of window width mustn't cost a line of list space.
    ui.set_text_size(24.);
    for (question, title) in [
        (Question::None, "Game progress"),
        (Question::Replace, "Replace state?"),
    ] {
        ui.window().set_size(LogicalSize::new(471., 690.));
        show(true, question, picture());
        let label = "Picture of the state in slot 2";
        assert!(named(label).is_none());
        let before = list().1;
        ui.window().set_size(LogicalSize::new(472., 690.));
        draw(&ui);
        let preview = named(label).unwrap();
        let heading = named(title).unwrap();
        let (top, height) = list();
        if question == Question::Replace {
            capture(&ui, "pause-replace");
            inside(&ui, "Cancel");
        }
        assert!(
            heading.absolute_position().x + heading.size().width <= preview.absolute_position().x
        );
        for item in [heading, preview] {
            assert!(item.absolute_position().y + item.size().height <= top);
        }
        assert!(height >= before, "{title}: {height} < {before}");
    }
    // A narrow window has no picture, and all of the title's line.
    ui.set_text_size(0.);
    for height in [400., 700.] {
        ui.window().set_size(LogicalSize::new(420., height));
        for (question, title) in [
            (Question::None, "Game progress"),
            (Question::Replace, "Replace state?"),
        ] {
            show(true, question, picture());
            assert!(named("Picture of the state in slot 2").is_none());
            let title = named(title).unwrap();
            let bounds = (title.size().width, list().0 - title.absolute_position().y);
            // One line and its gap: 40 with Linux's fonts, 42 with Windows's.
            assert!(bounds.0 >= 350. && bounds.1 < 60., "{bounds:?}");
        }
    }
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
        // So does a game drawn at double resolution.
        (Whole, (1920., 1080.), (1280, 480), [320, 60, 1280, 960]),
        (Whole, (1920., 1080.), (1280, 576), [384, 108, 1152, 864]),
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
        (Whole, 4, (1920., 1080.), (1280, 480), [371, 100, 1178, 880]),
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

/// The columns and lines of the window that show something of a white picture.
fn shown_size(ui: &AppWindow) -> (usize, usize) {
    draw(ui);
    let shown = ui.window().take_snapshot().unwrap();
    let row = shown.width() as usize;
    let lit = |at: &usize| shown.as_slice()[*at].r > 128;
    let middle = shown.height() as usize / 2 * row;
    let across = (middle..middle + row).filter(lit).count();
    let down = (row / 2..shown.as_slice().len()).step_by(row);
    (across, down.filter(lit).count())
}

#[test]
fn a_wider_view_is_shown_at_16_by_9() {
    testing_backend();
    let ui = AppWindow::new().unwrap();
    ui.show().unwrap();
    let mut picture = slint::SharedPixelBuffer::new(640, 240);
    picture
        .make_mut_slice()
        .fill(slint::Rgba8Pixel::new(255, 255, 255, 255));
    ui.set_game_image(slint::Image::from_rgba8(picture));
    use crate::PictureSize::{Fit, Stretch, Whole};
    for (window, size, crop, plain, wider) in [
        ((1000., 480.), Fit, 0, (640, 480), (853, 480)),
        ((1000., 480.), Fit, 10, (640, 480), (853, 480)),
        ((640., 700.), Fit, 0, (640, 480), (640, 360)),
        ((1000., 600.), Whole, 0, (640, 480), (853, 480)),
        // The crop leaves 192 lines, for three or two times as many.
        ((1000., 600.), Whole, 10, (768, 576), (683, 384)),
        ((700., 500.), Stretch, 0, (700, 500), (700, 500)),
    ] {
        ui.window().set_size(LogicalSize::new(window.0, window.1));
        ui.set_screen(Screen {
            playing: true,
            full: true,
            picture_size: size,
            crop,
            ..Default::default()
        });
        for (wide, expected) in [(false, plain), (true, wider)] {
            ui.set_game_wider(wide);
            let shown = shown_size(&ui);
            assert!(
                shown.0.abs_diff(expected.0) <= 1 && shown.1.abs_diff(expected.1) <= 1,
                "{window:?} {size:?} {crop}% {wide}: {shown:?}"
            );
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

#[test]
fn settings_align_the_name_and_value_but_keep_one_target() {
    testing_backend();
    let ui = AppWindow::new().unwrap();
    ui.window().set_size(LogicalSize::new(1280., 800.));
    ui.set_text_size(14.);
    let screen = Screen {
        home: true,
        display_editable: true,
        speed_editable: true,
        launch_editable: true,
        volume: 100,
        text_size: 100,
        text_size_editable: true,
        appearance_readable: true,
        ..Default::default()
    };
    ui.set_screen(screen.clone());
    let requests = Rc::new(RefCell::new(Vec::new()));
    let seen = requests.clone();
    ui.on_request(move |intent| seen.borrow_mut().push(intent));
    ui.show().unwrap();
    ui.set_settings(crate::SettingsView {
        showing: true,
        return_focus: false,
    });
    draw(&ui);
    capture(&ui, "settings-columns");
    // Sample the outer sixths of the interior, away from the focus ring.
    // The accessible name must remain complete and unique.
    for rtl in [false, true] {
        ui.global::<Theme>().set_rtl(rtl);
        let image = ui.window().take_snapshot().unwrap();
        let rows = [
            "Volume · 100%",
            "Text size · 100%",
            "Appearance · System",
            "Picture size · Fit",
        ]
        .map(|label| (label, button(&ui, label)));
        ui.set_screen(Screen {
            muted: true,
            text_size: 125,
            picture_size: crate::PictureSize::Whole,
            ..screen.clone()
        });
        let changed = ui.window().take_snapshot().unwrap();
        for (label, row) in rows {
            for (left, [start, y, span, height]) in
                [true, false].into_iter().zip(setting_edges(&row))
            {
                assert!(
                    has_ink(&image, start, y, span, height),
                    "{label}, rtl={rtl}"
                );
                // Only the trailing values change. Appearance stays on
                // System to avoid changing the palette. Ink on both edges
                // alone would also accept a pair in the wrong order.
                let different = (y..y + height).any(|line| {
                    let at = line * image.width() as usize + start;
                    image.as_slice()[at..at + span] != changed.as_slice()[at..at + span]
                });
                assert_eq!(
                    different,
                    label != "Appearance · System" && left == rtl,
                    "{label}, rtl={rtl}, left={left}"
                );
            }
        }
        ui.set_screen(screen.clone());
    }
    // A setting can change while the action is armed. Its value still
    // forms part of the identity checked on key release.
    ui.window().dispatch_event(WindowEvent::KeyPressed {
        text: Key::Space.into(),
    });
    ui.set_screen(Screen {
        muted: true,
        ..screen
    });
    draw(&ui);
    ui.window().dispatch_event(WindowEvent::KeyReleased {
        text: Key::Space.into(),
    });
    assert!(requests.borrow().is_empty());
    within_scroll(&ui, "SettingsPanel", "Volume · Muted");
    keystroke(&ui, Key::Space);
    assert_eq!(requests.take(), [Intent::Volume]);
    ui.hide().unwrap();
}

#[test]
fn both_translated_launch_choices_fit_the_compact_settings_list() {
    testing_backend();
    for mode in ["long", "rtl"] {
        let ui = AppWindow::new().unwrap();
        pseudolocale(&ui, mode).unwrap();
        ui.global::<Theme>().set_high_contrast(true);
        ui.set_text_size(28.);
        ui.window().set_size(LogicalSize::new(420., 400.));
        let mut screen = Screen {
            home: true,
            launch_editable: true,
            ..Default::default()
        };
        ui.set_screen(screen.clone());
        ui.show().unwrap();
        ui.set_settings(crate::SettingsView {
            showing: true,
            ..Default::default()
        });
        draw(&ui);
        // Volume and the two launch settings are enabled in this fixture.
        keystroke(&ui, Key::Tab);
        let asked = Rc::new(RefCell::new(Vec::new()));
        let seen = asked.clone();
        ui.on_request(move |intent| seen.borrow_mut().push(intent));
        for (resume, value) in [(false, "bégîññîñg"), (true, "Çöñtîñüé")] {
            screen.resumes = resume;
            ui.set_screen(screen.clone());
            draw(&ui);
            draw(&ui);
            let label = i_slint_backend_testing::ElementQuery::from_root(&ui)
                .match_descendants()
                .find_all()
                .into_iter()
                .filter_map(|item| item.accessible_label())
                .find(|s| s.contains("öpéñš") && s.contains(value))
                .expect("launch setting with its value");
            within_scroll(&ui, "SettingsPanel", &label);
            if resume {
                capture(&ui, &format!("settings-compact-{mode}"));
            }
            keystroke(&ui, Key::Return);
            assert_eq!(asked.take(), [Intent::ResumeGames]);
        }
        ui.hide().unwrap();
    }
    slint::select_bundled_translation("").unwrap();
}

#[test]
fn read_a_setting_taller_than_the_list_without_changing_it() {
    use MenuCommand::{Activate, ScrollDown, ScrollUp};

    let ui = compact();
    // Make even a narrow desktop typeface wrap the action and its value.
    ui.set_text_size(40.);
    let weak = ui.as_weak();
    ui.on_move_focus(move |forward| app::menu::move_focus(&weak.unwrap(), forward));
    let requests = Rc::new(RefCell::new(Vec::new()));
    let seen = requests.clone();
    ui.on_request(move |intent| seen.borrow_mut().push(intent));
    ui.set_screen(Screen {
        home: true,
        launch_editable: true,
        resumes: true,
        ..Default::default()
    });
    ui.show().unwrap();
    ui.set_settings(crate::SettingsView {
        showing: true,
        ..Default::default()
    });
    draw(&ui);
    let route = |command| {
        app::menu::navigate(&ui, Phase::Home, Pending::None, vec![command]);
        draw(&ui);
    };
    // The test backend only exposes visible items. Move off Volume first.
    route(ScrollDown);
    draw(&ui);
    let row = button(&ui, "When a game opens · Continue where you left off");
    let list = ElementHandle::find_by_element_id(&ui, "SettingsPanel::scroll")
        .next()
        .unwrap();
    let top = || row.absolute_position().y - list.absolute_position().y;
    let tail = || top() + row.size().height - list.size().height;
    assert!(
        top() >= -1. && tail() > 1.,
        "top {}, tail {}",
        top(),
        tail()
    );
    // Reading even one page cancels a held press.
    ui.window().dispatch_event(WindowEvent::KeyPressed {
        text: Key::Return.into(),
    });
    keystroke(&ui, Key::PageDown);
    ui.window().dispatch_event(WindowEvent::KeyReleased {
        text: Key::Return.into(),
    });
    assert!(top() < -1. && requests.borrow().is_empty());
    keystroke(&ui, Key::PageUp);
    assert!(top() >= -1.);
    // A short D-pad press at a time, including the end of the value.
    for _ in 0..6 {
        if tail() <= 1. {
            break;
        }
        route(ScrollDown);
    }
    assert!(
        top() < -1. && tail().abs() <= 1.,
        "top {}, tail {}",
        top(),
        tail()
    );
    route(Activate);
    assert!(top() >= -1. && requests.borrow().is_empty());
    route(Activate);
    assert_eq!(requests.take(), [Intent::ResumeGames]);
    route(ScrollDown);
    route(ScrollUp);
    route(Activate);
    assert_eq!(requests.take(), [Intent::ResumeGames]);
    ui.hide().unwrap();
}

#[test]
fn a_controller_can_read_an_appearance_error_before_retrying() {
    use MenuCommand::{Activate, ScrollDown, ScrollUp};
    use i_slint_backend_testing::AccessibleLiveness::{Off, Polite};

    let ui = compact();
    let weak = ui.as_weak();
    ui.on_move_focus(move |forward| app::menu::move_focus(&weak.unwrap(), forward));
    let requests = Rc::new(RefCell::new(Vec::new()));
    let seen = requests.clone();
    ui.on_request(move |intent| seen.borrow_mut().push(intent));
    let home = Screen {
        home: true,
        text_size_editable: true,
        text_size: 200,
        appearance_readable: true,
        ..Default::default()
    };
    ui.set_screen(home.clone());
    ui.show().unwrap();
    ui.set_settings(crate::SettingsView {
        showing: true,
        ..Default::default()
    });
    draw(&ui);
    let route = |command| {
        app::menu::navigate(&ui, Phase::Home, Pending::None, vec![command]);
        draw(&ui);
    };
    route(ScrollDown);
    route(ScrollDown);
    route(Activate);
    assert_eq!(requests.take(), [Intent::Appearance]);
    let issue = ui
        .global::<crate::PlayerMessages>()
        .get_appearance_not_saved();
    ui.set_screen(Screen {
        status: issue.clone(),
        status_odd: true,
        ..home.clone()
    });
    draw(&ui);
    draw(&ui);
    let mut spoken = announcers(&ui, &issue);
    assert_eq!(spoken.len(), 1);
    let message = ElementHandle::find_by_accessible_label(&ui, &issue)
        .find(|item| item.size().height > 0.)
        .unwrap();
    let list = ElementHandle::find_by_element_id(&ui, "SettingsPanel::scroll")
        .next()
        .unwrap();
    let top = || message.absolute_position().y - list.absolute_position().y;
    let page = list.size().height;
    let height = message.size().height;
    assert!(top() >= -1. && height > page);
    for command in [ScrollDown, ScrollUp] {
        for _ in 0..12 {
            let before = top();
            if command == ScrollDown && before + height <= page + 1.
                || command == ScrollUp && before >= -1.
            {
                break;
            }
            route(command);
            let step = (top() - before).abs();
            assert!(step > 0. && step <= page / 2. + 1.);
        }
        if command == ScrollDown {
            assert!(top() + height <= page + 1.);
        } else {
            assert!(top() >= -1.);
        }
    }
    for odd in [false, true] {
        // Reading leaves the same action focused. A press must reveal it first.
        route(Activate);
        assert!(requests.borrow().is_empty());
        assert_eq!(spoken[0].accessible_live_region(), Some(Polite));
        route(Activate);
        assert_eq!(requests.take(), [Intent::Appearance]);

        // A fast retry can fail without a blank frame. Show the warning
        // from the start again and speak it once on a different node.
        ui.set_screen(Screen {
            status: issue.clone(),
            status_odd: odd,
            ..home.clone()
        });
        draw(&ui);
        assert!(top() >= -1., "the repeated error is above the list");
        assert_eq!(spoken[0].accessible_live_region(), Some(Off));
        spoken = announcers(&ui, &issue);
        assert_eq!(spoken.len(), 1);
    }

    // A short notice must leave ordinary vertical navigation alone.
    ui.set_screen(Screen {
        status: "Try again.".into(),
        ..home
    });
    draw(&ui);
    route(ScrollUp);
    route(Activate);
    assert_eq!(requests.take(), [Intent::TextSize]);
    ui.hide().unwrap();
}

#[test]
fn read_a_warning_clipped_above_volume_with_the_controller() {
    use MenuCommand::{Activate, ScrollDown, ScrollUp};

    let ui = compact();
    ui.set_text_size(28.);
    let weak = ui.as_weak();
    ui.on_move_focus(move |forward| app::menu::move_focus(&weak.unwrap(), forward));
    let requests = Rc::new(RefCell::new(Vec::new()));
    let seen = requests.clone();
    ui.on_request(move |intent| seen.borrow_mut().push(intent));
    ui.set_screen(Screen {
        home: true,
        volume: 100,
        text_size_editable: true,
        ..Default::default()
    });
    let warning = "Check the\nprofile\nfolder.";
    ui.set_settings_warning(warning.into());
    ui.show().unwrap();
    ui.set_settings(crate::SettingsView {
        showing: true,
        ..Default::default()
    });
    draw(&ui);
    draw(&ui);
    let list = ElementHandle::find_by_element_id(&ui, "SettingsPanel::scroll")
        .next()
        .unwrap();
    let message = ElementHandle::find_by_accessible_label(&ui, warning)
        .find(|item| item.size().height > 0.)
        .unwrap();
    let top = || message.absolute_position().y - list.absolute_position().y;
    let volume = button(&ui, "Volume · 100%");
    let end = || volume.absolute_position().y + volume.size().height - list.absolute_position().y;
    // The warning fits by itself, but not with the scope and the first row.
    assert!(message.size().height < list.size().height && top() < -1.);
    let route = |command| {
        app::menu::navigate(&ui, Phase::Home, Pending::None, vec![command]);
        draw(&ui);
    };
    for _ in 0..4 {
        if top() >= -1. {
            break;
        }
        route(ScrollUp);
    }
    assert!(top() >= -1. && top() + message.size().height <= list.size().height + 1.);
    for _ in 0..4 {
        if end() <= list.size().height + 1. {
            break;
        }
        route(ScrollDown);
    }
    within_scroll(&ui, "SettingsPanel", "Volume · 100%");
    assert!(requests.borrow().is_empty());
    route(Activate);
    assert_eq!(requests.take(), [Intent::Volume]);
    route(ScrollDown);
    route(Activate);
    assert_eq!(requests.take(), [Intent::TextSize]);
    ui.hide().unwrap();
}

#[test]
fn the_keyboard_reaches_every_setting_on_home() {
    use crate::SettingsView;
    testing_backend();
    let ui = AppWindow::new().unwrap();
    let requests = Rc::new(RefCell::new(Vec::new()));
    let seen = requests.clone();
    ui.on_request(move |intent| seen.borrow_mut().push(intent));
    ui.on_move_focus({
        let ui = ui.as_weak();
        move |forward| crate::app::menu::move_focus(&ui.unwrap(), forward)
    });
    let home = Screen {
        home: true,
        speed_editable: true,
        launch_editable: true,
        display_editable: true,
        // A choice for one game has no row here, and its problem no note.
        game_start: GameStart::Damaged,
        game_start_editable: true,
        volume: 100,
        text_size: 100,
        text_size_editable: true,
        appearance_readable: true,
        slow_speed: 50,
        ..Default::default()
    };
    ui.set_screen(home.clone());
    ui.show().unwrap();
    let find = |label: &str| ElementHandle::find_by_accessible_label(&ui, label).next();
    for (width, height) in [(1060., 690.), (420., 400.)] {
        ui.window().set_size(LogicalSize::new(width, height));
        ui.set_settings(SettingsView {
            showing: true,
            return_focus: false,
        });
        ui.set_screen(home.clone());
        draw(&ui);
        draw(&ui);
        assert!(find("Open game").is_none());
        let own = ElementHandle::find_by_element_type_name(&ui, "Text").find(|text| {
            let label = text.accessible_label();
            label.is_some_and(|label| label.contains("it opens like every game"))
        });
        assert!(own.is_none());
        requests.take();
        // From the first row to Back, with the arrow key.
        for intent in [
            Intent::Volume,
            Intent::TextSize,
            Intent::Appearance,
            Intent::Background,
            Intent::ResumeGames,
            Intent::ReopenLast,
            Intent::PictureSize,
            Intent::PictureCrop,
            Intent::PictureScaling,
            Intent::PictureLines,
            Intent::PictureFlashing,
            Intent::PictureResolution,
            Intent::FastLimit,
            Intent::SlowSpeed,
            Intent::FastAudio,
            Intent::Rewind,
            Intent::Back,
        ] {
            keystroke(&ui, Key::Space);
            assert_eq!(requests.take(), [intent]);
            keystroke(&ui, Key::DownArrow);
        }
        keystroke(&ui, Key::Escape);
        assert_eq!(requests.take(), [Intent::Back]);
        // A result has its place above the list.
        ui.set_screen(Screen {
            status: "Couldn’t save the setting.".into(),
            ..home.clone()
        });
        draw(&ui);
        assert!(find("Couldn’t save the setting.").is_some());
        // The row that opened the page has the focus again.
        ui.set_settings(SettingsView {
            showing: false,
            return_focus: true,
        });
        draw(&ui);
        draw(&ui);
        keystroke(&ui, Key::Space);
        assert_eq!(requests.take(), [Intent::Settings]);
    }
}

#[test]
fn a_problem_on_the_settings_page_leaves_its_row_and_back_in_view() {
    use crate::SettingsView;
    let ui = compact();
    ui.on_move_focus({
        let ui = ui.as_weak();
        move |forward| crate::app::menu::move_focus(&ui.unwrap(), forward)
    });
    let requests = Rc::new(RefCell::new(Vec::new()));
    let seen = requests.clone();
    ui.on_request(move |intent| seen.borrow_mut().push(intent));
    let home = Screen {
        home: true,
        speed_editable: true,
        launch_editable: true,
        display_editable: true,
        volume: 100,
        text_size: 100,
        text_size_editable: true,
        appearance_readable: true,
        slow_speed: 50,
        ..Default::default()
    };
    let messages = ui.global::<crate::PlayerMessages>();
    let volume = messages.get_volume_not_saved();
    let picture = messages.get_display_not_saved();
    ui.show().unwrap();
    for (text, width, height) in [
        (0., 1060., 690.),
        (0., 420., 400.),
        (28., 420., 400.),
        (56., 420., 400.),
    ] {
        ui.set_text_size(text);
        ui.window().set_size(LogicalSize::new(width, height));
        for steps in [0, 2, 7, 8, 9, 15] {
            ui.set_screen(home.clone());
            ui.set_settings(SettingsView::default());
            draw(&ui);
            ui.set_settings(SettingsView {
                showing: true,
                return_focus: false,
            });
            draw(&ui);
            draw(&ui);
            for _ in 0..steps {
                keystroke(&ui, Key::DownArrow);
                draw(&ui);
            }
            let case = format!("{text}px in {width}x{height}, row {steps}");
            // A second problem can follow without a pause between them.
            for problem in [&volume, &picture] {
                ui.set_screen(Screen {
                    status: problem.clone(),
                    ..home.clone()
                });
                draw(&ui);
                draw(&ui);
                let back = button(&ui, "Back");
                assert!(
                    back.absolute_position().y + back.size().height <= height - 12.,
                    "Back is cut off with {case}"
                );
                let message = ElementHandle::find_by_accessible_label(&ui, problem)
                    .next()
                    .unwrap_or_else(|| panic!("no message with {case}"));
                let title = ElementHandle::find_by_accessible_label(&ui, "Settings")
                    .next()
                    .unwrap();
                let top = message.absolute_position().y;
                assert!(
                    top >= title.absolute_position().y + title.size().height
                        && top + 20. < back.absolute_position().y,
                    "the message is out of view with {case}"
                );
                // A row in view acts at once. In large text the message takes
                // the list, and the first press shows the row again.
                requests.take();
                keystroke(&ui, Key::Space);
                if requests.borrow().is_empty() {
                    assert_ne!(text, 0., "{case}");
                    draw(&ui);
                    keystroke(&ui, Key::Space);
                }
                assert_eq!(requests.borrow().len(), 1, "{case}");
            }
            // Without the message, the row that was used is still in view.
            ui.set_screen(home.clone());
            draw(&ui);
            draw(&ui);
            requests.take();
            keystroke(&ui, Key::Space);
            assert_eq!(requests.borrow().len(), 1, "after a problem, {case}");
        }
    }
}

#[test]
fn a_text_size_change_leaves_its_row_in_view() {
    use crate::SettingsView;
    testing_backend();
    for home in [true, false] {
        let ui = AppWindow::new().unwrap();
        ui.window().set_size(LogicalSize::new(420., 400.));
        ui.on_move_focus({
            let ui = ui.as_weak();
            move |forward| crate::app::menu::move_focus(&ui.unwrap(), forward)
        });
        let mut screen = Screen {
            home,
            paused: !home,
            can_resume: !home,
            // Text above the rows, which grows more than they do.
            no_audio: !home,
            volume: 100,
            text_size: 100,
            text_size_editable: true,
            ..Default::default()
        };
        ui.set_screen(screen.clone());
        ui.show().unwrap();
        if home {
            ui.set_settings(SettingsView {
                showing: true,
                return_focus: false,
            });
        } else {
            ui.set_progress(ProgressView {
                focus: Intent::TextSize,
                ready: true,
                ..Default::default()
            });
        }
        draw(&ui);
        draw(&ui);
        if home {
            keystroke(&ui, Key::DownArrow);
            draw(&ui);
        }
        let panel = if home {
            "SettingsPanel::scroll"
        } else {
            "SessionPanel::scroll"
        };
        for (desktop, chosen) in [
            (12., 125),
            (12., 150),
            (12., 175),
            (12., 200),
            (28., 200),
            (12., 100),
        ] {
            // The row waits while the choice is saved.
            screen.text_size_editable = false;
            ui.set_screen(screen.clone());
            draw(&ui);
            screen.text_size_editable = true;
            screen.text_size = chosen;
            ui.on_desktop_text(move || desktop);
            ui.set_screen(screen.clone());
            draw(&ui);
            draw(&ui);
            let size = ui.get_text_size();
            let expected = if chosen == 100 {
                0.
            } else {
                desktop * chosen as f32 / 100.
            };
            assert_eq!(size, expected);
            let row = button(&ui, &format!("Text size · {chosen}%"));
            let list = ElementHandle::find_by_element_id(&ui, panel)
                .next()
                .unwrap();
            let y = row.absolute_position().y - list.absolute_position().y;
            // A row that wraps can be taller than what is left for the list.
            assert!(
                (-1. ..=8.).contains(&y) && row.size().height > list.size().height - 8.
                    || y >= -1. && y + row.size().height <= list.size().height + 1.,
                "home {home}, {size}px: {y} and {} in {}",
                row.size().height,
                list.size().height
            );
            let asked = Rc::new(RefCell::new(None));
            let seen = asked.clone();
            ui.on_request(move |intent| *seen.borrow_mut() = Some(intent));
            keystroke(&ui, Key::Space);
            assert_eq!(
                asked.take(),
                Some(Intent::TextSize),
                "home {home}, {size}px"
            );
        }
        ui.hide().unwrap();
    }
}

#[test]
fn home_keeps_its_buttons_apart_with_large_text() {
    testing_backend();
    let ui = AppWindow::new().unwrap();
    ui.set_screen(Screen {
        home: true,
        ..Default::default()
    });
    ui.show().unwrap();
    for (width, text) in [
        (700., 0.),
        (700., 24.),
        (420., 24.),
        (700., 56.),
        (420., 56.),
    ] {
        ui.window().set_size(LogicalSize::new(width, 2400.));
        ui.set_text_size(text);
        draw(&ui);
        draw(&ui);
        let place = |label: &str| {
            let row = button(&ui, label);
            let top = row.absolute_position().y;
            (top, top + row.size().height)
        };
        let (open, setup) = (place("Open game"), place("Game setup…"));
        let last = if width < 510. {
            assert!(
                setup.0 >= open.1 + 8.,
                "{width}, {text}px: {open:?}, {setup:?}"
            );
            setup.1
        } else {
            open.1.max(setup.1)
        };
        let below = place("Games folder…");
        assert!(below.0 >= last + 8., "{width}, {text}px: {last}, {below:?}");
    }
    ui.hide().unwrap();
}

#[test]
fn fullscreen_fits_beside_pause_and_keeps_its_name() {
    let ui = compact();
    // As with an expanded translation, the two full labels no longer fit.
    ui.set_text_size(48.);
    ui.set_game_name("A much longer title than the header can display".into());
    ui.show().unwrap();
    for (room, holding) in [(false, false), (false, true), (true, false)] {
        ui.set_room(crate::RoomPanelView {
            playing: room,
            ..Default::default()
        });
        ui.set_screen(Screen {
            playing: true,
            holding,
            held_fields: 3,
            ..Default::default()
        });
        for rtl in [false, true] {
            ui.global::<Theme>().set_rtl(rtl);
            for (visit, width) in [420., 980., 420.].into_iter().enumerate() {
                ui.window().set_size(LogicalSize::new(width, 400.));
                draw(&ui);
                if !room && !holding && !rtl {
                    match visit {
                        0 => capture(&ui, "game-header-small"),
                        1 => capture(&ui, "game-header-wide"),
                        _ => {}
                    }
                }
                let first = if room { "Menu" } else { "Pause" };
                inside(&ui, first);
                inside(&ui, "Fullscreen");
                let pause = button(&ui, first);
                let toggle = button(&ui, "Fullscreen");
                assert_eq!(toggle.accessible_enabled(), Some(true));
                let (left, right) = if rtl {
                    (&toggle, &pause)
                } else {
                    (&pause, &toggle)
                };
                assert!(
                    left.absolute_position().x + left.size().width <= right.absolute_position().x
                );
                let size = toggle.size();
                assert!(size.width >= 44. && size.height >= 44.);
                assert_eq!(size.width <= 52., width == 420.);
                if width == 420. {
                    // A clipped or empty symbol still has a name. Find its
                    // four corners independently, staying clear of the border.
                    let image = ui.window().take_snapshot().unwrap();
                    let pos = toggle.absolute_position();
                    let x = (pos.x + size.width / 2.).round() as usize;
                    let y = (pos.y + size.height / 2.).round() as usize;
                    for i in [x - 16, x + 2] {
                        for j in [y - 16, y + 2] {
                            assert!(has_ink(&image, i, j, 14, 14));
                        }
                    }
                }
            }
        }
    }
    ui.hide().unwrap();
}

#[test]
fn a_missing_controller_leaves_the_center_of_the_game_visible() {
    let ui = compact();
    ui.show().unwrap();
    let bounds = |part| {
        let area = ElementHandle::find_by_element_id(&ui, part).next().unwrap();
        (area.absolute_position(), area.size())
    };
    // A missing player 1 can pause the game. After deliberately resuming
    // with the keyboard, the controller may stay missing indefinitely.
    let reconnect = "To reconnect gamepad 1, hold Back and press the bottom face button on the returning gamepad. Press Esc for Gamepads.";
    for (size, full) in [
        (28., false),
        (28., true),
        (35., false),
        (35., true),
        (56., false),
    ] {
        ui.on_desktop_text(move || size / 2.);
        ui.set_text_size(size);
        let color = if full {
            slint::Rgba8Pixel::new(247, 244, 241, 255)
        } else {
            slint::Rgba8Pixel::new(3, 6, 9, 255)
        };
        let mut picture = slint::SharedPixelBuffer::new(320, 240);
        picture.make_mut_slice().fill(color);
        ui.set_game_image(slint::Image::from_rgba8(picture));
        let playing = Screen {
            playing: true,
            full,
            ..Default::default()
        };
        ui.set_screen(playing.clone());
        draw(&ui);
        let original = bounds("AppWindow::picture");
        let (p, s) = original;
        let x = (p.x + s.width / 2.) as usize;
        let y = (p.y + s.height / 2.) as usize;
        for no_audio in [false, true] {
            ui.set_screen(Screen {
                pad_missing: true,
                primary_missing: true,
                no_audio,
                ..playing.clone()
            });
            draw(&ui);
            assert_eq!(bounds("AppWindow::picture"), original);
            if no_audio && size == 28. {
                capture(
                    &ui,
                    if full {
                        "game-recovery-fullscreen"
                    } else {
                        "game-recovery"
                    },
                );
            } else if no_audio && size == 56. {
                capture(&ui, "game-recovery-menu");
            }
            assert_eq!(
                ElementHandle::find_by_accessible_label(&ui, reconnect).count(),
                1
            );
            let image = ui.window().take_snapshot().unwrap();
            assert_eq!(
                image.as_slice()[y * image.width() as usize + x],
                color,
                "{size}px, fullscreen {full}, no audio {no_audio}"
            );
        }
    }
    ui.hide().unwrap();
}

#[test]
fn a_bound_step_is_visible_and_announced_in_both_held_layouts() {
    let ui = compact();
    ui.show().unwrap();
    ui.set_advance_key("F7".into());
    for size in [14., 35., 56.] {
        ui.set_text_size(size);
        for full in [false, true] {
            ui.set_screen(Screen {
                playing: true,
                holding: true,
                full,
                held_fields: 3,
                held_blank: true,
                notice: "Volume 90%".into(),
                ..Default::default()
            });
            let render = |source, name| {
                ui.set_advance_pad(source);
                draw(&ui);
                let label = format!(
                    "Frame advance: 3 fields. Last step reached no field. F7 or Back + {name} steps. Esc or Back pauses."
                );
                let items: Vec<_> = ElementHandle::find_by_accessible_label(&ui, &label).collect();
                assert_eq!(items.len(), 1);
                let p = items[0].absolute_position();
                let s = items[0].size();
                assert!(p.x >= 0. && p.y >= 0. && p.x + s.width <= 421.);
                let feedback = ElementHandle::find_by_accessible_label(&ui, "Volume 90%")
                    .next()
                    .unwrap();
                assert!(p.y + s.height <= feedback.absolute_position().y);
                ui.window().take_snapshot().unwrap()
            };
            // The last word changes. A clipped or accessibility-only chord
            // would leave exactly the same pixels.
            let up = render(4, "D-pad up");
            let down = render(5, "D-pad down");
            assert!(up.as_slice() != down.as_slice(), "{size}px full={full}");
            render(0, "Bottom face button");
        }
    }
    ui.hide().unwrap();
}

#[test]
fn three_warnings_leave_the_same_held_picture_visible() {
    let ui = compact();
    ui.show().unwrap();
    let blue = slint::Rgba8Pixel::new(28, 120, 210, 255);
    let mut picture = slint::SharedPixelBuffer::new(320, 240);
    picture.make_mut_slice().fill(blue);
    ui.set_game_image(slint::Image::from_rgba8(picture));

    for locale in ["en", "long", "rtl"] {
        pseudolocale(&ui, locale).unwrap();
        for (width, height) in [(420., 400.), (640., 480.)] {
            ui.window().set_size(LogicalSize::new(width, height));
            for size in [14., 35.] {
                ui.set_text_size(size);
                ui.on_desktop_text(move || (size / 2.).max(14.));
                for full in [false, true] {
                    let case = format!("held-{locale}-{width}-{size}-full-{full}");
                    check_held_picture(&ui, full, blue, &case);
                    ui.set_advance_pad(0);
                    check_held_picture(&ui, full, blue, &format!("{case}-pad"));
                    ui.set_advance_pad(255);
                }
            }
        }
    }
    ui.hide().unwrap();
    slint::select_bundled_translation("").unwrap();
}

fn check_held_picture(ui: &AppWindow, full: bool, blue: slint::Rgba8Pixel, case: &str) {
    let render = |screen| {
        ui.set_screen(screen);
        draw(ui);
        ui.window().take_snapshot().unwrap()
    };
    let bounds = || {
        let frame = ElementHandle::find_by_element_id(ui, "AppWindow::picture")
            .next()
            .unwrap();
        (frame.absolute_position(), frame.size())
    };
    let held = Screen {
        playing: true,
        full,
        holding: true,
        ..Default::default()
    };
    let plain = render(Screen {
        held_fields: 3,
        held_blank: true,
        ..held.clone()
    });
    let original = bounds();
    let (p, s) = original;
    let x = (p.x + s.width / 2.) as usize;
    let y = (p.y + s.height / 2.) as usize;
    let width = plain.width() as usize;
    let center = y * width + x;
    assert_eq!(plain.as_slice()[center], blue, "{case}");
    capture(ui, &format!("{case}-clear"));

    let warnings = Screen {
        save_blocked: true,
        conflict: true,
        memory_conflict: true,
        missing_pak: 2,
        pad_missing: true,
        primary_missing: true,
        ..held
    };
    // The game can send identical pixels. Only the counter and then the
    // outcome at the same count should tell consecutive requests apart.
    let mut image = render(warnings.clone());
    assert_eq!(bounds(), original, "{case}");
    for (held_fields, held_blank) in [(1, false), (2, false), (3, false), (3, true)] {
        let next = render(Screen {
            held_fields,
            held_blank,
            ..warnings.clone()
        });
        assert_eq!(bounds(), original, "{case} field {held_fields}");
        assert_eq!(next.as_slice()[center], blue, "{case} field {held_fields}");
        assert!(
            image.as_slice() != next.as_slice(),
            "{case} field {held_fields}"
        );
        image = next;
    }
    capture(ui, case);
    let stacked = ui.get_screen();
    let pixels = image.as_slice();
    // All three warnings have visible ink and a recovery description.
    let rows: Vec<_> = ElementHandle::find_by_element_type_name(ui, "PlayNotice").collect();
    assert_eq!(rows.len(), 3, "{case}");
    for row in rows {
        let top = row.absolute_position().y.ceil() as usize;
        let bottom = (row.absolute_position().y + row.size().height).floor() as usize;
        assert!(top > y && bottom <= image.height() as usize, "{case}");
        assert!(row.accessible_label().is_some_and(|s| !s.is_empty()));
        assert!(has_ink(&image, 0, top, width, bottom - top), "{case}");
    }

    // Changing just the missing Pak's port must change visible ink.
    let other = render(Screen {
        missing_pak: 4,
        ..stacked.clone()
    });
    assert!(pixels != other.as_slice(), "{case} missing Pak port");
    let text = ui.global::<crate::PlayerMessages>();
    let refused = render(Screen {
        notice: text.invoke_state_protected(7),
        brief_notice: text.invoke_brief_protected(7),
        ..stacked.clone()
    });
    capture(ui, &format!("{case}-refused"));
    assert!(pixels != refused.as_slice(), "{case} save refusal");
    assert_eq!(refused.as_slice()[center], blue, "{case} with feedback");
    // Eliding the last line can leave the slot number but lose the refusal.
    let change_end = |s: slint::SharedString| format!("{s}!").into();
    let changed = render(Screen {
        notice: change_end(text.invoke_state_protected(7)),
        brief_notice: change_end(text.invoke_brief_protected(7)),
        ..stacked.clone()
    });
    assert!(
        changed.as_slice() != refused.as_slice(),
        "{case} refusal clipped"
    );
    assert_eq!(bounds(), original);
    assert!(
        pixels == render(stacked).as_slice(),
        "{case} after feedback"
    );
    let running = render(Screen {
        holding: false,
        ..warnings
    });
    capture(ui, &format!("{case}-play"));
    let (p, s) = bounds();
    let middle = (p.y + s.height / 2.) as usize * width + x;
    assert_eq!(running.as_slice()[middle], blue, "{case} resumed");
}

#[test]
fn feedback_and_held_status_stay_clear_of_stacked_warnings() {
    let ui = compact();
    ui.show().unwrap();
    let edges = |part| {
        let item = ElementHandle::find_by_element_id(&ui, part).next().unwrap();
        let y = item.absolute_position().y;
        (y, y + item.size().height)
    };
    for full in [false, true] {
        ui.set_screen(Screen {
            playing: true,
            full,
            holding: true,
            held_fields: 3,
            held_blank: true,
            save_blocked: true,
            conflict: true,
            memory_conflict: true,
            missing_pak: 2,
            pad_missing: true,
            primary_missing: true,
            notice: "Volume 90%".into(),
            ..Default::default()
        });
        draw(&ui);
        let stage = edges("AppWindow::stage");
        let feedback = edges("AppWindow::feedback-badge");
        let warnings = edges("AppWindow::banner");
        if full {
            let status = edges("AppWindow::hold-badge");
            assert!(status.0 >= stage.0 && status.1 <= feedback.0);
        }
        assert!(
            feedback.0 >= stage.0 && feedback.1 > feedback.0 && feedback.1 <= warnings.0,
            "fullscreen {full}, feedback {feedback:?}, warnings {warnings:?}"
        );
        assert!(warnings.1 <= stage.1);
        if full {
            capture(&ui, "game-step-feedback");
        }
        let before = ui.window().take_snapshot().unwrap();
        ui.set_screen(Screen {
            notice: "Volume 95%".into(),
            ..ui.get_screen()
        });
        draw(&ui);
        let after = ui.window().take_snapshot().unwrap();
        assert!(before.as_slice() != after.as_slice(), "Volume is missing");
    }
    ui.hide().unwrap();
}

#[test]
fn a_guest_can_see_the_code_and_the_disconnected_player() {
    let ui = compact();
    ui.on_desktop_text(|| 28.);
    ui.set_text_size(56.);
    ui.show().unwrap();
    let text = ui.global::<crate::RoomMessages>();
    let game = ui.global::<crate::PlayerMessages>();
    let render = |code: &str, lost| {
        ui.set_room(crate::RoomPanelView {
            playing: true,
            waiting: true,
            more: true,
            cut_off: text.invoke_cut_off(1, lost, 0, 0),
            ..Default::default()
        });
        let local = text.invoke_players(1, 2, 0, 0);
        let start = text.invoke_both(local, text.get_from_save());
        let changed = text.invoke_both(start, text.get_cheats_on());
        let joined = text.invoke_both(changed, text.invoke_joined_with(code.into()));
        ui.set_screen(Screen {
            playing: true,
            pad_missing: true,
            primary_missing: true,
            no_audio: true,
            notice: text.invoke_both(joined, game.get_changed_boot()),
            brief_notice: text.invoke_brief_start(
                code.into(),
                text.invoke_brief_players(1, 2, 0, 0),
                true,
                true,
                game.get_brief_boot(),
            ),
            ..Default::default()
        });
        draw(&ui);
        ui.window().take_snapshot().unwrap()
    };
    let before = render("123\u{a0}456", 3);
    capture(&ui, "game-guest");
    // Only one digit changes at either end. A complete accessible label
    // and non-overlapping rectangles would also pass with an elided line.
    assert!(
        before.as_slice() != render("123\u{a0}457", 3).as_slice(),
        "The comparison code is missing"
    );
    assert!(
        before.as_slice() != render("123\u{a0}456", 4).as_slice(),
        "The affected player is missing"
    );
    // When everyone is back, the code can stay for twenty seconds.
    // A single exposed pixel between two notices is not a useful view.
    let color = slint::Rgba8Pixel::new(0, 0, 248, 255);
    let mut picture = slint::SharedPixelBuffer::new(320, 240);
    picture.make_mut_slice().fill(color);
    ui.set_game_image(slint::Image::from_rgba8(picture));
    ui.set_room(crate::RoomPanelView {
        playing: true,
        more: true,
        ..Default::default()
    });
    for full in [false, true] {
        ui.set_screen(Screen {
            full,
            ..ui.get_screen()
        });
        draw(&ui);
        let frame = ElementHandle::find_by_element_id(&ui, "AppWindow::picture")
            .next()
            .unwrap();
        let p = frame.absolute_position();
        let x = (p.x + frame.size().width / 2.) as usize;
        let y = (p.y + frame.size().height / 2.) as usize;
        let image = ui.window().take_snapshot().unwrap();
        for row in y..y + 28 {
            assert_eq!(
                image.as_slice()[row * image.width() as usize + x],
                color,
                "fullscreen {full}, row {row}"
            );
        }
    }
    ui.hide().unwrap();
}

#[test]
fn a_long_portable_path_leaves_the_picture_visible_and_the_warning_readable() {
    let ui = compact();
    ui.set_text_size(28.);
    ui.show().unwrap();
    let text = ui.global::<crate::PlayerMessages>();
    let path = format!("/Games/{}Pinch64-profile", "Collection/".repeat(20));
    let warning = text.invoke_portable_unwritable(path.into());
    let color = slint::Rgba8Pixel::new(0, 0, 248, 255);
    let mut picture = slint::SharedPixelBuffer::new(320, 240);
    picture.make_mut_slice().fill(color);
    ui.set_game_image(slint::Image::from_rgba8(picture));
    ui.set_screen(Screen {
        playing: true,
        notice: warning.clone(),
        brief_notice: text.get_brief_portable(),
        ..Default::default()
    });
    draw(&ui);
    capture(&ui, "game-portable");
    // Keep the full reason and path for a reader, even when showing
    // just the risk and the next action above the running game.
    let label = ElementHandle::find_by_accessible_label(&ui, &warning)
        .next()
        .unwrap();
    let stage = ElementHandle::find_by_element_id(&ui, "AppWindow::stage")
        .next()
        .unwrap();
    let middle = stage.absolute_position().y + stage.size().height / 2.;
    assert!(label.size().height > 0.);
    assert!(label.absolute_position().y + label.size().height < middle);
    let image = ui.window().take_snapshot().unwrap();
    let width = image.width() as usize;
    assert_eq!(image.as_slice()[middle as usize * width + width / 2], color);
    ui.hide().unwrap();
}

#[test]
fn a_long_field_count_and_a_blank_step_keep_the_picture_still() {
    let ui = compact();
    ui.window().set_size(LogicalSize::new(640., 480.));
    ui.on_desktop_text(|| 28.);
    ui.set_text_size(56.);
    ui.set_game_image(slint::Image::from_rgba8(slint::SharedPixelBuffer::new(
        320, 240,
    )));
    ui.show().unwrap();
    let step = |held_fields, held_blank| {
        ui.set_screen(Screen {
            playing: true,
            holding: true,
            held_fields,
            held_blank,
            ..Default::default()
        });
        draw(&ui);
        let part = |id| ElementHandle::find_by_element_id(&ui, id).next().unwrap();
        let stage = part("AppWindow::stage");
        let status = part("AppWindow::status");
        assert!(status.size().height > 0.);
        assert!(status.absolute_position().y + status.size().height <= stage.absolute_position().y);
        let picture = part("AppWindow::picture");
        assert!(picture.size().height > 0.);
        (
            stage.absolute_position(),
            stage.size(),
            picture.absolute_position(),
            picture.size(),
        )
    };
    let start = step(0, false);
    for (count, blank) in [
        (1, false),
        (1, true),
        (99_999, true),
        (i32::MAX, false),
        (i32::MAX, true),
    ] {
        assert_eq!(step(count, blank), start);
    }
    // At this width the expanded singular fit on one line and both
    // surrounding plurals needed a second, resizing the picture twice.
    pseudolocale(&ui, "long").unwrap();
    ui.window().set_size(LogicalSize::new(800., 480.));
    let zero = step(0, false);
    assert_eq!(step(1, false), zero);
    assert_eq!(step(2, false), zero);
    ui.hide().unwrap();
    slint::select_bundled_translation("").unwrap();
}

fn show_paused_menu(ui: &AppWindow) -> Rc<RefCell<Vec<Intent>>> {
    let requests = Rc::new(RefCell::new(Vec::new()));
    let seen = requests.clone();
    ui.on_request(move |intent| seen.borrow_mut().push(intent));
    let weak = ui.as_weak();
    ui.on_move_focus(move |forward| app::menu::move_focus(&weak.unwrap(), forward));
    ui.show().unwrap();
    draw(ui);
    requests
}

fn pause_command(ui: &AppWindow, command: MenuCommand) {
    app::menu::navigate(ui, Phase::Paused, Pending::None, vec![command]);
    draw(ui);
}

fn room_menu(scope: crate::PictureScope, editable: bool) -> AppWindow {
    let ui = AppWindow::new().unwrap();
    ui.window().set_size(LogicalSize::new(420., 400.));
    ui.set_text_size(35.);
    ui.set_screen(Screen {
        paused: true,
        can_resume: true,
        picture_scope: scope,
        display_editable: editable,
        ..Default::default()
    });
    ui.set_room(crate::RoomPanelView {
        playing: true,
        menu: true,
        paused: true,
        hosts: true,
        ..Default::default()
    });
    ui
}

fn room_picture(
    scope: crate::PictureScope,
    editable: bool,
) -> (AppWindow, Rc<RefCell<Vec<Intent>>>) {
    use crate::{PictureScope, SettingsPage};
    let ui = room_menu(scope, editable);
    ui.set_progress(ProgressView {
        settings: SettingsPage::Picture,
        focus: if matches!(scope, PictureScope::EveryGame | PictureScope::OwnKept) {
            Intent::PictureScope
        } else {
            Intent::Back
        },
        ready: true,
        ..Default::default()
    });
    let requests = show_paused_menu(&ui);
    (ui, requests)
}

#[test]
fn room_picture_can_read_why_only_back_is_enabled() {
    use crate::PictureScope;
    testing_backend();
    for (scope, why) in [
        (PictureScope::Newer, "A newer version"),
        (PictureScope::Damaged, "are damaged"),
        (PictureScope::Unreadable, "Check the profile folder"),
    ] {
        let (ui, requests) = room_picture(scope, false);
        let back = "Back to pause menu";
        let list = ElementHandle::find_by_element_id(&ui, "RoomPicture::scroll")
            .next()
            .unwrap();
        let row = button(&ui, back);
        inside(&ui, back);
        assert!(row.absolute_position().y >= list.absolute_position().y + list.size().height);
        let explanation = row.accessible_description().unwrap();
        assert!(explanation.starts_with("This computer is using the settings for every game."));
        assert!(explanation.contains(why));
        let note = ElementHandle::find_by_accessible_label(&ui, &explanation)
            .next()
            .unwrap();
        let offset = || note.absolute_position().y - list.absolute_position().y;
        let start = offset();
        assert!(start >= 0. && start < list.size().height);
        if scope == PictureScope::Newer {
            let hint = ElementHandle::find_by_accessible_label(&ui, "↓ Scroll")
                .next()
                .unwrap();
            assert!(hint.absolute_position().y + hint.size().height <= note.absolute_position().y);
            capture(&ui, "room-picture-recovery");
        }

        // Overlap every step from the explanation to the last disabled row.
        let mut found = false;
        let last = "Soften flashing · Off";
        for _ in 0..48 {
            if let Some(first) =
                ElementHandle::find_by_accessible_label(&ui, "Picture settings · Every game").next()
            {
                assert_eq!(first.accessible_enabled(), Some(false));
                assert_eq!(first.accessible_description(), Some(explanation.clone()));
                found = true;
            }
            if ElementHandle::find_by_accessible_label(&ui, last).any(|item| {
                item.absolute_position().y + item.size().height
                    <= list.absolute_position().y + list.size().height + 1.
            }) {
                break;
            }
            let previous = offset();
            pause_command(&ui, MenuCommand::ScrollDown);
            let moved = previous - offset();
            assert!(moved > 0. && moved < list.size().height);
        }
        assert!(found);
        within_list(&ui, "RoomPicture::scroll", last);
        assert_eq!(button(&ui, last).accessible_enabled(), Some(false));
        inside(&ui, back);

        // Paging after pressing Back cancels the press even though Back stays visible.
        let end = offset();
        ui.window().dispatch_event(WindowEvent::KeyPressed {
            text: Key::Return.into(),
        });
        keystroke(&ui, Key::PageUp);
        ui.window().dispatch_event(WindowEvent::KeyReleased {
            text: Key::Return.into(),
        });
        assert!(offset() > end);
        for _ in 0..48 {
            if offset() >= start - 1. {
                break;
            }
            pause_command(&ui, MenuCommand::ScrollUp);
        }
        assert!((offset() - start).abs() <= 1.);
        assert!(requests.borrow().is_empty());
        pause_command(&ui, MenuCommand::Activate);
        assert_eq!(requests.take(), [Intent::Back]);
        if scope == PictureScope::Newer {
            ui.set_text_size(14.);
            ui.window().set_size(LogicalSize::new(1060., 690.));
            draw(&ui);
            assert!(
                ElementHandle::find_by_accessible_label(&ui, "↓ Scroll")
                    .next()
                    .is_none()
            );
            within_list(&ui, "RoomPicture::scroll", last);
        }
        ui.hide().unwrap();
    }
}

#[test]
fn opening_room_picture_reveals_the_start_of_a_tall_action() {
    use crate::{PictureScope, SettingsPage};

    testing_backend();
    for (expanded, label) in [
        (false, "Picture settings · Every game"),
        (true, "⟦⟦Pîçtüré··· šéttîñgš···⟧ · ⟦Évérý·· gåmé··⟧⟧"),
    ] {
        let ui = room_menu(PictureScope::EveryGame, true);
        if expanded {
            pseudolocale(&ui, "long").unwrap();
        }
        ui.set_text_size(56.);
        ui.set_progress(ProgressView {
            focus: Intent::Picture,
            ready: true,
            ..Default::default()
        });
        let requests = show_paused_menu(&ui);

        // Switch pages after the pause menu is on screen.
        ui.set_progress(ProgressView {
            settings: SettingsPage::Picture,
            focus: Intent::PictureScope,
            ready: true,
            ..Default::default()
        });
        draw(&ui);
        let list = ElementHandle::find_by_element_id(&ui, "RoomPicture::scroll")
            .next()
            .unwrap();
        let row = button(&ui, label);
        let y = row.absolute_position().y - list.absolute_position().y;
        let height = list.size().height;
        // Leave up to the list's 4 px reveal margin for a row too
        // tall to fit. If it fits, include the value at the bottom.
        let visible = if row.size().height > height {
            height - 4.
        } else {
            row.size().height
        };
        assert!(y >= -1. && y + visible <= height + 1., "{label} at {y}");
        assert!(requests.borrow().is_empty());
        pause_command(&ui, MenuCommand::Activate);
        assert_eq!(requests.take(), [Intent::PictureScope]);
        ui.hide().unwrap();
    }
    slint::select_bundled_translation("").unwrap();
}

#[test]
fn a_paged_away_room_setting_needs_a_new_press() {
    testing_backend();
    let (ui, requests) = room_picture(crate::PictureScope::EveryGame, true);
    let first = "Picture settings · Every game";
    let list = "RoomPicture::scroll";
    within_list(&ui, list, first);
    let setting = button(&ui, first);
    let viewport = ElementHandle::find_by_element_id(&ui, list).next().unwrap();
    for _ in 0..4 {
        keystroke(&ui, Key::PageDown);
    }
    assert!(setting.absolute_position().y + setting.size().height < viewport.absolute_position().y);
    pause_command(&ui, MenuCommand::Activate);
    assert!(requests.borrow().is_empty());
    within_list(&ui, list, first);
    pause_command(&ui, MenuCommand::Activate);
    assert_eq!(requests.take(), [Intent::PictureScope]);
    pause_command(&ui, MenuCommand::ScrollDown);
    pause_command(&ui, MenuCommand::Activate);
    assert_eq!(requests.take(), [Intent::PictureSize]);
    pause_command(&ui, MenuCommand::TogglePause);
    assert_eq!(requests.take(), [Intent::Back]);
    ui.hide().unwrap();
}

#[test]
fn reach_disabled_room_values_when_the_scope_can_change() {
    testing_backend();
    for scope in [crate::PictureScope::EveryGame, crate::PictureScope::OwnKept] {
        let (ui, requests) = room_picture(scope, false);
        let first = "Picture settings · Every game";
        let last = "Soften flashing · Off";
        let list = "RoomPicture::scroll";
        let viewport = ElementHandle::find_by_element_id(&ui, list).next().unwrap();
        let setting = button(&ui, first);
        assert_eq!(setting.accessible_enabled(), Some(true));
        let offset = || setting.absolute_position().y - viewport.absolute_position().y;
        let start = offset();
        for _ in 0..48 {
            let y = offset();
            pause_command(&ui, MenuCommand::ScrollDown);
            if (y - offset()).abs() < 1. {
                break;
            }
            assert!(y > offset() && y - offset() < viewport.size().height);
        }
        within_list(&ui, list, last);
        assert_eq!(button(&ui, last).accessible_enabled(), Some(false));
        pause_command(&ui, MenuCommand::Activate);
        assert_eq!(requests.take(), [Intent::Back]);
        for _ in 0..48 {
            if offset() >= start - 1. {
                break;
            }
            let y = offset();
            pause_command(&ui, MenuCommand::ScrollUp);
            assert!(offset() > y && offset() - y < viewport.size().height);
        }
        // Reading can put the title above the setting back in view.
        // Selecting the setting from Back reveals the whole command.
        assert!(offset() >= start - 1.);
        pause_command(&ui, MenuCommand::Previous);
        within_list(&ui, list, first);
        pause_command(&ui, MenuCommand::Activate);
        assert_eq!(requests.take(), [Intent::PictureScope]);
        ui.hide().unwrap();
    }
}

#[test]
fn short_protection_advice_does_not_add_a_focus_stop() {
    testing_backend();
    let ui = AppWindow::new().unwrap();
    ui.window().set_size(LogicalSize::new(1060., 690.));
    ui.set_text_size(14.);
    ui.set_screen(Screen {
        paused: true,
        ..Default::default()
    });
    ui.set_progress(ProgressView {
        showing: true,
        ready: true,
        has_state: true,
        slot: 2,
        slots: 5,
        protected: true,
        saved: "2026-12-21 13:04".into(),
        undo: true,
        undo_save: true,
        copies: true,
        focus: Intent::StateSlot,
        ..Default::default()
    });
    let requests = show_paused_menu(&ui);
    let list = ElementHandle::find_by_element_id(&ui, "SessionPanel::scroll")
        .next()
        .unwrap();
    let slot = "State slot 2 of 5 · Saved 2026-12-21 13:04 · Protected";
    let row = button(&ui, slot);
    let load = button(&ui, "Load state");
    assert!(
        load.absolute_position().y + load.size().height - row.absolute_position().y
            <= list.size().height
    );
    pause_command(&ui, MenuCommand::ScrollDown);
    pause_command(&ui, MenuCommand::Activate);
    assert_eq!(requests.take(), [Intent::Load]);
    pause_command(&ui, MenuCommand::Next);
    wheel(&ui, &list, false, -1000.);
    draw(&ui);
    pause_command(&ui, MenuCommand::Previous);
    within_list(&ui, "SessionPanel::scroll", "Load state");
    pause_command(&ui, MenuCommand::ScrollUp);
    pause_command(&ui, MenuCommand::Activate);
    assert_eq!(requests.take(), [Intent::StateSlot]);
    ui.hide().unwrap();
}

#[test]
fn read_both_sides_of_a_protected_slot_before_choosing() {
    let ui = compact();
    app::menu::connect_typing(&ui);
    ui.set_screen(Screen {
        paused: true,
        ..Default::default()
    });
    let name = "Bridge ".to_owned() + &"A".repeat(33);
    ui.set_progress(ProgressView {
        showing: true,
        ready: true,
        has_state: true,
        slot: 2,
        slots: 5,
        name: name.clone().into(),
        protected: true,
        protection_unknown: true,
        saved: "2026-12-21 13:04".into(),
        focus: Intent::StateSlot,
        ..Default::default()
    });
    let requests = show_paused_menu(&ui);
    capture(&ui, "protected-slot");
    let list = ElementHandle::find_by_element_id(&ui, "SessionPanel::scroll")
        .next()
        .unwrap();
    let reason = "Pinch64 can’t read which states are protected, so it won’t replace this one until you stop protecting it.";
    let slot = format!("State slot 2 of 5 · {name} · Saved 2026-12-21 13:04 · Protected");
    let row = button(&ui, &slot);
    assert_eq!(row.accessible_description().as_deref(), Some(reason));
    let page = list.size().height;
    assert!(
        row.size().height > page,
        "exercise a slot taller than the list"
    );
    // The label, advice and disabled action must each enter the viewport
    // from top to bottom. Track the same row even when it scrolls away.
    for down in [true, false] {
        let target = button(&ui, if down { &slot } else { "Load state" });
        assert_eq!(target.accessible_enabled(), Some(true));
        let labels = [slot.as_str(), reason, "Replace state…"];
        let mut seen = [(false, false); 3];
        let mut ranges = Vec::new();
        for _ in 0..32 {
            let top = list.absolute_position().y;
            ranges.push(row.absolute_position().y - top);
            for (label, (first, last)) in labels.into_iter().zip(&mut seen) {
                // Slint excludes fully clipped elements from this search.
                if let Some(item) = ElementHandle::find_by_accessible_label(&ui, label).next() {
                    assert!(item.size().height > 0.);
                    if label == "Replace state…" {
                        assert_eq!(item.accessible_enabled(), Some(false));
                    }
                    let y = item.absolute_position().y - top;
                    let end = y + item.size().height;
                    *first |= (-1.0..page).contains(&y);
                    *last |= end > 0. && end <= page + 1.;
                }
            }
            if seen == [(true, true); 3] {
                break;
            }
            if down {
                pause_command(&ui, MenuCommand::ScrollDown)
            } else {
                keystroke(&ui, Key::UpArrow)
            }
        }
        assert_eq!(seen, [(true, true); 3], "down={down}, {ranges:?}");
        if down {
            capture(&ui, "protected-slot-reading");
        }
        assert!(
            ranges
                .windows(2)
                .all(|pair| (pair[1] - pair[0]).abs() < page)
        );
        assert!(requests.borrow().is_empty());
        // The hidden command must still have focus, and a first
        // activation only reveals it. A new press can now act.
        let y = target.absolute_position().y - list.absolute_position().y;
        assert!(
            y + target.size().height < 1. || y >= page - 1.,
            "expected distant command {down}, {y}, {ranges:?}"
        );
        pause_command(&ui, MenuCommand::Activate);
        assert!(
            requests.borrow().is_empty(),
            "unexpected command {:?} direction {down}",
            requests.borrow()
        );
        pause_command(&ui, MenuCommand::Activate);
        assert_eq!(
            requests.take(),
            [if down {
                Intent::StateSlot
            } else {
                Intent::Load
            }]
        );
        if down {
            pause_command(&ui, MenuCommand::Next);
            within_list(&ui, "SessionPanel::scroll", "Load state");
        }
    }
    pause_command(&ui, MenuCommand::Previous);
    assert!(button(&ui, &slot).absolute_position().y >= list.absolute_position().y - 1.);
    // Leaving the editor open need not prevent reading the slot above it.
    pause_command(&ui, MenuCommand::Next);
    pause_command(&ui, MenuCommand::Next);
    pause_command(&ui, MenuCommand::Activate);
    assert!(!ui.get_typing());
    within_list(&ui, "SessionPanel::scroll", "Name of this state");
    pause_command(&ui, MenuCommand::ScrollUp);
    within_list(&ui, "SessionPanel::scroll", "Load state");
    let load = button(&ui, "Load state");
    let y = load.absolute_position().y;
    keystroke(&ui, Key::PageUp);
    assert!(load.absolute_position().y > y);
    assert!(requests.borrow().is_empty());
    ui.hide().unwrap();
}

#[test]
fn home_offers_drops_only_while_available() {
    let ui = compact();
    ui.set_screen(Screen {
        home: true,
        ..Default::default()
    });
    ui.set_text_size(14.);
    ui.show().unwrap();
    for available in [false, true, false] {
        ui.set_accepts_drops(available);
        draw(&ui);
        let labels = |label: &str| ElementHandle::find_by_accessible_label(&ui, label).count();
        assert_eq!(labels("N64 games"), 1);
        assert_eq!(
            labels("Choose or drop a game, ZIP, 7z, BPS or cheat\u{a0}file."),
            usize::from(available)
        );
        assert_eq!(
            labels("Choose a game, ZIP, 7z, BPS or cheat\u{a0}file."),
            usize::from(!available)
        );
        within_list(&ui, "AppWindow::home", "Open game");
        if available {
            capture(&ui, "home-drop");
        }
    }
    capture(&ui, "home-picker");
    // One instruction can take an extra line. Registration and loss
    // must leave the same target under a press near the top edge.
    ui.set_text_size(16.);
    draw(&ui);
    let requests = Rc::new(RefCell::new(Vec::new()));
    let sent = requests.clone();
    ui.on_request(move |intent| sent.borrow_mut().push(intent));
    let open = button(&ui, "Open game");
    let top = open.absolute_position();
    // The instruction fits with Open game. Return to both, including
    // after a change in text size while the first action has focus.
    keystroke(&ui, Key::Backtab);
    within_list(&ui, "AppWindow::home", "Check for updates");
    keystroke(&ui, Key::Tab);
    assert_eq!(open.absolute_position(), top);
    ui.set_text_size(56.);
    draw(&ui);
    ui.set_text_size(16.);
    draw(&ui);
    assert_eq!(open.absolute_position(), top);
    let position = slint::LogicalPosition::new(top.x + open.size().width / 2., top.y + 6.);
    let button = slint::platform::PointerEventButton::Left;
    ui.window()
        .dispatch_event(WindowEvent::PointerMoved { position });
    for available in [true, false] {
        ui.window()
            .dispatch_event(WindowEvent::PointerPressed { position, button });
        ui.set_accepts_drops(available);
        draw(&ui);
        assert_eq!(open.absolute_position(), top);
        assert!(requests.borrow().is_empty());
        ui.window()
            .dispatch_event(WindowEvent::PointerReleased { position, button });
        assert_eq!(requests.take(), [Intent::OpenGame]);
    }
    ui.hide().unwrap();
}

#[test]
fn resizing_home_keeps_open_game_under_the_pointer() {
    let ui = compact();
    app::brand::connect(&ui, None);
    ui.set_screen(Screen {
        home: true,
        ..Default::default()
    });
    ui.set_text_size(14.);
    ui.set_accepts_drops(true);
    ui.show().unwrap();
    draw(&ui);
    let list = ElementHandle::find_by_element_id(&ui, "AppWindow::home")
        .next()
        .unwrap();
    let open = button(&ui, "Open game");
    let top = open.absolute_position();
    assert_eq!(list.size().width, 420.);
    let resize = |width, height| {
        ui.window().set_size(LogicalSize::new(width, height));
        draw(&ui);
        within_list(&ui, "AppWindow::home", "Open game");
    };
    // One more pixel used to restore the whole frame and move Open
    // game by more than a row, even when no label needed to wrap.
    for ((w, h), (next_w, next_h)) in [
        ((509., 400.), (510., 400.)),
        ((509., 499.), (510., 499.)),
        ((420., 499.), (420., 500.)),
        ((509., 499.), (509., 500.)),
        ((460., 600.), (461., 600.)),
        ((559., 600.), (560., 600.)),
    ] {
        resize(w, h);
        let width = list.size().width;
        let x = open.absolute_position().x + open.size().width / 2.;
        let y = open.absolute_position().y + open.size().height / 2.;
        resize(next_w, next_h);
        assert!(list.size().width >= width);
        let pos = open.absolute_position();
        assert!((pos.x..pos.x + open.size().width).contains(&x));
        assert!((pos.y..pos.y + open.size().height).contains(&y));
    }
    // When a second column fits, the right half becomes Game setup.
    // The shorter list should not jump down past the old row.
    resize(447., 600.);
    let y = open.absolute_position().y + open.size().height / 2.;
    resize(448., 600.);
    let after = open.absolute_position().y;
    assert!((after..after + open.size().height).contains(&y));
    resize(420., 400.);
    assert_eq!(open.absolute_position(), top);
    // Give both commands enough height. A label that needs more
    // than one column should get the full width before wrapping.
    ui.set_text_size(56.);
    resize(520., 860.);
    within_list(&ui, "AppWindow::home", "Game setup…");
    let setup = button(&ui, "Game setup…");
    assert!(open.absolute_position().y + open.size().height < setup.absolute_position().y);
    ui.hide().unwrap();
}

#[test]
fn read_file_hints_and_reveal_open_game_before_acting() {
    let ui = compact();
    ui.set_screen(Screen {
        home: true,
        ..Default::default()
    });
    ui.set_accepts_drops(true);
    ui.set_text_size(56.);
    let requests = Rc::new(RefCell::new(Vec::new()));
    let seen = requests.clone();
    ui.on_request(move |intent| seen.borrow_mut().push(intent));
    let weak = ui.as_weak();
    ui.on_move_focus(move |forward| app::menu::move_focus(&weak.unwrap(), forward));
    ui.show().unwrap();
    draw(&ui);
    let id = "AppWindow::home";
    let list = ElementHandle::find_by_element_id(&ui, id).next().unwrap();
    let row = button(&ui, "Open game");
    let offset = || row.absolute_position().y - list.absolute_position().y;
    let route = |command| {
        app::menu::navigate(&ui, Phase::Home, Pending::None, vec![command]);
        draw(&ui);
    };
    let title_visible = || {
        ElementHandle::find_by_accessible_label(&ui, "N64 games").any(|title| {
            let top = title.absolute_position().y - list.absolute_position().y;
            top >= -1. && top + title.size().height <= list.size().height + 1.
        })
    };
    // With the wider list, some fonts now leave part of the action
    // visible at 56 px. Also exercise a wholly hidden action.
    for (size, pad) in [(72., true), (72., false), (56., true), (56., false)] {
        ui.set_text_size(size);
        draw(&ui);
        within_list(&ui, id, "Open game");
        assert!(!title_visible());
        assert!(row.accessible_description().unwrap().contains("N64"));
        for _ in 0..10 {
            let start = offset();
            if pad {
                route(MenuCommand::ScrollUp);
            } else {
                keystroke(&ui, Key::UpArrow);
            }
            let moved = offset() - start;
            assert!(moved > 0. && moved < list.size().height);
            if title_visible() {
                break;
            }
        }
        assert!(title_visible());
        assert!(offset() + row.size().height > list.size().height + 1.);
        if size == 72. {
            assert!(offset() >= list.size().height);
        }
        // A first press on an offscreen target only reveals it.
        if pad {
            if size == 56. {
                capture(&ui, "home-file-hint");
            }
            route(MenuCommand::Activate);
            if size == 56. {
                capture(&ui, "home-open-return");
            }
        } else {
            keystroke(&ui, Key::Return);
        }
        assert!(requests.borrow().is_empty());
        within_list(&ui, id, "Open game");
    }
    route(MenuCommand::Activate);
    assert_eq!(requests.take(), [Intent::OpenGame]);
    route(MenuCommand::ScrollDown);
    route(MenuCommand::Activate);
    assert_eq!(requests.take(), [Intent::Setup]);
    ui.hide().unwrap();
}
