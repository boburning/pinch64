// SPDX-License-Identifier: GPL-3.0-or-later

//! The internal testing backend exercises generated elements and callbacks.
//! It has no native dialogs or presented pixels. Font metrics can differ by host.

mod archive_tests;
mod library_tests;
mod naming_tests;
mod pseudolocale_tests;
mod visibility_tests;

use super::*;
use i_slint_backend_testing::ElementHandle;
use slint::{LogicalSize, Model, ModelRc, StandardListViewItem, VecModel};

// Optional, local inspection of the actual rendered fixtures. Keep ordinary
// tests file-free and refuse to overwrite a previous comparison.
pub(super) fn capture(ui: &AppWindow, name: &str) {
    use image::{ExtendedColorType, ImageEncoder, codecs::png::PngEncoder};
    let Some(folder) = std::env::var_os("PINCH64_UI_CAPTURE_DIR").filter(|dir| !dir.is_empty())
    else {
        return;
    };
    let path = std::path::PathBuf::from(folder).join(format!("{name}.png"));
    let file = std::fs::File::create_new(&path)
        .unwrap_or_else(|e| panic!("create {}: {e}", path.display()));
    let image = ui.window().take_snapshot().unwrap();
    PngEncoder::new(file)
        .write_image(
            image.as_bytes(),
            image.width(),
            image.height(),
            ExtendedColorType::Rgba8,
        )
        .unwrap();
}

// The first pixel in each region is unmarked surface or button fill.
// Count a patch of contrasting ink, independent of its precise shape.
pub(super) fn has_ink(
    image: &slint::SharedPixelBuffer<slint::Rgba8Pixel>,
    x: usize,
    y: usize,
    width: usize,
    height: usize,
) -> bool {
    // WCAG relative luminance with the contrast ratio's 0.05 offset.
    let light = |pixel: &slint::Rgba8Pixel| {
        let [r, g, b] = [pixel.r, pixel.g, pixel.b].map(|c| {
            let s = f32::from(c) / 255.;
            if s <= 0.04045 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05
    };
    let mut pixels = image
        .as_slice()
        .chunks_exact(image.width() as usize)
        .skip(y)
        .take(height)
        .flat_map(|line| &line[x..x + width]);
    let background = light(pixels.next().unwrap());
    pixels
        .filter(|pixel| {
            let value = light(pixel);
            value.max(background) >= 3. * value.min(background)
        })
        .nth(7)
        .is_some()
}

// Outer sixths of a setting, left then right. Inset each sample
// beyond the focus stroke so a border cannot pass for a label.
pub(super) fn setting_edges(row: &ElementHandle) -> [[usize; 4]; 2] {
    let pos = row.absolute_position();
    let x = pos.x.round() as usize + 7;
    let y = pos.y.round() as usize + 7;
    let width = row.size().width as usize - 14;
    let height = row.size().height as usize - 14;
    let span = width / 6;
    [[x, y, span, height], [x + width - span, y, span, height]]
}

#[test]
fn movie_controls_and_recording_notice_fit_a_small_window() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    ui.window().set_size(LogicalSize::new(420., 400.));
    let requested = std::rc::Rc::new(std::cell::Cell::new(Intent::Quit));
    let log = requested.clone();
    ui.on_request(move |action| log.set(action));
    let paused = Screen {
        paused: true,
        can_resume: true,
        ..Default::default()
    };
    ui.set_screen(paused.clone());
    ui.set_progress(ProgressView {
        showing: true,
        focus: Intent::Movie,
        ..Default::default()
    });
    ui.show().unwrap();
    let settle =
        || i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(300));
    settle();
    inside(&ui, "Restart and record…");
    button(&ui, "Restart and record…").invoke_accessible_default_action();
    assert_eq!(requested.get(), Intent::Movie);
    let progress = ui.get_progress();
    ui.set_progress(ProgressView {
        question: Question::Record,
        programming: true,
        ready: true,
        ..progress.clone()
    });
    settle();
    let warning = button(&ui, "Cancel").accessible_description().unwrap();
    assert!(
        warning.contains("unfinished write") && warning.contains("copies private"),
        "{warning}"
    );
    ui.set_progress(progress);
    ui.set_screen(Screen {
        movie: MovieState::Recording,
        ..paused
    });
    settle();
    inside(&ui, "Stop recording");
    for full in [false, true] {
        ui.set_screen(Screen {
            playing: true,
            full,
            movie: MovieState::Recording,
            ..Default::default()
        });
        settle();
        let notice = ElementHandle::find_by_accessible_label(&ui, "Recording movie")
            .next()
            .unwrap();
        let origin = notice.absolute_position();
        assert!(origin.y >= 0. && origin.y + notice.size().height <= 400.);
        assert!(notice.size().height > 0. && notice.size().width <= 420.);
        ui.set_screen(Screen {
            playing: true,
            full,
            movie: MovieState::Full,
            ..Default::default()
        });
        settle();
        let error =
            ElementHandle::find_by_accessible_label(&ui, "Disk full. Movie save unconfirmed.")
                .next()
                .unwrap();
        assert!(error.size().height > 0. && error.absolute_position().y >= 0.);
    }
}

#[test]
fn movie_picker_and_pause_work_at_double_text_with_controller_and_keyboard() {
    use app::menu::navigate;
    use pinch64_player::{MenuCommand::*, Pending, Phase};
    use slint::platform::{Key, WindowEvent};

    visibility_tests::testing_backend();
    let ui = AppWindow::new().unwrap();
    ui.window().set_size(LogicalSize::new(420., 400.));
    ui.set_text_size(32.);
    let log = std::rc::Rc::new(std::cell::Cell::new(Intent::Quit));
    let events = log.clone();
    ui.on_request(move |action| events.set(action));
    let paused = Screen {
        paused: true,
        ..Default::default()
    };
    ui.set_screen(paused.clone());
    ui.set_progress(ProgressView {
        showing: true,
        focus: Intent::Watch,
        ..Default::default()
    });
    ui.show().unwrap();
    let settle =
        || i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(300));
    settle();
    inside(&ui, "Watch movie…");
    navigate(&ui, Phase::Paused, Pending::None, vec![Activate]);
    assert_eq!(log.get(), Intent::Watch);
    ui.set_screen(Screen {
        picking_movie: true,
        ..paused.clone()
    });
    settle();
    inside(&ui, "Back");
    assert_eq!(
        button(&ui, "Back").accessible_description().as_deref(),
        Some("No recordings found in the movies folder.")
    );
    navigate(&ui, Phase::Paused, Pending::None, vec![Activate]);
    assert_eq!(log.get(), Intent::Back);
    ui.set_screen(paused.clone());
    settle();
    ui.set_screen(Screen {
        picking_movie: true,
        movie_choice: 9999,
        more_movies: true,
        ..paused.clone()
    });
    settle();
    inside(&ui, "Play movie 9999");
    navigate(&ui, Phase::Paused, Pending::None, vec![Activate]);
    assert_eq!(log.get(), Intent::PlayMovie);
    navigate(&ui, Phase::Paused, Pending::None, vec![Next, Activate]);
    assert_eq!(log.get(), Intent::NextMovie);
    ui.set_screen(Screen {
        playing: true,
        full: true,
        movie: MovieState::Watching,
        movie_matched: 17999,
        movie_total: 18000,
        ..Default::default()
    });
    ui.set_progress(ProgressView::default());
    ui.invoke_focus_game();
    settle();
    assert!(ui.get_game_focused());
    let notice = ElementHandle::find_by_accessible_label(&ui, "Playing movie")
        .next()
        .unwrap();
    assert!(notice.size().height > 0. && notice.size().width <= 420.);
    let count = ElementHandle::find_by_accessible_label(&ui, "Requests checked: 17999 of 18000")
        .next()
        .unwrap();
    assert!(count.size().height > 0. && count.size().width <= 420.);
    navigate(&ui, Phase::Playing, Pending::None, vec![FrameAdvance]);
    assert_eq!(log.get(), Intent::Advance);
    ui.set_screen(Screen {
        fast_forward: true,
        speed: "2.5".into(),
        ..ui.get_screen()
    });
    settle();
    let check_header = |label: &str| {
        let mode = ElementHandle::find_by_accessible_label(&ui, label)
            .next()
            .unwrap();
        let count =
            ElementHandle::find_by_accessible_label(&ui, "Requests checked: 17999 of 18000")
                .next()
                .unwrap();
        assert!(
            mode.absolute_position().y + mode.size().height <= count.absolute_position().y + 1.
        );
    };
    check_header("Fast forward 2.5×");
    capture(&ui, "movie-fast");
    ui.set_screen(Screen {
        fast_forward: false,
        holding: true,
        held_blank: true,
        ..ui.get_screen()
    });
    settle();
    check_header("Frame advance. No field this step.");
    ui.window().dispatch_event(WindowEvent::KeyPressed {
        text: Key::Escape.into(),
    });
    ui.window().dispatch_event(WindowEvent::KeyReleased {
        text: Key::Escape.into(),
    });
    assert_eq!(log.get(), Intent::Pause);
    ui.set_advance_pad(0);
    ui.set_fast_pad(16);
    ui.set_advance_key("F12".into());
    ui.set_fast_key("F8".into());
    ui.set_screen(Screen {
        movie: MovieState::Watching,
        movie_matched: 17999,
        movie_total: 18000,
        ..paused.clone()
    });
    settle();
    inside(&ui, "Resume movie");
    inside(&ui, "Stop movie");
    check_header("Movie paused");
    capture(&ui, "movie-paused");
    navigate(&ui, Phase::Paused, Pending::None, vec![Next, Activate]);
    settle();
    inside(&ui, "Practice from here");
    assert_eq!(log.get(), Intent::Practice);
    let help = ElementHandle::find_by_accessible_label(&ui,
        "Frame advance  F12 / Back + Bottom face button\nFast forward  F8 / Back + Right trigger\nSome requests draw nothing.")
        .next().unwrap();
    assert!(help.size().height > 0.);
    navigate(&ui, Phase::Paused, Pending::None, vec![Next]);
    settle();
    for _ in 0..3 {
        if help.absolute_position().y + help.size().height <= 390. {
            break;
        }
        navigate(&ui, Phase::Paused, Pending::None, vec![ScrollDown]);
        settle();
    }
    capture(&ui, "movie-help");
    assert!(help.absolute_position().y + help.size().height <= 390.);
    navigate(&ui, Phase::Paused, Pending::None, vec![Activate]);
    assert_eq!(log.get(), Intent::StopMovie);
    ui.set_screen(Screen {
        playing: true,
        full: true,
        practicing: true,
        paused: false,
        ..ui.get_screen()
    });
    ui.invoke_focus_game();
    settle();
    assert!(
        ElementHandle::find_by_accessible_label(&ui, "Practice · Nothing is saved")
            .next()
            .is_some()
    );
    assert!(
        ElementHandle::find_by_accessible_label(
            &ui,
            "Offline · Saves, slots, rewind, cheats and recording are off"
        )
        .next()
        .is_some()
    );
    ui.set_screen(Screen {
        playing: false,
        paused: true,
        ..ui.get_screen()
    });
    settle();
    inside(&ui, "Resume practice");
    capture(&ui, "practice-paused");
    ui.set_screen(Screen {
        notice: ui.global::<PlayerMessages>().get_movie_refusal(),
        ..ui.get_screen()
    });
    settle();
    assert!(
        ElementHandle::find_by_accessible_label(&ui, "Choose Stop movie to return to your game.")
            .next()
            .is_some()
    );
    ui.set_screen(Screen {
        notice: Default::default(),
        ..ui.get_screen()
    });
    settle();
    navigate(&ui, Phase::Paused, Pending::None, vec![Next, Activate]);
    settle();
    inside(&ui, "Try again");
    assert_eq!(log.get(), Intent::Practice);
    navigate(&ui, Phase::Paused, Pending::None, vec![Next, Activate]);
    settle();
    inside(&ui, "Return to movie");
    assert_eq!(log.get(), Intent::ReturnToMovie);
    ui.set_screen(Screen {
        movie: MovieState::Differs,
        movie_number: 17999,
        ..paused
    });
    settle();
    let notice =
        ElementHandle::find_by_accessible_label(&ui, "Movie first differed at request 17999.")
            .next()
            .unwrap();
    assert!(notice.absolute_position().y >= 0. && notice.size().width <= 420.);
}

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
    assert!(
        origin.y + rect.height <= bounds.height + 1.,
        "{label} at {origin:?}, {rect:?} outside {bounds:?}"
    );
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
            ..Default::default()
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
        // Focus returns to this button, which says what happened.
        assert_eq!(
            button(ui, "Save report…").accessible_description().unwrap(),
            match step {
                ReportStep::NoSelection => "No file selected. Nothing saved.",
                ReportStep::Saved => "Report saved.",
                _ => "That file already exists. Choose a new name.",
            }
        );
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
    within_list(ui, &format!("{panel}::scroll"), label);
}

fn within_list(ui: &AppWindow, id: &str, label: &str) {
    let list = ElementHandle::find_by_element_id(ui, id)
        .next()
        .expect("visible list");
    let row = button(ui, label);
    let top = row.absolute_position().y - list.absolute_position().y;
    assert!(
        top >= -1. && top + row.size().height <= list.size().height + 1.,
        "{label} spans {top}..{} in a {} pixel scroll area",
        top + row.size().height,
        list.size().height
    );
}

// Use the real Home callbacks. A read-only guide shares the current
// bindings with the editor, never its permission to change them.
fn home_controls(ui: &AppWindow) {
    use slint::platform::{Key, WindowEvent};

    let press = |key: Key| {
        ui.window()
            .dispatch_event(WindowEvent::KeyPressed { text: key.into() })
    };
    let release = |key: Key| {
        ui.window()
            .dispatch_event(WindowEvent::KeyReleased { text: key.into() })
    };
    let status = ui.get_screen().status;
    button(ui, "Controls…").invoke_accessible_default_action();
    inside(ui, "Back");
    let guide = ui.get_keyboard();
    assert!(ui.get_showing_controls());
    assert_eq!(guide.keys.row_data(19).unwrap(), "Tab");
    assert_eq!(guide.keys.row_data(20).unwrap(), "F8");
    assert!(
        ElementHandle::find_by_accessible_label(ui, "Reset all keys")
            .next()
            .is_none()
    );
    for action in [KeyboardAction::Choose, KeyboardAction::Reset] {
        ui.invoke_keyboard_action(action, 0, guide.key.clone());
    }
    // The keys change on a page of their own, which leads back to the guide.
    button(ui, "Change keys…").invoke_accessible_default_action();
    let editor = ui.get_keyboard();
    assert!(editor.showing && !editor.controls);
    inside(ui, "Reset all keys");
    ui.invoke_keyboard_action(KeyboardAction::Choose, 8, editor.key);
    button(ui, "Cancel").invoke_accessible_default_action();
    button(ui, "Done").invoke_accessible_default_action();
    assert!(ui.get_showing_controls());
    inside(ui, "Back");
    // The button that led there has the focus again.
    press(Key::Return);
    release(Key::Return);
    assert!(!ui.get_showing_controls() && ui.get_keyboard().showing);
    inside(ui, "Done");
    button(ui, "Done").invoke_accessible_default_action();
    button(ui, "Back").invoke_accessible_default_action();
    inside(ui, "Controls…");
    button(ui, "Controls…").invoke_accessible_default_action();
    inside(ui, "Back");
    let guide = ui.get_keyboard();
    ui.invoke_request(Intent::OpenGame);
    ui.invoke_request(Intent::Keyboard);
    ui.invoke_report_action(ReportAction::Show, "".into());
    assert_eq!(ui.get_keyboard(), guide);
    assert_eq!(ui.get_report().step, ReportStep::Closed);

    // Esc while holding Space must not reopen the guide on release.
    press(Key::Space);
    press(Key::Escape);
    release(Key::Escape);
    inside(ui, "Controls…");
    release(Key::Space);
    assert!(!ui.get_keyboard().showing);
    assert_eq!(ui.get_screen().status, status);
    // The newly focused Controls button can still be scrolling into view.
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(320));
    press(Key::Return);
    assert!(!ui.get_keyboard().showing);
    release(Key::Return);
    inside(ui, "Back");
    ui.invoke_keyboard_action(KeyboardAction::Back, 0, guide.key);
    assert!(
        ui.get_showing_controls(),
        "stale Back dismissed a new visit"
    );
    button(ui, "Back").invoke_accessible_default_action();
    inside(ui, "Controls…");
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
            "<>v^TGFHXCASZIKJL\rD"
                .chars()
                .map(|k| k.to_string())
                .chain(["Tab", "F8", "F2", "F1", "F9", "F10", "F11", "F7", "F3"].map(String::from))
                .map(slint::SharedString::from)
                .collect::<Vec<_>>(),
        )),
        ..Default::default()
    };
    ui.set_keyboard(editor.clone());
    inside(ui, "Done");
    inside(ui, "Reset all keys");
    inside(ui, "Stick left · Left");
    // One-handed layouts, above the keys, replace every game key at once.
    for (label, action, status, message) in [
        (
            "Left-hand keys",
            KeyboardAction::LeftHand,
            KeyboardStatus::LeftHand,
            "the stick on W A S D",
        ),
        (
            "Right-hand keys",
            KeyboardAction::RightHand,
            KeyboardStatus::RightHand,
            "the stick on I J K L",
        ),
    ] {
        let layout = button(ui, label);
        assert!(
            layout
                .accessible_description()
                .unwrap()
                .contains("within reach")
        );
        layout.invoke_accessible_default_action();
        assert_eq!(last.take(), Some((action, 0)));
        editor.status = status;
        ui.set_keyboard(editor.clone());
        assert!(layout.accessible_description().unwrap().contains(message));
        editor.status = KeyboardStatus::Ready;
        ui.set_keyboard(editor.clone());
    }
    editor.capture = 9;
    ui.set_keyboard(editor.clone());
    assert_eq!(
        button(ui, "Left-hand keys").accessible_enabled(),
        Some(false)
    );
    editor.capture = 0;
    ui.set_keyboard(editor.clone());
    let settle =
        || i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(30));
    for _ in 0..11 {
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
    route(vec![Next]);
    settle();
    within_scroll(ui, "KeyboardPanel", "Half tilt · D");
    // The speed keys follow the game controls and take other keys.
    route(vec![Next]);
    settle();
    within_scroll(ui, "KeyboardPanel", "Fast-forward · Tab");
    inside(ui, "Slow motion · F8");
    route(vec![Activate]);
    assert_eq!(last.take(), Some((KeyboardAction::Choose, 19)));
    editor.capture = 20;
    ui.set_keyboard(editor.clone());
    inside(ui, "Cancel");
    let prompt = button(ui, "Cancel").accessible_description().unwrap();
    assert!(prompt.contains("F1 to F12") && prompt.contains("for Fast-forward."));
    editor.capture = 0;
    editor.status = KeyboardStatus::Ready;
    ui.set_keyboard(editor.clone());
    // Ordinary navigation should not add empty live regions to the tree.
    let announcements = || {
        ElementHandle::find_by_element_type_name(ui, "KeyboardPanel")
            .next()
            .unwrap()
            .query_descendants()
            .match_predicate(|e| e.accessible_live_region().is_some())
            .find_all()
    };
    assert!(announcements().is_empty());
    // Announce each result once. Leaving the editor after a change
    // should not read that message a second time.
    for (status, source, message) in [
        (
            KeyboardStatus::SpeedUnreadable,
            "Fast-forward · Tab",
            "speed keys can’t change",
        ),
        (
            KeyboardStatus::Taken,
            "Fast-forward · Tab",
            "A hotkey has that key",
        ),
        (
            KeyboardStatus::SpeedFailed,
            "Reset all keys",
            "Game keys restored. Couldn’t save the speed keys or hotkeys. Check the profile folder.",
        ),
    ] {
        button(ui, source).invoke_accessible_default_action();
        editor.status = status;
        ui.set_keyboard(editor.clone());
        let description = button(ui, source).accessible_description().unwrap();
        assert!(
            button(ui, "Done")
                .accessible_description()
                .unwrap_or_default()
                .is_empty()
        );
        let spoken = || {
            announcements()
                .into_iter()
                .filter(|e| {
                    e.accessible_live_region()
                        == Some(i_slint_backend_testing::AccessibleLiveness::Polite)
                })
                .map(|e| e.accessible_label().unwrap())
                .collect::<Vec<_>>()
        };
        if status == KeyboardStatus::SpeedFailed {
            // Keep Reset's scope on the button. Report the partial save
            // separately so a reader cannot cache it as the next hint.
            assert_eq!(
                description,
                "Resets game keys, speed keys and hotkeys for this profile."
            );
            assert_eq!(spoken(), [message]);
        } else {
            assert!(description.contains(message));
            assert!(spoken().is_empty());
        }
        if status == KeyboardStatus::SpeedUnreadable {
            for _ in 0..2 {
                button(ui, source).invoke_accessible_default_action();
                let result = spoken();
                assert_eq!(result.len(), 1);
                assert!(result[0].contains(message));
            }
        }
    }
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
    // Closing the editor returns focus to the same entry, even when
    // it starts below the visible part of the compact pause menu.
    ui.set_keyboard(KeyboardView {
        return_focus: true,
        ..Default::default()
    });
    let _ = ElementHandle::find_by_element_id(ui, "SessionPanel::scroll")
        .next()
        .expect("pause menu restored")
        .size();
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(320));
    within_scroll(ui, "SessionPanel", "Keyboard…");
    ui.set_keyboard(KeyboardView::default());
}

fn speed_controls(ui: &AppWindow, requested: &std::cell::Cell<Intent>) {
    let original = ui.get_screen();
    // Show the whole pause menu: rows scrolled out of view are not found.
    let size = ui.window().size();
    ui.window().set_size(LogicalSize::new(1040., 1400.));
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(80));
    ui.set_screen(Screen {
        fast_limit: 0,
        slow_speed: 50,
        speed_editable: true,
        display_editable: true,
        ..original.clone()
    });
    let page = ui.get_progress();
    ui.set_progress(ProgressView {
        settings: crate::SettingsPage::Speed,
        ..page.clone()
    });
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(80));
    button(ui, "Fast-forward limit · Unlimited").invoke_accessible_default_action();
    assert_eq!(requested.get(), Intent::FastLimit);
    button(ui, "Slow-motion speed · 50%").invoke_accessible_default_action();
    assert_eq!(requested.get(), Intent::SlowSpeed);
    button(ui, "Fast-forward sound · Muted").invoke_accessible_default_action();
    assert_eq!(requested.get(), Intent::FastAudio);
    ui.set_screen(Screen {
        fast_limit: 300,
        slow_speed: 25,
        fast_audio: true,
        speed_editable: false,
        ..original.clone()
    });
    for label in [
        "Fast-forward limit · 300%",
        "Slow-motion speed · 25%",
        "Fast-forward sound · On",
    ] {
        assert_eq!(button(ui, label).accessible_enabled(), Some(false));
    }
    ui.set_progress(page);
    ui.set_screen(original);
    ui.window().set_size(size);
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(80));
}

fn tap_key(ui: &AppWindow, key: slint::platform::Key) {
    use slint::platform::WindowEvent;
    ui.window()
        .dispatch_event(WindowEvent::KeyPressed { text: key.into() });
    ui.window()
        .dispatch_event(WindowEvent::KeyReleased { text: key.into() });
}

// Exercise synthetic device states in a window without the desktop timer.
// Advancing mock time in a connected window can replace them with real SDL data.
fn home_gamepads() {
    let ui = &AppWindow::new().unwrap();
    ui.window().set_size(LogicalSize::new(420., 400.));
    ui.set_screen(Screen {
        home: true,
        ..Default::default()
    });
    ui.show().unwrap();
    let before = GamepadView {
        showing: true,
        home: true,
        key: "1".into(),
        focus_row: -1,
        reconnect: -1,
        selected: -1,
        commands: [GamepadCommand {
            key: "1".into(),
            action: GamepadAction::TogglePause,
            index: 0,
        }]
        .into(),
        ..Default::default()
    };
    let none = "No gamepad found. Connect one and it appears here.";
    let tilt = "Tilt a left stick to identify its gamepad.";
    let shown = |label: &str| {
        ElementHandle::find_by_accessible_label(ui, label)
            .next()
            .is_some()
    };
    let draw = |names: [Option<&str>; 4]| {
        ui.set_gamepads(GamepadView {
            devices: names
                .map(|name| GamepadDevice {
                    connected: name.is_some(),
                    name: name.unwrap_or_default().into(),
                    ..Default::default()
                })
                .into(),
            ..before.clone()
        });
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(100));
    };
    draw([None; 4]);
    assert!(shown(none));
    assert!(!shown(tilt));
    let adapter = "Plain adapter is connected, but Pinch64 doesn’t know its buttons yet. If it has a mode switch, try another position first. Otherwise set it up here.";
    let unnamed = "A controller is connected, but Pinch64 doesn’t know its buttons yet. If it has a mode switch, try another position first. Otherwise set it up here.";
    assert!(!shown(adapter));
    ui.set_gamepads(GamepadView {
        unknown: ["Plain adapter".into(), "".into()].into(),
        ..ui.get_gamepads()
    });
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(100));
    assert!(shown(adapter) && shown(unnamed));
    assert!(!shown(none));
    // Without a usable layout file, nothing offers a setup.
    ui.set_gamepads(GamepadView {
        layout_warning: true,
        ..ui.get_gamepads()
    });
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(100));
    assert!(!shown(adapter));
    assert!(shown(
        "Controllers you set up can’t be used. Check controllers.bin in the profile folder."
    ));
    // A setup asks for one control at a time.
    let asks = |control, held, used, not_stick| {
        ui.set_gamepads(GamepadView {
            page: GamepadPage::Setup,
            setup_name: "Plain adapter".into(),
            setup_control: control,
            setup_held: held,
            setup_used: used,
            setup_not_stick: not_stick,
            layout_warning: false,
            ..before.clone()
        });
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(100));
    };
    asks(6, false, 0, false);
    assert!(shown("Set up Plain adapter"));
    assert!(shown("Press the button for C up."));
    assert!(shown("That already gives A. Use another one or skip this."));
    inside(ui, "Cancel");
    asks(6, true, -1, false);
    assert!(shown("Now let go."));
    assert!(shown("7 of 17"));
    asks(15, false, -1, true);
    assert!(shown("Push the stick all the way up."));
    assert!(shown("That isn’t a stick. Push the stick or skip this."));
    asks(16, false, -1, false);
    assert!(shown("Press a button that should open the pause menu."));
    draw([Some("Pad A"), None, Some(""), None]);
    assert!(shown("Controller 1 · Keyboard + Pad A"));
    assert!(shown("Controller 3 · Gamepad"));
    assert!(shown(tilt));
    inside(ui, "Pause on disconnect · Off");
    assert!(!shown(none));
    assert!(!shown("Controller 2 · No gamepad"));
    let moved = "Left stick moved on controller 3.";
    assert!(!shown(moved));
    ui.set_gamepads(GamepadView {
        moved_count: 1,
        moved_ports: "3".into(),
        ..ui.get_gamepads()
    });
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(100));
    assert!(shown(moved));
    ui.hide().unwrap();
}

fn gamepad_controls(ui: &AppWindow) {
    use slint::platform::{Key, WindowEvent};
    let tap = |key| tap_key(ui, key);
    // Read attached devices before capturing a command. The real handler
    // polls again on activation and rejects commands from an earlier layout.
    ui.invoke_observe(true);
    inside(ui, "Gamepads…");
    button(ui, "Gamepads…").invoke_accessible_default_action();
    assert_eq!(ui.get_gamepads().page, GamepadPage::Home);
    inside(ui, "Close");
    assert!(
        ElementHandle::find_by_accessible_label(ui, "Open game")
            .next()
            .is_none()
    );
    // With no devices the two actions must fit without scrolling. Attached
    // devices can push the last action below the viewport on either visit.
    let toggle_in_view = |label| {
        inside(ui, label);
        within_scroll(ui, "GamepadPanel", label);
    };
    let page = ui.get_gamepads();
    let commands = page.commands;
    if !page.devices.iter().any(|d| d.connected) && page.unknown.row_count() == 0 {
        assert_eq!(commands.row_count(), 2);
        toggle_in_view("Pause on disconnect · Off");
    }
    assert_eq!(commands.row_data(0).unwrap().action, GamepadAction::Edit);
    let stale = commands.row_data(commands.row_count() - 1).unwrap();
    assert_eq!(stale.action, GamepadAction::TogglePause);
    for _ in 0..commands.row_count() {
        tap(Key::Tab);
    }
    toggle_in_view("Pause on disconnect · Off");
    let active = |state| window_activation(ui, state);
    let down = || {
        ui.window().dispatch_event(WindowEvent::KeyPressed {
            text: Key::Return.into(),
        })
    };
    let up = || {
        ui.window().dispatch_event(WindowEvent::KeyReleased {
            text: Key::Return.into(),
        })
    };
    active(true);
    // A release after losing focus must not act, whether or not the
    // platform forwards it. The first fresh tap should still work.
    down();
    active(false);
    active(true);
    up();
    assert!(!ui.get_gamepads().pause_on_disconnect);
    down();
    active(false);
    active(true);
    down();
    inside(ui, "Pause on disconnect · Off");
    up();
    inside(ui, "Pause on disconnect · On");
    ui.invoke_gamepad_command(stale);
    assert!(ui.get_gamepads().pause_on_disconnect);
    tap(Key::Escape);
    assert!(!ui.get_gamepads().showing);
    inside(ui, "Gamepads…");
    tap(Key::Return);
    if ui.get_gamepads().commands.row_count() > 2 {
        tap(Key::Backtab);
    }
    toggle_in_view("Pause on disconnect · On");
    button(ui, "Pause on disconnect · On").invoke_accessible_default_action();
    toggle_in_view("Pause on disconnect · Off");
    button(ui, "Close").invoke_accessible_default_action();
    inside(ui, "Open game");
}

fn unreadable_defaults(profile: &std::path::Path) {
    assert!(!profile.exists());
    std::fs::create_dir(profile).unwrap();
    let path = profile.join("setup.bin");
    std::fs::write(&path, b"broken defaults").unwrap();
    let ui = AppWindow::new().unwrap();
    let app = app::Desktop::connect(
        &ui,
        Startup {
            profile: profile.into(),
            brand: None,
            game: None,
            portable: false,
            exit_after_game: false,
            fullscreen: false,
            add_on: None,
        },
    )
    .unwrap();
    ui.window().set_size(LogicalSize::new(420., 400.));
    ui.show().unwrap();
    button(&ui, "Game setup…").invoke_accessible_default_action();
    inside(&ui, "Done");
    let check = || {
        let warning = button(&ui, "Done").accessible_description().unwrap();
        assert!(warning.contains("Couldn’t read the defaults."), "{warning}");
        assert!(!warning.contains("Save as defaults"));
        assert!(!ui.get_setup().readable);
        let key = ui.get_setup().key;
        ui.invoke_setup_action(SetupAction::Save, 0, SetupChoice::Auto, key.clone());
        assert_eq!(ui.get_setup().key, key);
    };
    check();
    ui.invoke_setup_action(SetupAction::Pause, 0, SetupChoice::Auto, ui.get_setup().key);
    assert!(ui.get_setup().pause_on_disconnect);
    check();
    // A disabled button is skipped by Tab. Scroll until the whole row
    // is visible, independently of the launch options below it.
    let list = ElementHandle::find_by_element_id(&ui, "SetupPanel::scroll")
        .next()
        .unwrap();
    let start = list.absolute_position();
    for _ in 0..30 {
        if let Some(row) = ElementHandle::find_by_accessible_label(&ui, "Save as defaults").next() {
            let top = row.absolute_position().y - start.y;
            if top >= 0. && top + row.size().height <= list.size().height {
                break;
            }
        }
        ui.window()
            .dispatch_event(slint::platform::WindowEvent::PointerScrolled {
                position: slint::LogicalPosition::new(start.x + 12., start.y + 16.),
                delta_x: 0.,
                delta_y: -60.,
            });
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(320));
    }
    within_scroll(&ui, "SetupPanel", "Save as defaults");
    inside(&ui, "Save as defaults");
    assert_eq!(
        button(&ui, "Save as defaults").accessible_enabled(),
        Some(false)
    );
    app::Desktop::finish(app).unwrap();
    ui.hide().unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"broken defaults");
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(profile).unwrap();
}

// A fast worker can finish before the first observation after Create.
// In that case Back has never been disabled, and the focused row vanishes.
#[test]
fn keyboard_can_leave_an_immediate_card_receipt() {
    use slint::platform::{Key, WindowEvent};

    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    ui.window().set_size(LogicalSize::new(420., 400.));
    ui.set_screen(Screen {
        home: true,
        ..Default::default()
    });
    ui.set_setup(SetupView {
        key: "1".into(),
        page: SetupPage::Cards,
        focus: SetupAction::Back,
        ..Default::default()
    });
    let weak = ui.as_weak();
    ui.on_setup_action(move |action, _, _, key| {
        let ui = weak.unwrap();
        let mut view = ui.get_setup();
        assert_eq!(key, view.key);
        match action {
            SetupAction::CreateCard => {
                view.key = "2".into();
                view.receipt.status = CardStatus::Created;
                view.receipt.number = 1;
            }
            SetupAction::Back => view.page = SetupPage::Overview,
            other => panic!("{other:?}"),
        }
        ui.set_setup(view);
    });
    let settle =
        || i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(320));
    let tap = |key: Key| {
        ui.window()
            .dispatch_event(WindowEvent::KeyPressed { text: key.into() });
        ui.window()
            .dispatch_event(WindowEvent::KeyReleased { text: key.into() });
        settle();
    };
    ui.show().unwrap();
    settle();
    tap(Key::Backtab);
    tap(Key::Backtab);
    tap(Key::Return);
    assert_eq!(ui.get_setup().receipt.status, CardStatus::Created);
    inside(&ui, "Back");
    tap(Key::Return);
    assert_eq!(ui.get_setup().page, SetupPage::Overview);
    ui.hide().unwrap();
}

fn setup_controls(ui: &AppWindow, profile: &std::path::Path) {
    use SetupAction as Act;
    use SetupChoice as Choice;
    use SetupPage as Page;
    use slint::platform::{Key, WindowEvent};
    let settle =
        || i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(320));
    let tap = |key: Key| {
        ui.window()
            .dispatch_event(WindowEvent::KeyPressed { text: key.into() });
        ui.window()
            .dispatch_event(WindowEvent::KeyReleased { text: key.into() });
        settle();
    };
    let hold = |label: &str| {
        inside(ui, label);
        let control = button(ui, label);
        let origin = control.absolute_position();
        let position = slint::LogicalPosition::new(
            origin.x + control.size().width / 2.,
            origin.y + control.size().height / 2.,
        );
        let left = slint::platform::PointerEventButton::Left;
        ui.window()
            .dispatch_event(WindowEvent::PointerMoved { position });
        ui.window().dispatch_event(WindowEvent::PointerPressed {
            position,
            button: left,
        });
        settle();
        WindowEvent::PointerReleased {
            position,
            button: left,
        }
    };
    let setup = profile.join("setup.bin");
    let action = |kind, port, value| {
        ui.invoke_setup_action(kind, port, value, ui.get_setup().key);
        // This backend doesn't dispatch the worker wake automatically.
        let start = std::time::Instant::now();
        while ui.get_setup().status == SetupStatus::Saving {
            assert!(start.elapsed() < std::time::Duration::from_secs(30));
            ui.invoke_observe(false);
            std::thread::yield_now();
        }
        inside(
            ui,
            if ui.get_setup().page == Page::Overview {
                "Done"
            } else {
                "Back"
            },
        );
        settle();
    };
    // Simulate Cancel with either order of window activation and the
    // chooser reply. The testing backend reports PickerFailed on a real
    // retry, so a fresh key must reach the same action without a Tab first.
    let cancel_and_retry = |label: &str, intent| {
        for (active_first, key) in [(false, Key::Space), (true, Key::Return)] {
            let shown = ui.get_setup();
            let choose = |status| {
                ui.set_setup(SetupView {
                    status,
                    focus: intent,
                    ..shown.clone()
                });
                settle();
            };
            window_activation(ui, false);
            choose(SetupStatus::Choosing);
            if active_first {
                window_activation(ui, true);
            }
            choose(SetupStatus::Ready);
            if !active_first {
                window_activation(ui, true);
                settle();
            }
            within_scroll(ui, "SetupPanel", label);
            tap(key);
            let retry = ui.get_setup();
            assert_eq!(retry.status, SetupStatus::PickerFailed, "{label}, {key:?}");
            assert_eq!(retry.focus, intent);
            assert_eq!(retry.page, shown.page);
            assert_ne!(retry.key, shown.key);
        }
    };
    button(ui, "Game setup…").invoke_accessible_default_action();
    inside(ui, "Done");
    inside(ui, "Console memory · Auto");
    // There is no native chooser on this backend. All six controls
    // must report that failure and stay on Home without starting a game.
    let stale = ui.get_setup().key;
    settle();
    tap(Key::Backtab);
    within_scroll(ui, "SetupPanel", "Open profile folder");
    for (label, intent, hint) in [
        ("Open buffered…", Act::OpenBuffered, "homebrew"),
        ("Open paused…", Act::OpenPaused, "copy saves"),
        (
            "Open with cheats…",
            Act::OpenCheats,
            "own copy of your saves",
        ),
        (
            "Open with a patch…",
            Act::OpenPatched,
            "its own cartridge save",
        ),
        ("Restore previous card…", Act::RestoreCard, "whole card"),
        (
            "Import cartridge save…",
            Act::ImportSave,
            "choose its patch",
        ),
    ] {
        tap(Key::Backtab);
        within_scroll(ui, "SetupPanel", label);
        assert!(
            button(ui, label)
                .accessible_description()
                .unwrap()
                .contains(hint)
        );
        cancel_and_retry(label, intent);
        // A held Enter must never repeat into the native chooser.
        // Moving focus away and back disarms the original press.
        let before = ui.get_setup();
        let press = |text| ui.window().dispatch_event(WindowEvent::KeyPressed { text });
        let release = |text| {
            ui.window()
                .dispatch_event(WindowEvent::KeyReleased { text })
        };
        let unchanged = || {
            settle();
            assert_eq!(ui.get_setup().status, before.status);
            assert_eq!(ui.get_setup().key, before.key);
            assert!(!ui.get_screen().modal);
        };
        press(Key::Return.into());
        unchanged();
        tap(Key::Tab);
        tap(Key::Backtab);
        ui.window().dispatch_event(WindowEvent::KeyPressRepeated {
            text: Key::Return.into(),
        });
        release(Key::Return.into());
        unchanged();
        // Hold an action from a retired projection. Restoring the current
        // view before release must not turn it into a new launch.
        ui.set_setup(SetupView {
            key: "retired".into(),
            ..before.clone()
        });
        press(Key::Return.into());
        ui.set_setup(before.clone());
        release(Key::Return.into());
        unchanged();
        press(Key::Control.into());
        tap(Key::Return);
        release(Key::Control.into());
        unchanged();
        let key = if intent == Act::OpenPaused {
            Key::Return.into()
        } else {
            slint::SharedString::from(" ")
        };
        press(key.clone());
        ui.window()
            .dispatch_event(WindowEvent::KeyPressRepeated { text: key.clone() });
        unchanged();
        release(key);
        settle();
        let after = ui.get_setup();
        assert_ne!(after.key, before.key);
        assert_eq!(after.focus, intent);
        assert_eq!(after.status, SetupStatus::PickerFailed);
        assert_eq!(after.page, Page::Overview);
        assert!(ui.get_screen().home && !ui.get_screen().modal);
        ui.invoke_setup_action(intent, 0, Choice::Auto, stale.clone());
        assert_eq!(ui.get_setup().key, after.key);
    }
    for _ in 0..7 {
        tap(Key::Tab);
    }
    // A mouse click leaves focus on Done. Slint then scrolls to the chosen
    // row itself, even if the list was scrolled behind the chooser.
    let shown = ui.get_setup();
    let choose = |status| {
        ui.set_setup(SetupView {
            status,
            focus: Act::RestoreCard,
            ..shown.clone()
        });
        settle();
    };
    ui.window()
        .dispatch_event(WindowEvent::WindowActiveChanged(false));
    choose(SetupStatus::Choosing);
    let size = ui.window().size();
    ui.window().dispatch_event(WindowEvent::PointerScrolled {
        position: slint::LogicalPosition::new(size.width as f32 / 2., size.height as f32 / 2.),
        delta_x: 0.,
        delta_y: 4000.,
    });
    settle();
    choose(SetupStatus::Ready);
    ui.window()
        .dispatch_event(WindowEvent::WindowActiveChanged(true));
    settle();
    within_scroll(ui, "SetupPanel", "Restore previous card…");
    ui.set_setup(shown);
    settle();
    for _ in 0..6 {
        tap(Key::Tab);
    }
    assert!(!profile.exists());
    // Default focus goes to Done. A delayed callback should fail on a
    // different page and on the same overview after a window-only edit.
    let first = ui.get_setup().key;
    settle();
    tap(Key::Tab);
    tap(Key::Return);
    assert_eq!(ui.get_setup().page, Page::Memory);
    inside(ui, "Back");
    ElementHandle::find_by_accessible_label(ui, "Console memory")
        .next()
        .expect("a picker error must not replace the new page title");
    ui.invoke_setup_action(Act::Choose, 0, Choice::Auto, first.clone());
    ui.invoke_request(Intent::OpenGame);
    ui.invoke_report_action(ReportAction::Show, "".into());
    assert_eq!(ui.get_setup().page, Page::Memory);
    assert_eq!(ui.get_report().step, ReportStep::Closed);
    // Back and Done occupy the same spot across a page change.
    let release = hold("Back");
    tap(Key::Escape);
    ui.window().dispatch_event(release);
    settle();
    assert_eq!(ui.get_setup().page, Page::Overview);
    let release = hold("Done");
    button(ui, "Console memory · Auto").invoke_accessible_default_action();
    settle();
    ui.window().dispatch_event(release);
    settle();
    assert_eq!(ui.get_setup().page, Page::Memory);
    button(ui, "Standard (4 MB)").invoke_accessible_default_action();
    inside(ui, "Done");
    settle();
    within_scroll(ui, "SetupPanel", "Console memory · Standard (4 MB)");
    // Consecutive keyboard moves must not run past the focused row.
    for port in 1..=4 {
        for control in ["Controller", "Pak"] {
            tap(Key::Tab);
            within_scroll(ui, "SetupPanel", &format!("{control} {port} · Auto"));
        }
    }
    let second = ui.get_setup().key;
    assert_ne!(second, first);
    ui.invoke_setup_action(Act::Save, 0, Choice::Auto, first);
    assert_eq!(ui.get_setup().key, second);
    assert_eq!(ui.get_setup().status, SetupStatus::Changed);
    action(Act::Accessory, 3, Choice::Auto);
    let old = ui.get_setup().key;
    action(Act::Back, 0, Choice::Auto);
    action(Act::Accessory, 3, Choice::Auto);
    ui.invoke_setup_action(Act::Choose, 3, Choice::Controller, old);
    assert_eq!(ui.get_setup().page, Page::Accessory);
    inside(ui, "Back");
    action(Act::Choose, 3, Choice::Rumble);
    inside(ui, "Done");
    settle();
    within_scroll(ui, "SetupPanel", "Pak 4 · Rumble Pak");
    // A Transfer Pak is a Home choice for the next game. Without a native
    // chooser, asking for a Game Boy cartridge fails and stays on the page.
    action(Act::Accessory, 2, Choice::Auto);
    let cartridge = "Transfer Pak with a Game Boy cartridge…";
    let compact = ui.window().size();
    // Both choices can start below the compact viewport. The cartridge
    // picker is the last choice before Back.
    tap(Key::Backtab);
    inside(ui, cartridge);
    within_scroll(ui, "SetupPanel", cartridge);
    assert!(
        button(ui, cartridge)
            .accessible_description()
            .unwrap()
            .contains("Game Boy Color ROM")
    );
    let check_picker_failure = || {
        let setup = ui.get_setup();
        assert_eq!(setup.status, SetupStatus::PickerFailed);
        assert_eq!(setup.page, Page::Accessory);
        assert_eq!(setup.focus, Act::GameBoy);
    };
    cancel_and_retry(cartridge, Act::GameBoy);
    tap(Key::Return);
    check_picker_failure();
    let shown = |label: &str| {
        ElementHandle::find_by_accessible_label(ui, label)
            .next()
            .is_some()
    };
    assert!(shown("File picker unavailable"));
    // Up Arrow scrolls half a viewport and moves focus to Back.
    tap(Key::UpArrow);
    tap(Key::UpArrow);
    assert!(shown("Couldn’t open the file chooser. Try again."));
    // Back returns to the Pak row for this port.
    tap(Key::Return);
    assert_eq!(ui.get_setup().page, Page::Overview);
    assert_eq!(ui.get_setup().status, SetupStatus::Ready);
    assert_eq!(ui.get_setup().focus, Act::Accessory);
    assert_eq!(ui.get_setup().port, 2);
    within_scroll(ui, "SetupPanel", "Pak 3 · Auto");
    // Reopen the focused row and retry through the accessible action.
    tap(Key::Return);
    assert_eq!(ui.get_setup().page, Page::Accessory);
    assert_eq!(ui.get_setup().port, 2);
    inside(ui, "Back");
    ui.window().set_size(LogicalSize::new(1100., 1030.));
    settle();
    button(ui, cartridge).invoke_accessible_default_action();
    settle();
    ui.window().set_size(compact);
    settle();
    check_picker_failure();
    // Start from Back again regardless of the accessible action's focus.
    tap(Key::UpArrow);
    tap(Key::Backtab);
    tap(Key::Backtab);
    let mouse = "N64 Mouse";
    inside(ui, mouse);
    within_scroll(ui, "SetupPanel", mouse);
    assert!(
        button(ui, mouse)
            .accessible_description()
            .unwrap()
            .contains("Replaces the controller and Pak")
    );
    tap(Key::Return);
    assert_eq!(ui.get_setup().page, Page::Overview);
    assert_eq!(ui.get_setup().ports.row_data(2).unwrap().pak, Choice::Mouse);
    within_scroll(ui, "SetupPanel", "Pak 3 · N64 Mouse");
    action(Act::Accessory, 2, Choice::Auto);
    for _ in 0..4 {
        tap(Key::Backtab);
    }
    let voice = "Voice Recognition Unit";
    inside(ui, voice);
    within_scroll(ui, "SetupPanel", voice);
    assert!(
        button(ui, voice)
            .accessible_description()
            .unwrap()
            .contains("Back + Right")
    );
    tap(Key::Return);
    assert_eq!(ui.get_setup().ports.row_data(2).unwrap().pak, Choice::Voice);
    within_scroll(ui, "SetupPanel", "Pak 3 · Voice Recognition Unit");
    action(Act::Accessory, 2, Choice::Auto);
    for _ in 0..3 {
        tap(Key::Backtab);
    }
    let empty = "Transfer Pak, no cartridge";
    inside(ui, empty);
    within_scroll(ui, "SetupPanel", empty);
    tap(Key::Return);
    assert_eq!(ui.get_setup().page, Page::Overview);
    inside(ui, "Done");
    assert_eq!(ui.get_setup().status, SetupStatus::Changed);
    assert_eq!(ui.get_setup().focus, Act::Accessory);
    ui.window().set_size(LogicalSize::new(1100., 1030.));
    settle();
    within_scroll(ui, "SetupPanel", "Pak 3 · Transfer Pak");
    // The focused row reads the overview message.
    assert!(
        button(ui, "Pak 3 · Transfer Pak")
            .accessible_description()
            .unwrap()
            .contains("Recent games remember their Transfer Paks.")
    );
    ui.window().set_size(compact);
    settle();
    assert_eq!(ui.get_setup().ports.row_data(2).unwrap().cartridge, "");
    action(Act::Connection, 3, Choice::Auto);
    action(Act::Choose, 3, Choice::Empty);
    let port = || ui.get_setup().ports.row_data(3).unwrap();
    assert_eq!(port().mode, Choice::Empty);
    assert_eq!(port().pak, Choice::NoPak);
    action(Act::Accessory, 3, Choice::Auto);
    assert_eq!(ui.get_setup().page, Page::Overview);
    // Move past the disabled Pak of the empty fourth controller.
    tap(Key::Tab);
    within_scroll(ui, "SetupPanel", "Pause on disconnect · Off");
    ui.window().set_size(LogicalSize::new(1100., 1030.));
    settle();
    within_scroll(ui, "SetupPanel", "Pause on disconnect · Off");
    ui.window().set_size(LogicalSize::new(420., 400.));
    settle();
    within_scroll(ui, "SetupPanel", "Pause on disconnect · Off");
    let pause = ui.get_setup().key;
    tap(Key::Return);
    ui.invoke_setup_action(Act::Pause, 0, Choice::Auto, pause);
    assert!(ui.get_setup().pause_on_disconnect);
    assert!(
        button(ui, "Pause on disconnect · On")
            .accessible_description()
            .unwrap()
            .contains("solo play")
    );
    assert!(!profile.exists());
    std::fs::create_dir(profile).unwrap();
    // Saving must refer to what was shown on pointer down. Another input
    // can change the overview without replacing the visible Save button.
    ui.window().set_size(LogicalSize::new(1100., 1030.));
    settle();
    let release = hold("Save as defaults");
    button(ui, "Pause on disconnect · On").invoke_accessible_default_action();
    settle();
    assert!(!ui.get_setup().pause_on_disconnect);
    ui.window().dispatch_event(release);
    settle();
    assert_eq!(ui.get_setup().status, SetupStatus::Changed);
    assert!(!setup.exists());
    button(ui, "Pause on disconnect · Off").invoke_accessible_default_action();
    ui.window().set_size(LogicalSize::new(420., 400.));
    settle();
    action(Act::Save, 0, Choice::Auto);
    let expected = b"P64SET\x04\x00\x00\x00\x00\x02\x04\x04\x04\x02\x01";
    assert_eq!(std::fs::read(&setup).unwrap(), expected);
    assert_eq!(ui.get_setup().status, SetupStatus::SavedDefaults);
    action(Act::Defaults, 0, Choice::Auto);
    assert_eq!(ui.get_setup().memory, Choice::Auto);
    assert!(port().override_mode && port().override_pak);
    action(Act::Clear, 0, Choice::Auto);
    assert!(!port().override_mode && !port().override_pak);
    assert_eq!(port().mode, Choice::Empty);
    action(Act::Connection, 3, Choice::Auto);
    action(Act::Choose, 3, Choice::Connected);
    assert_eq!(port().pak, Choice::Rumble);
    assert!(port().override_mode && !port().override_pak);
    action(Act::Cards, 0, Choice::Auto);
    inside(ui, "Back");
    let create = button(ui, "Create blank card")
        .accessible_description()
        .unwrap();
    assert!(create.contains("immediately in the first unused slot"));
    assert!(create.contains("Existing cards stay in place"));
    tap(Key::Backtab);
    within_scroll(ui, "SetupPanel", "Import cards…");
    let warning = button(ui, "Import cards…")
        .accessible_description()
        .unwrap();
    for text in [
        "Copies on selection",
        "different free slot",
        "Restore previous card",
    ] {
        assert!(warning.contains(text), "{text}");
    }
    cancel_and_retry("Import cards…", Act::ImportCards);
    tap(Key::Return);
    assert_eq!(ui.get_setup().status, SetupStatus::PickerFailed);
    assert_eq!(ui.get_setup().focus, Act::ImportCards);
    assert!(!profile.join("paks").exists());
    let old = ui.get_setup().key;
    action(Act::Back, 0, Choice::Auto);
    within_scroll(ui, "SetupPanel", "Controller Pak files…");
    action(Act::Cards, 0, Choice::Auto);
    ui.invoke_setup_action(Act::CreateCard, 0, Choice::Auto, old);
    assert_eq!(ui.get_setup().status, SetupStatus::Ready);
    assert!(!profile.join("paks").exists());
    action(Act::CreateCard, 0, Choice::Auto);
    assert_eq!(ui.get_setup().receipt.status, CardStatus::Created);
    assert!(
        button(ui, "Back")
            .accessible_description()
            .unwrap()
            .contains("Created Card 1")
    );
    // Even a fresh callback is invalid on a receipt.
    action(Act::CreateCard, 0, Choice::Auto);
    action(Act::ImportCards, 0, Choice::Auto);
    assert_eq!(ui.get_setup().receipt.status, CardStatus::Created);
    assert!(!profile.join("paks/controller-2.mpk").exists());
    assert_eq!(
        std::fs::read(profile.join("paks/controller-1.mpk"))
            .unwrap()
            .len(),
        32768
    );
    tap(Key::Escape);
    assert_eq!(ui.get_setup().page, Page::Overview);
    assert_eq!(ui.get_setup().receipt.status, CardStatus::Idle);
    assert_eq!(std::fs::read(&setup).unwrap(), expected);
    std::fs::remove_file(profile.join("paks/controller-1.mpk")).unwrap();
    std::fs::remove_file(profile.join("paks/controller-1.lock")).unwrap();
    std::fs::remove_dir(profile.join("paks")).unwrap();
    // Simulate a different window saving a valid but newer setup.
    let mut other = *expected;
    other[7] = 1;
    std::fs::write(&setup, other).unwrap();
    action(Act::Save, 0, Choice::Auto);
    assert_eq!(ui.get_setup().status, SetupStatus::Failed);
    assert!(
        button(ui, "Done")
            .accessible_description()
            .unwrap()
            .contains("restart")
    );
    assert_eq!(std::fs::read(&setup).unwrap(), other);
    tap(Key::Escape);
    assert_eq!(ui.get_setup().page, Page::Closed);
    inside(ui, "Game setup…");
    settle();
    tap(Key::Return);
    inside(ui, "Done");
    button(ui, "Done").invoke_accessible_default_action();
    inside(ui, "Open game");
    std::fs::remove_file(setup).unwrap();
    std::fs::remove_file(profile.join("setup.lock")).unwrap();
    std::fs::remove_dir(profile).unwrap();
}

fn report_preview(ui: &AppWindow) {
    use slint::platform::Key;

    // Closing Gamepads returned focus to its Home row. Tab past Controls
    // and Settings, and let Diagnostics scroll into view in the compact window.
    tap_key(ui, Key::Tab);
    tap_key(ui, Key::Tab);
    tap_key(ui, Key::Tab);
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(320));
    within_list(ui, "AppWindow::home", "Diagnostics…");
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
    // The compact page now shows the action we returned to immediately.
    // Tab through the remaining commands to bring the first row back.
    within_list(ui, "AppWindow::home", "Diagnostics…");
    if ui.get_open_with().state != OpenWithState::Unavailable {
        tap_key(ui, Key::Tab);
    }
    tap_key(ui, Key::Tab);
    within_list(ui, "AppWindow::home", "Check for updates");
    tap_key(ui, Key::Tab);
    within_list(ui, "AppWindow::home", "Open game");
    inside(ui, "Open game");
}

// Escape can close the panel while a repeated device row owns focus.
// Settle Slint change callbacks before the next controller press.
fn return_from_gamepads(ui: &AppWindow, requested: &std::cell::Cell<Intent>) {
    use pinch64_player::{MenuCommand::*, Pending, Phase};
    let route = |commands| app::menu::navigate(ui, Phase::Paused, Pending::None, commands);
    let settle =
        || i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(320));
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
    // A paused game's page names an unusable controller too.
    let page = ui.get_gamepads();
    ui.set_gamepads(GamepadView {
        focus_row: -1,
        unknown: ["Plain adapter".into()].into(),
        ..page.clone()
    });
    settle();
    let unusable = "Plain adapter is connected, but Pinch64 doesn’t know its buttons yet. If it has a mode switch, try another position. You can also end the game and set it up with Gamepads… on Home.";
    assert!(
        ElementHandle::find_by_accessible_label(ui, unusable)
            .next()
            .is_some()
    );
    ui.set_gamepads(page);
    settle();
    route(vec![TogglePause]);
    assert!(!ui.get_gamepads().showing);
    // Realize the compact menu before its focus callback scrolls down.
    assert!(
        ElementHandle::find_by_element_id(ui, "SessionPanel::scroll")
            .next()
            .is_some()
    );
    settle();
    within_scroll(ui, "SessionPanel", "Gamepads…");
    requested.set(Intent::Quit);
    route(vec![Activate]);
    assert_eq!(requested.get(), Intent::Gamepads);
    ui.set_gamepads(GamepadView::default());
}

// Controller 1's Back shortcuts read as shortcuts, with their sources.
fn gamepad_shortcuts(ui: &AppWindow) {
    let key: slint::SharedString = "5".into();
    let commands = |action, rows: &[i32]| {
        ModelRc::new(VecModel::from(
            rows.iter()
                .map(|&index| GamepadCommand {
                    action,
                    index,
                    key: key.clone(),
                })
                .collect::<Vec<_>>(),
        ))
    };
    let devices: ModelRc<GamepadDevice> = [
        GamepadDevice::default(),
        GamepadDevice::default(),
        GamepadDevice::default(),
        GamepadDevice::default(),
    ]
    .into();
    let mut sources = (0..14).collect::<Vec<i32>>();
    sources.extend([16, 2, 9, 8, 15, 14, 1, 6, 4, 255]);
    let controls = GamepadView {
        showing: true,
        key: key.clone(),
        page: GamepadPage::Controls,
        focus_row: -1,
        selected: -1,
        reconnect: -1,
        devices,
        sources: ModelRc::new(VecModel::from(sources)),
        commands: commands(GamepadAction::Choose, &[13, 14, 18]),
        ..Default::default()
    };
    ui.set_gamepads(controls.clone());
    button(ui, "N64 C right · Right stick right");
    button(ui, "Fast-forward · Back + Right trigger");
    button(ui, "Screenshot · Back + Top face button");
    // The panel is too short for a fourth row.
    ui.set_gamepads(GamepadView {
        commands: commands(GamepadAction::Choose, &[19]),
        ..controls.clone()
    });
    button(ui, "GameShark button · Back + Right face button");
    ui.set_gamepads(GamepadView {
        commands: commands(GamepadAction::Choose, &[20]),
        ..controls.clone()
    });
    button(ui, "Next state slot · Back + Left face button");
    ui.set_gamepads(GamepadView {
        commands: commands(GamepadAction::Choose, &[21]),
        ..controls.clone()
    });
    button(ui, "Rewind · Back + D-pad left");
    ui.set_gamepads(GamepadView {
        commands: commands(GamepadAction::Choose, &[23]),
        ..controls.clone()
    });
    button(ui, "Frame advance · Unassigned");
    let mut used = vec![-1; 17];
    used[16] = 14;
    used[15] = 18;
    ui.set_gamepads(GamepadView {
        page: GamepadPage::Source,
        binding: 14,
        used_by: ModelRc::new(VecModel::from(used)),
        commands: commands(GamepadAction::Bind, &[0, 15, 16]),
        status: GamepadStatus::ShortcutSaved,
        ..controls.clone()
    });
    button(ui, "Bottom face button");
    button(ui, "Top face button · Used for Screenshot");
    button(ui, "Right trigger · Used for Fast-forward");
    assert!(
        ElementHandle::find_by_accessible_label(
            ui,
            "Choose what to press while holding Back for Fast-forward. Choosing one that another shortcut uses swaps them. Without Back it stays a game control."
        )
        .next()
        .is_some()
    );
    assert!(
        ElementHandle::find_by_accessible_label(ui, "Shortcut saved.")
            .next()
            .is_some()
    );
    // Changing or resetting N64 buttons names the games and the controller. A
    // game that keeps its own without using them follows the shared ones too.
    for (own, page, told) in [
        (
            false,
            GamepadPage::Source,
            "N64 A on controller 3, in this game and every other one that isn’t using its own buttons.",
        ),
        (
            true,
            GamepadPage::Source,
            "N64 A on controller 3, in this game only.",
        ),
        (
            false,
            GamepadPage::Reset,
            "for controller 3 in this game and every other one that isn’t using its own buttons?",
        ),
        (true, GamepadPage::Reset, "for controller 3 in this game?"),
    ] {
        ui.set_gamepads(GamepadView {
            page,
            port: 2,
            own_buttons: own,
            commands: commands(GamepadAction::ConfirmReset, &[2]),
            ..controls.clone()
        });
        let mut texts = ElementHandle::find_by_element_type_name(ui, "Text");
        assert!(
            texts.any(|text| text
                .accessible_label()
                .is_some_and(|text| text.contains(told))),
            "{told}"
        );
    }
    // A game's own buttons make the warning about the shared ones moot.
    for own in [false, true] {
        ui.set_gamepads(GamepadView {
            pad_warning: true,
            own_buttons: own,
            buttons_problem: if own {
                crate::ButtonsProblem::None
            } else {
                crate::ButtonsProblem::Unreadable
            },
            commands: commands(GamepadAction::ButtonScope, &[0]),
            ..controls.clone()
        });
        let shown = |text| {
            ElementHandle::find_by_accessible_label(ui, text)
                .next()
                .is_some()
        };
        button(
            ui,
            if own {
                "Buttons · This game"
            } else {
                "Buttons · Every game"
            },
        );
        let warning = "Using default buttons. Check gamepads.bin in the profile folder.";
        assert_eq!(shown(warning), !own);
        let unreadable = "Pinch64 couldn’t open this game’s own buttons. Using the ones for every game, which can’t change here. Check the profile folder, then end the game and open it again.";
        assert_eq!(shown(unreadable), !own);
        // A room has no controls page, so its overview says it.
        for playing in [true, false] {
            let room = ui.get_room();
            ui.set_room(crate::RoomPanelView {
                playing,
                ..room.clone()
            });
            ui.set_gamepads(GamepadView {
                page: GamepadPage::Assignments,
                ..ui.get_gamepads()
            });
            let together =
                "Pinch64 couldn’t open this game’s own buttons. Using the ones for every game.";
            assert!(!shown(unreadable));
            assert_eq!(shown(together), playing && !own);
            ui.set_room(room);
        }
    }
    // An unreadable speed.bin is reported on controller 1's page.
    ui.set_gamepads(GamepadView {
        speed_warning: true,
        ..controls
    });
    assert!(
        ElementHandle::find_by_accessible_label(
            ui,
            "Using default Back shortcuts. Check speed.bin in the profile folder."
        )
        .next()
        .is_some()
    );
    ui.set_gamepads(GamepadView::default());
}

// Each N64 button reads as hold, toggles or repeats, with a summary on
// the controls page.
fn gamepad_toggles(ui: &AppWindow) {
    // Rows scrolled out of view are not found.
    let size = ui.window().size();
    ui.window().set_size(LogicalSize::new(1040., 1400.));
    let key: slint::SharedString = "6".into();
    let command = |action, index| GamepadCommand {
        action,
        index,
        key: key.clone(),
    };
    let devices: ModelRc<GamepadDevice> = [
        GamepadDevice::default(),
        GamepadDevice::default(),
        GamepadDevice::default(),
        GamepadDevice::default(),
    ]
    .into();
    let mut modes = vec![PressMode::Hold; 14];
    modes[0] = PressMode::Repeat;
    modes[2] = PressMode::Toggle;
    let controls = GamepadView {
        showing: true,
        key: key.clone(),
        page: GamepadPage::Controls,
        port: 1,
        focus_row: -1,
        selected: -1,
        reconnect: -1,
        devices,
        press_modes: ModelRc::new(VecModel::from(modes)),
        assisted_count: 2,
        commands: ModelRc::new(VecModel::from(vec![command(GamepadAction::OpenToggles, 1)])),
        ..Default::default()
    };
    ui.set_gamepads(controls.clone());
    button(ui, "Toggle and repeat buttons · 2 buttons");
    ui.set_gamepads(GamepadView {
        assisted_count: 0,
        ..controls.clone()
    });
    button(ui, "Toggle and repeat buttons · None");
    let page = GamepadView {
        page: GamepadPage::Toggles,
        commands: ModelRc::new(VecModel::from(vec![
            command(GamepadAction::Toggle, 0),
            command(GamepadAction::Toggle, 1),
            command(GamepadAction::Toggle, 2),
            command(GamepadAction::ClearToggles, 1),
        ])),
        status: GamepadStatus::TogglesSaved,
        ..controls.clone()
    };
    ui.set_gamepads(page.clone());
    button(ui, "N64 A · Repeats");
    button(ui, "N64 B · Hold");
    button(ui, "N64 Z · Toggles");
    button(ui, "Make every button ordinary again");
    for text in [
        "Choose a button to change how it works. This applies to controller 2. A button that toggles stays pressed after one press and lets go on the next. A button that repeats is pressed again and again while you hold it, but not while you play with another player. Pausing or leaving the game picture lets go of every toggle.",
        "Toggle and repeat buttons saved.",
    ] {
        assert!(
            ElementHandle::find_by_accessible_label(ui, text)
                .next()
                .is_some(),
            "{text}"
        );
    }
    // Controller 1's toggles also cover the keyboard.
    ui.set_gamepads(GamepadView {
        port: 0,
        status: GamepadStatus::Idle,
        ..page.clone()
    });
    assert!(
        ElementHandle::find_by_accessible_label(
            ui,
            "Choose a button to change how it works. This applies to the keyboard and gamepad on controller 1. A button that toggles stays pressed after one press and lets go on the next. A button that repeats is pressed again and again while you hold it, but not while you play with another player. Pausing or leaving the game picture lets go of every toggle."
        )
        .next()
        .is_some()
    );
    // Activating a row sends that button's command.
    let sent = std::rc::Rc::new(std::cell::Cell::new(None));
    let seen = sent.clone();
    ui.on_gamepad_command(move |cmd| seen.set(Some((cmd.action, cmd.index))));
    button(ui, "N64 Z · Toggles").invoke_accessible_default_action();
    assert_eq!(sent.take(), Some((GamepadAction::Toggle, 2)));
    // An unreadable toggles.bin is reported.
    ui.set_gamepads(GamepadView {
        toggle_warning: true,
        ..page
    });
    assert!(
        ElementHandle::find_by_accessible_label(
            ui,
            "Using no toggle or repeat buttons. Check toggles.bin in the profile folder."
        )
        .next()
        .is_some()
    );
    ui.set_gamepads(GamepadView::default());
    ui.window().set_size(size);
}

fn copy_controls(ui: &AppWindow) {
    use pinch64_player::{MenuCommand, Pending, Phase};
    let calls = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = calls.clone();
    ui.on_copy_saves(move |intent, key| seen.borrow_mut().push((intent, key)));
    let key: slint::SharedString = "9007199254741001-8".into();
    let page = ProgressView {
        showing: true,
        copies: true,
        copy_end: true,
        copy_key: key.clone(),
        focus: Intent::Back,
        ..Default::default()
    };
    ui.set_progress(page.clone());
    let settle =
        || i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(300));
    let controls = [
        ("Export for RetroArch…", Intent::Retroarch),
        ("Export for Project64…", Intent::Project),
        ("Export for Mupen64Plus…", Intent::Mupen),
        ("Copy saves and end…", Intent::CopyEnd),
        ("Copy saves…", Intent::Copy),
    ];
    inside(ui, "Back to pause menu");
    settle();
    for (name, intent) in controls {
        app::menu::navigate(
            ui,
            Phase::Paused,
            Pending::None,
            vec![MenuCommand::Previous],
        );
        settle();
        within_scroll(ui, "SessionPanel", name);
        app::menu::navigate(
            ui,
            Phase::Paused,
            Pending::None,
            vec![MenuCommand::Activate],
        );
        assert_eq!(calls.borrow_mut().pop(), Some((intent, key.clone())));
    }
    // The interrupted action must have focus before the chooser opens.
    // The pending banner reduces the visible area of the list.
    for _ in 0..4 {
        app::menu::navigate(ui, Phase::Paused, Pending::None, vec![MenuCommand::Next]);
        settle();
    }
    within_scroll(ui, "SessionPanel", "Export for RetroArch…");
    app::menu::navigate(
        ui,
        Phase::Paused,
        Pending::None,
        vec![MenuCommand::Activate],
    );
    assert_eq!(
        calls.borrow_mut().pop(),
        Some((Intent::Retroarch, key.clone()))
    );
    let original = ui.get_screen();
    let exporting = ProgressView {
        focus: Intent::Retroarch,
        copy_end: false,
        copy_key: Default::default(),
        copy_result: CopyResult {
            status: CopyStatus::Copying,
            ..Default::default()
        },
        ..page.clone()
    };
    ui.set_screen(Screen {
        waiting: true,
        ..original.clone()
    });
    ui.set_progress(exporting.clone());
    settle();
    assert_eq!(
        button(ui, "Back to pause menu").accessible_enabled(),
        Some(false)
    );
    app::menu::navigate(
        ui,
        Phase::Paused,
        Pending::CopyingSaves,
        vec![MenuCommand::Activate],
    );
    assert!(calls.borrow().is_empty());
    assert!(
        ElementHandle::find_by_accessible_label(ui, "Copying saves…")
            .next()
            .is_some()
    );
    let message = "Exported to Pinch64-for-RetroArch-99. If needed, rename the files to match the names RetroArch uses for this game.";
    ui.set_progress(ProgressView {
        copy_result: CopyResult {
            status: CopyStatus::Exported,
            emulator: "RetroArch".into(),
            folder: "Pinch64-for-RetroArch-99".into(),
        },
        focus: Intent::Retroarch,
        ..page.clone()
    });
    ui.set_screen(original.clone());
    // The list includes Copy and end again. Materialize the new rows
    // before running the focus handlers.
    inside(ui, "Back to pause menu");
    settle();
    let result = ElementHandle::find_by_accessible_label(ui, message)
        .next()
        .expect("visible result");
    let scroll = ElementHandle::find_by_element_id(ui, "SessionPanel::scroll")
        .next()
        .unwrap();
    assert!(result.absolute_position().y >= 0.);
    assert!(
        result.absolute_position().y + result.size().height <= scroll.absolute_position().y + 1.
    );
    within_scroll(ui, "SessionPanel", "Export for RetroArch…");
    // Only the action that was used has the result as its description.
    let description = |label| button(ui, label).accessible_description().unwrap();
    assert_eq!(description("Export for RetroArch…"), message);
    assert!(description("Export for Mupen64Plus…").contains("share one .mpk file"));
    app::menu::navigate(
        ui,
        Phase::Paused,
        Pending::None,
        vec![MenuCommand::Activate],
    );
    assert_eq!(
        calls.borrow_mut().pop(),
        Some((Intent::Retroarch, key.clone()))
    );
    // Local picker errors belong with copy feedback. The underlying
    // save conflict remains separate, even in a compact window.
    ui.set_screen(Screen {
        status: "Progress changed".into(),
        modal: true,
        ..original.clone()
    });
    ui.set_progress(ProgressView {
        focus: Intent::Retroarch,
        ..page.clone()
    });
    settle();
    ui.set_progress(ProgressView {
        focus: Intent::Retroarch,
        copy_result: CopyResult {
            status: CopyStatus::NoPicker,
            ..Default::default()
        },
        ..page.clone()
    });
    ui.set_screen(Screen {
        status: "Progress changed".into(),
        ..original.clone()
    });
    inside(ui, "Back to pause menu");
    settle();
    let error =
        ElementHandle::find_by_accessible_label(ui, "The native folder chooser is unavailable.")
            .next()
            .expect("picker failure");
    assert!(error.absolute_position().y >= 0.);
    assert!(error.absolute_position().y + error.size().height <= scroll.absolute_position().y + 1.);
    within_scroll(ui, "SessionPanel", "Export for RetroArch…");
    // Replacing the target in place must not export a different snapshot.
    use slint::platform::{Key, WindowEvent};
    ui.window().dispatch_event(WindowEvent::KeyPressed {
        text: Key::Return.into(),
    });
    assert!(calls.borrow().is_empty());
    ui.set_progress(ProgressView {
        copy_key: "new snapshot".into(),
        ..ui.get_progress()
    });
    ui.window().dispatch_event(WindowEvent::KeyReleased {
        text: Key::Return.into(),
    });
    assert!(calls.borrow().is_empty());
    ui.set_screen(original);
    ui.set_progress(ProgressView {
        copy_end: false,
        ..page
    });
    inside(ui, "Back to pause menu");
    assert!(
        ElementHandle::find_by_accessible_label(ui, "Copy saves and end…")
            .next()
            .is_none()
    );
    ui.set_progress(ProgressView {
        focus: Intent::Progress,
        ..ProgressView::default()
    });
    // Materialize the pause controls before advancing the focus timer.
    assert!(
        ElementHandle::find_by_accessible_label(ui, "Paused")
            .next()
            .is_some()
    );
    settle();
    within_scroll(ui, "SessionPanel", "Game progress…");
}

fn controller_boundaries(ui: &AppWindow, requested: &std::cell::Cell<Intent>) {
    use app::menu::{Menu, navigate};
    use pinch64_player::{
        MenuCommand::{Activate, Next, Previous, ScrollDown, ScrollUp},
        Pending, Phase,
    };
    use slint::platform::{Key, WindowEvent};
    use slint::winit_030::winit::keyboard::ModifiersState;

    // This window has no Desktop. Give an arrow that reaches the edge
    // of the reading area the same focus movement as in the player.
    let window = ui.as_weak();
    ui.on_move_focus(move |forward| app::menu::move_focus(&window.unwrap(), forward));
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
    menu.project(ui, page.clone(), None);
    inside(ui, "Back to pause menu");
    menu.project(ui, pause, None);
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

    menu.project(ui, page.clone(), None);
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
        None,
    );
    inside(ui, "Game progress…");
    sample(&mut menu, false, plain, vec![]);
    sample(&mut menu, true, plain, vec![Previous, Activate]);
    assert_eq!(requested.get(), Intent::Quit);
    sample(&mut menu, true, plain, vec![Activate]);
    assert_eq!(requested.get(), Intent::Progress);

    menu.project(ui, page, None);
    inside(ui, "State slot 0 of 0 · Empty");
    sample(&mut menu, true, plain, vec![Activate]);
    assert_eq!(requested.get(), Intent::Progress);
    sample(
        &mut menu,
        true,
        plain,
        vec![Next, Activate, Previous, Activate],
    );
    assert_eq!(requested.get(), Intent::StateSlot);
    // The same physical Down and Up that scroll a confirmation must
    // still navigate between the first row and Back in the ordinary menu.
    sample(&mut menu, true, plain, vec![ScrollUp, Activate]);
    assert_eq!(requested.get(), Intent::Back);
    sample(&mut menu, true, plain, vec![ScrollDown, Activate]);
    assert_eq!(requested.get(), Intent::StateSlot);
    menu.project(
        ui,
        ProgressView {
            showing: true,
            question: Question::Restart,
            ready: true,
            key: "123".into(),
            ..Default::default()
        },
        None,
    );
    inside(ui, "Cancel");
    sample(&mut menu, true, plain, vec![Activate]);
    assert_eq!(requested.get(), Intent::StateSlot);
    sample(&mut menu, true, plain, vec![Activate]);
    assert_eq!(requested.get(), Intent::Back);
    ui.set_progress(ProgressView::default());
}

#[test]
fn arrow_keys_move_through_home_and_the_pause_menu() {
    use slint::platform::{Key, WindowEvent};

    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    ui.window().set_size(LogicalSize::new(420., 400.));
    let window = ui.as_weak();
    ui.on_move_focus(move |forward| app::menu::move_focus(&window.unwrap(), forward));
    let requests = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let log = requests.clone();
    ui.on_request(move |action| log.borrow_mut().push(action));
    let settle =
        || i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(300));
    let press = |key: Key| {
        ui.window()
            .dispatch_event(WindowEvent::KeyPressed { text: key.into() });
    };
    let release = |key: Key| {
        ui.window()
            .dispatch_event(WindowEvent::KeyReleased { text: key.into() });
        settle();
    };
    // Which action the focused control has.
    let chosen = || {
        press(Key::Return);
        release(Key::Return);
        requests.take()
    };
    ui.set_screen(Screen {
        home: true,
        ..Default::default()
    });
    ui.show().unwrap();
    settle();
    assert_eq!(chosen(), [Intent::OpenGame]);
    press(Key::DownArrow);
    release(Key::DownArrow);
    assert_eq!(chosen(), [Intent::Setup]);
    press(Key::UpArrow);
    release(Key::UpArrow);
    assert_eq!(chosen(), [Intent::OpenGame]);

    let paused = Screen {
        paused: true,
        can_resume: true,
        ..Default::default()
    };
    let menu = ProgressView {
        focus: Intent::Resume,
        ..Default::default()
    };
    ui.set_progress(menu.clone());
    ui.set_screen(paused.clone());
    settle();
    assert_eq!(chosen(), [Intent::Resume]);
    // Held, it goes on, past the rows that fit the window.
    press(Key::DownArrow);
    for _ in 0..4 {
        ui.window().dispatch_event(WindowEvent::KeyPressRepeated {
            text: Key::DownArrow.into(),
        });
    }
    release(Key::DownArrow);
    assert_eq!(chosen(), [Intent::Paks]);
    inside(&ui, "Paks…");
    press(Key::UpArrow);
    release(Key::UpArrow);
    assert_eq!(chosen(), [Intent::Setup]);
    // With a modifier it is not a menu key.
    for modifier in [Key::Shift, Key::Control, Key::Alt] {
        press(modifier);
        press(Key::UpArrow);
        release(Key::UpArrow);
        release(modifier);
        assert_eq!(chosen(), [Intent::Setup], "{modifier:?}");
    }

    let page = ProgressView {
        showing: true,
        focus: Intent::StateSlot,
        ..Default::default()
    };
    ui.set_progress(page.clone());
    settle();
    press(Key::DownArrow);
    release(Key::DownArrow);
    assert_eq!(chosen(), [Intent::Capture]);

    let moves = std::rc::Rc::new(std::cell::Cell::new(0));
    let count = moves.clone();
    ui.on_move_focus(move |_| count.set(count.get() + 1));
    let unmoved = |what: &str| {
        settle();
        press(Key::DownArrow);
        release(Key::DownArrow);
        assert_eq!(moves.get(), 0, "{what}");
    };
    ui.set_progress(ProgressView {
        question: Question::Restart,
        ready: true,
        key: "1".into(),
        ..page
    });
    unmoved("a confirmation");
    ui.set_progress(ProgressView {
        details: "Files to read".into(),
        ..Default::default()
    });
    unmoved("save details");
    ui.set_progress(menu);
    ui.set_screen(Screen {
        modal: true,
        ..paused.clone()
    });
    unmoved("a file chooser");
    ui.set_screen(Screen {
        playing: true,
        ..Default::default()
    });
    ui.invoke_focus_game();
    unmoved("play");
    ui.set_screen(paused);
    ui.set_setup(SetupView {
        page: SetupPage::Overview,
        ..Default::default()
    });
    unmoved("Game setup");
    ui.set_setup(SetupView::default());
    settle();
    press(Key::DownArrow);
    release(Key::DownArrow);
    assert_eq!(moves.get(), 1);
}

#[test]
fn cancel_stays_available_as_confirmation_becomes_ready() {
    use app::menu::{Menu, navigate};
    use pinch64_player::{MenuCommand::*, Pending, Phase};
    use slint::winit_030::winit::keyboard::ModifiersState;

    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    ui.set_screen(Screen {
        paused: true,
        ..Default::default()
    });
    let requests = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let log = requests.clone();
    ui.on_request(move |intent| log.borrow_mut().push(intent));
    let approvals = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let log = approvals.clone();
    ui.on_confirm(move |token| log.borrow_mut().push(token.to_string()));
    ui.show().unwrap();
    let mut menu = Menu::default();
    let mut visit = |key: &str, ready, devices: bool, mut batch: Vec<_>| {
        let prompt = ProgressView {
            showing: true,
            has_state: true,
            focus: Intent::Capture,
            question: Question::Replace,
            key: key.into(),
            ready,
            ..Default::default()
        };
        menu.project(&ui, prompt, devices.then_some(batch.as_slice()));
        inside(&ui, "Cancel");
        menu.sample(devices, true, ModifiersState::empty(), &mut batch);
        navigate(&ui, Phase::Paused, Pending::None, batch);
    };
    for (key, command, wake) in [
        ("10", Activate, false),
        ("11", TogglePause, false),
        ("12", Activate, true),
        ("13", TogglePause, true),
    ] {
        visit(key, false, true, vec![Activate]); // old page
        assert!(requests.take().is_empty());
        if wake {
            visit(key, true, false, vec![]);
            assert!(!ui.get_progress().ready);
        }
        visit(key, true, true, vec![command]);
        assert_eq!(requests.take(), [Intent::Back], "{key}");
        assert!(!ui.get_progress().ready);
    }
    // No new consent across another question or a mixed batch, even
    // if the delay expires on a wake before the next device poll.
    visit("14", false, true, vec![]);
    visit("15", true, true, vec![Activate]);
    visit("16", false, true, vec![]);
    visit("16", true, false, vec![]);
    visit("16", true, true, vec![Next, Activate]);
    assert!(requests.take().is_empty() && approvals.borrow().is_empty());
    assert_eq!(
        button(&ui, "Replace state").accessible_enabled(),
        Some(true)
    );
    visit("16", true, true, vec![Next, Activate]);
    assert_eq!(approvals.take(), ["16"]);
    assert!(requests.take().is_empty());
    ui.hide().unwrap();
}

#[test]
fn controller_reads_the_warning_without_selecting_resume() {
    use pinch64_player::{MenuCommand::*, Pending, Phase};

    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    ui.window().set_size(LogicalSize::new(420., 400.));
    // Use a size that needs scrolling with the extra room from the header.
    ui.set_text_size(42.);
    ui.set_screen(Screen {
        paused: true,
        ..Default::default()
    });
    ui.set_progress(ProgressView {
        key: "review".into(),
        warning: CardWarning {
            port: 1,
            card: 5,
            game_card: true,
            note: true,
        },
        question: Question::Card,
        ready: true,
        ..Default::default()
    });
    let requests = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let log = requests.clone();
    ui.on_request(move |action| log.borrow_mut().push(action));
    let approvals = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let log = approvals.clone();
    ui.on_confirm(move |token| log.borrow_mut().push(token.to_string()));
    let settle =
        || i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(300));
    let navigate = |command| {
        app::menu::navigate(&ui, Phase::Paused, Pending::None, vec![command]);
        settle();
    };
    ui.show().unwrap();
    settle();
    let warning = button(&ui, "Stay paused").accessible_description().unwrap();
    assert!(warning.contains("FREEDOOM") && warning.contains("copy saves"));
    let text = ElementHandle::find_by_accessible_label(&ui, &warning)
        .next()
        .unwrap();
    let scroll = ElementHandle::find_by_element_id(&ui, "SessionPanel::scroll")
        .next()
        .unwrap();
    let offset = || text.absolute_position().y - scroll.absolute_position().y;
    let top = offset();
    let bottom = || offset() + text.size().height;
    assert!(top >= 0. && bottom() > scroll.size().height);
    let mut steps = 0;
    for _ in 0..32 {
        if bottom() <= scroll.size().height + 1. {
            break;
        }
        let before = offset();
        navigate(ScrollDown);
        steps += 1;
        assert!(offset() < before, "D-pad Down did not scroll the warning");
    }
    assert!(bottom() <= scroll.size().height + 1.);
    navigate(Activate);
    assert_eq!(requests.take(), [Intent::Back]);
    assert!(approvals.borrow().is_empty());
    // The callback recorder leaves the original panel open.
    for _ in 0..steps {
        navigate(ScrollUp);
    }
    assert!((offset() - top).abs() < 1.);
    navigate(Next);
    navigate(Activate);
    assert_eq!(approvals.take(), ["review"]);
    ui.hide().unwrap();
}

fn card_confirmation() {
    use pinch64_player::{MenuCommand::*, Pending, Phase};
    let ui = AppWindow::new().unwrap();
    ui.window().set_size(LogicalSize::new(420., 400.));
    ui.set_screen(Screen {
        paused: true,
        ..Default::default()
    });
    let requests = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let log = requests.clone();
    ui.on_request(move |intent| log.borrow_mut().push(intent));
    let approvals = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let log = approvals.clone();
    ui.on_confirm(move |token| log.borrow_mut().push(token.to_string()));
    let key = "9007199254740999";
    let approve = "Resume and risk erasing saves";
    ui.show().unwrap();
    for (note, game_card, media, risk) in [
        (false, false, "Card 4", "format"),
        (true, false, "Card 4", "FREEDOOM"),
        (false, true, "this game’s card", "format"),
    ] {
        let mut page = ProgressView {
            focus: Intent::Resume,
            warning: CardWarning {
                port: 1,
                card: if game_card { 5 } else { 4 },
                note,
                game_card,
            },
            ..Default::default()
        };
        ui.set_progress(page.clone());
        assert!(
            ElementHandle::find_by_accessible_label(&ui, "Resume")
                .next()
                .is_none()
        );
        let open = button(&ui, "Review card warning…");
        let detail = open.accessible_description().unwrap();
        assert!(detail.contains(risk) && detail.contains(media) && detail.contains("controller 1"));
        open.invoke_accessible_default_action();
        assert_eq!(requests.take(), [Intent::ReviewCard]);
        page.question = Question::Card;
        page.key = key.into();
        ui.set_progress(page.clone());
        for label in ["Stay paused", approve] {
            inside(&ui, label);
            let detail = button(&ui, label).accessible_description().unwrap();
            assert!(detail.contains(risk) && detail.contains(media));
        }
        button(&ui, approve).invoke_accessible_default_action();
        page.ready = true;
        ui.set_progress(page.clone());
        app::menu::navigate(
            &ui,
            Phase::Paused,
            Pending::None,
            vec![Activate, Next, Activate],
        );
        assert_eq!(requests.take(), [Intent::Back]);
        assert!(approvals.borrow().is_empty());
        button(&ui, approve).invoke_accessible_default_action();
        assert_eq!(approvals.take(), [key]);
        // Asked again before a frame was drawn, the same button remains.
        let again = button(&ui, approve);
        page.question = Question::None;
        ui.set_progress(page.clone());
        page.question = Question::Card;
        page.key = "9007199254741000".into();
        ui.set_progress(page.clone());
        again.invoke_accessible_default_action();
        assert_eq!(approvals.take(), [page.key.to_string()]);
    }
    ui.hide().unwrap();
}

fn recovery_actions() {
    use crate::{RecoveryMedia as Media, RecoveryView};
    use pinch64_player::{MenuCommand::*, Pending, Phase};
    let ui = AppWindow::new().unwrap();
    ui.window().set_size(LogicalSize::new(420., 400.));
    ui.set_screen(Screen {
        home: true,
        waiting: true,
        ..Default::default()
    });
    ui.set_game_name("Matching game".into());
    let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let target = events.clone();
    ui.on_review_recovery(move |key, replace| target.borrow_mut().push((key, replace)));
    ui.show().unwrap();
    let settle =
        || i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(300));
    let navigate =
        |commands| app::menu::navigate(&ui, Phase::Home, Pending::ConfirmingRecovery, commands);
    for (number, (media, identity, warning, action)) in [
        (
            Media::Cartridge,
            "Matching game",
            "incomplete",
            "Replace cartridge save",
        ),
        (
            Media::Foreign,
            "Matching game",
            "another emulator",
            "Replace cartridge save",
        ),
        (Media::Card, "Card 2", "missing", "Restore whole card"),
        (
            Media::Card,
            "Game card for Cartridge",
            "every game",
            "Restore whole card",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let key: slint::SharedString = (number + 1).to_string().into();
        let source = format!("{}copy", "a long source folder/".repeat(14));
        let destination = format!("{}destination", "another long folder/".repeat(16));
        ui.set_recovery(RecoveryView {
            key: key.clone(),
            media,
            source: source.as_str().into(),
            destination: destination.as_str().into(),
            number: if number == 2 { 2 } else { 0 },
            title: if number == 3 {
                "Cartridge".into()
            } else {
                Default::default()
            },
            missing: number == 2,
            incomplete: number == 0,
            ..Default::default()
        });
        inside(&ui, "Cancel");
        inside(&ui, action);
        settle();
        assert_eq!(button(&ui, action).accessible_enabled(), Some(false));
        assert_eq!(
            ElementHandle::find_by_accessible_label(&ui, "Open game").count(),
            0
        );
        for label in ["Cancel", action] {
            let message = button(&ui, label).accessible_description().unwrap();
            if number == 0 {
                assert!(message.contains("Back up the short file separately"));
                assert!(!message.contains("Open paused"));
            }
            for fragment in [identity, warning, source.as_str(), destination.as_str()] {
                assert!(message.contains(fragment), "{fragment}");
            }
        }
        navigate(vec![Activate, Next, Activate]);
        assert_eq!(events.take(), [(key.clone(), false)]);
        ui.set_recovery(RecoveryView {
            armed: true,
            ..ui.get_recovery()
        });
        settle();
        let heading = ElementHandle::find_by_accessible_label(
            &ui,
            if media == Media::Card {
                identity.to_owned()
            } else {
                format!("Game\n{identity}")
            }
            .as_str(),
        )
        .next()
        .unwrap_or_else(|| panic!("missing recovery heading for {identity}"));
        // A clipped item may disappear from the accessible traversal.
        let offset = || heading.absolute_position().y;
        let top = offset();
        navigate(vec![ScrollDown]);
        settle();
        assert!(offset() < top);
        navigate(vec![ScrollUp]);
        settle();
        assert!((offset() - top).abs() < 1.);
        navigate(vec![Next, Activate]);
        assert_eq!(events.take(), [(key.clone(), true)]);
        navigate(vec![Previous, Activate]);
        assert_eq!(events.take(), [(key.clone(), false)]);
        navigate(vec![TogglePause]);
        assert_eq!(events.take(), [(key, false)]);
        ui.set_recovery(RecoveryView::default());
        settle();
        assert_eq!(
            ElementHandle::find_by_accessible_label(&ui, action).count(),
            0
        );
    }
    ui.set_screen(Screen {
        home: true,
        ..Default::default()
    });
    for media in [Media::Cartridge, Media::Card] {
        ui.set_recovery(RecoveryView {
            media,
            status: crate::RecoveryStatus::Occupied,
            ..Default::default()
        });
        settle();
        let message = ElementHandle::find_by_element_type_name(&ui, "RecoveryFeedback")
            .find_map(|item| item.accessible_label())
            .unwrap();
        if media == Media::Card {
            assert!(message.contains("card"));
            assert!(!message.contains(".sav"));
        } else {
            assert!(message.contains("leave it in place"));
            assert!(message.contains("complete.sha256"));
            assert!(message.contains(".raw"));
        }
        inside(&ui, "Open game");
        inside(&ui, "Game setup…");
    }
    ui.hide().unwrap();
}

// Mirror the native hook that runs before Slint dispatches the event.
// Deliberately give change handlers no turn between losing and regaining focus.
fn window_activation(ui: &AppWindow, active: bool) {
    ui.invoke_window_focus_changed(active);
    ui.window()
        .dispatch_event(slint::platform::WindowEvent::WindowActiveChanged(active));
}

fn home_button_releases() {
    use slint::platform::{Key, WindowEvent};

    let ui = AppWindow::new().unwrap();
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let request = seen.clone();
    ui.on_request(move |intent| request.borrow_mut().push(intent));
    let home = Screen {
        home: true,
        ..Default::default()
    };
    let settle =
        || i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(50));
    ui.set_screen(home.clone());
    ui.show().unwrap();
    inside(&ui, "Open game");
    settle();
    let press = |key: Key| {
        ui.window()
            .dispatch_event(WindowEvent::KeyPressed { text: key.into() })
    };
    let release = |key: Key| {
        ui.window()
            .dispatch_event(WindowEvent::KeyReleased { text: key.into() })
    };
    let active = |state| window_activation(&ui, state);
    active(true);
    // Expose the painted action itself. A transparent replacement button
    // can still cost a layer and report focus on a different element.
    let open = button(&ui, "Open game");
    assert_eq!(
        open.accessible_role(),
        Some(i_slint_backend_testing::AccessibleRole::Button)
    );
    assert_eq!(open.computed_opacity(), 1.);
    press(Key::Return);
    open.invoke_accessible_default_action();
    assert_eq!(seen.take(), [Intent::OpenGame]);
    release(Key::Return);
    assert!(seen.take().is_empty(), "accessible action left Enter armed");
    for key in [Key::Return, Key::Space] {
        press(key);
        active(false);
        active(true);
        release(key);
        assert!(
            seen.take().is_empty(),
            "stale activation across window focus loss"
        );
        press(key);
        active(false);
        active(true);
        press(key);
        assert!(seen.take().is_empty(), "opened native picker on key down");
        ui.window()
            .dispatch_event(WindowEvent::KeyPressRepeated { text: key.into() });
        assert!(seen.take().is_empty());
        release(key);
        assert_eq!(seen.take(), [Intent::OpenGame]);
        release(key);
        press(key);
        press(Key::Tab);
        release(Key::Tab);
        press(Key::Backtab);
        release(Key::Backtab);
        release(key);
        assert!(seen.take().is_empty(), "moved away and back");
        press(key);
        ui.set_screen(Screen {
            modal: true,
            ..home.clone()
        });
        settle();
        let disabled = button(&ui, "Open game");
        assert_eq!(disabled.accessible_enabled(), Some(false));
        disabled.invoke_accessible_default_action();
        assert!(seen.take().is_empty());
        ui.set_screen(home.clone());
        settle();
        release(key);
        assert!(seen.take().is_empty(), "reopened after a modal dialog");
        press(Key::Control);
        press(key);
        release(Key::Control);
        release(key);
        assert!(seen.take().is_empty());
    }
    // The keypad and main Enter keys can produce identical Slint events.
    press(Key::Return);
    press(Key::Return);
    release(Key::Return);
    release(Key::Return);
    assert!(seen.take().is_empty());
    press(Key::Tab);
    release(Key::Tab);
    press(Key::Space);
    assert!(seen.take().is_empty());
    release(Key::Space);
    assert_eq!(seen.take(), [Intent::Setup]);
    // One pointer press activates the button exactly once, on release.
    for (label, intent) in [
        ("Open game", Intent::OpenGame),
        ("Game setup…", Intent::Setup),
    ] {
        let item = button(&ui, label);
        let origin = item.absolute_position();
        let position = slint::LogicalPosition::new(
            origin.x + item.size().width / 2.,
            origin.y + item.size().height / 2.,
        );
        let left = slint::platform::PointerEventButton::Left;
        ui.window()
            .dispatch_event(WindowEvent::PointerMoved { position });
        ui.window().dispatch_event(WindowEvent::PointerPressed {
            position,
            button: left,
        });
        assert!(seen.take().is_empty());
        ui.window().dispatch_event(WindowEvent::PointerReleased {
            position,
            button: left,
        });
        assert_eq!(seen.take(), [intent]);
    }
    ui.hide().unwrap();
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
                ui.window().dispatch_event(WindowEvent::KeyPressRepeated {
                    text: Key::Escape.into(),
                });
                assert!(seen.take().is_empty());
                assert_eq!(tap(Key::Escape), [Intent::CancelOpen]);
                // Only Back on a gamepad cancels too, not the button that
                // may have opened the game.
                use pinch64_player::MenuCommand::{Activate, ScrollDown, TogglePause};
                use pinch64_player::{Pending, Phase};
                let pad = |command| {
                    let opening = (Phase::Home, Pending::Opening);
                    app::menu::navigate(&ui, opening.0, opening.1, vec![command]);
                    seen.take()
                };
                assert_eq!(pad(Activate), []);
                assert_eq!(pad(ScrollDown), []);
                assert_eq!(pad(TogglePause), [Intent::CancelOpen]);
            }
            // The game can finish opening before cancellation takes effect.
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

#[test]
fn automatic_resume_restores_game_focus_after_window_activation() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    let playing = Screen {
        playing: true,
        ..Default::default()
    };
    ui.set_screen(playing.clone());
    ui.show().unwrap();
    window_activation(&ui, true);
    ui.invoke_focus_game();
    assert!(ui.get_game_focused());

    window_activation(&ui, false);
    assert!(!ui.get_game_focused());
    // Away keeps the menu hidden. The window regains focus before
    // the worker has resumed and enabled the game's controls.
    ui.set_screen(Screen {
        paused: true,
        quick: true,
        waiting: true,
        ..Default::default()
    });
    window_activation(&ui, true);
    assert!(!ui.get_game_focused());

    ui.set_screen(playing);
    ui.invoke_focus_game();
    assert!(ui.get_game_focused());
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(50));
    assert!(ui.get_game_focused());
    ui.hide().unwrap();
}

#[test]
fn a_return_during_a_save_keeps_the_same_home_setting_ready() {
    use slint::platform::{Key, WindowEvent};

    i_slint_backend_testing::init_no_event_loop();
    let settle =
        || i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(50));
    let ui = AppWindow::new().unwrap();
    let requests = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = requests.clone();
    ui.on_request(move |intent| seen.borrow_mut().push(intent));
    let mut screen = Screen {
        home: true,
        volume: 100,
        text_size: 100,
        text_size_editable: true,
        speed_editable: true,
        ..Default::default()
    };
    ui.window().set_size(LogicalSize::new(800., 600.));
    ui.set_screen(screen.clone());
    ui.set_settings(SettingsView {
        showing: true,
        ..Default::default()
    });
    ui.show().unwrap();
    window_activation(&ui, true);
    settle();
    tap_key(&ui, Key::Tab);
    for return_early in [true, false] {
        settle();
        tap_key(&ui, Key::Return);
        assert_eq!(requests.take(), [Intent::TextSize]);
        screen.waiting = true;
        ui.set_screen(screen.clone());
        settle();
        window_activation(&ui, false);
        if return_early {
            window_activation(&ui, true);
        }
        screen.waiting = false;
        screen.text_size += 25;
        ui.set_screen(screen.clone());
        settle();
        if !return_early {
            window_activation(&ui, true);
        }
        // A repeat or release from the first press cannot change the value.
        let text = Key::Return.into();
        ui.window()
            .dispatch_event(WindowEvent::KeyPressRepeated { text });
        ui.window().dispatch_event(WindowEvent::KeyReleased {
            text: Key::Return.into(),
        });
        assert!(requests.take().is_empty());
        tap_key(&ui, Key::Space);
        assert_eq!(requests.take(), [Intent::TextSize]);
    }
    tap_key(&ui, Key::Tab);
    settle();
    tap_key(&ui, Key::Return);
    assert_eq!(requests.take(), [Intent::Background]);
    ui.hide().unwrap();
}

#[test]
fn resuming_retires_the_preferred_pause_action() {
    use slint::platform::{Key, WindowEvent};

    i_slint_backend_testing::init_no_event_loop();
    let settle =
        || i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(50));
    for draw_wait in [false, true] {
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
        let paused = Screen {
            paused: true,
            can_resume: true,
            ..Default::default()
        };
        let waiting = Screen {
            waiting: true,
            ..paused.clone()
        };
        // Back from Game progress leaves this row preferred. Tabbing
        // to Resume changes keyboard focus but not that preference.
        ui.window().set_size(LogicalSize::new(420., 400.));
        ui.set_progress(ProgressView {
            focus: Intent::Progress,
            ..Default::default()
        });
        ui.set_screen(paused.clone());
        ui.show().unwrap();
        settle();
        // Finishing an operation while still paused restores the row.
        ui.set_screen(waiting.clone());
        settle();
        ui.set_screen(paused);
        settle();
        assert_eq!(tap(Key::Return), [Intent::Progress]);
        for _ in 0..3 {
            assert_eq!(tap(Key::Backtab), []);
        }
        assert_eq!(tap(Key::Return), [Intent::Resume]);
        if draw_wait {
            ui.set_screen(waiting);
            assert_eq!(
                button(&ui, "Game progress…").accessible_enabled(),
                Some(false)
            );
            settle();
        }
        // Desktop stops projecting ProgressView on entry to play.
        ui.set_screen(Screen {
            playing: true,
            ..Default::default()
        });
        ui.invoke_focus_game();
        assert!(ui.get_game_focused());
        settle();
        inside(&ui, "Pause");
        settle();
        assert!(ui.get_game_focused(), "lost focus (draw_wait={draw_wait})");
        assert_eq!(tap(Key::Escape), [Intent::Pause]);
        ui.hide().unwrap();
    }
}

// F9 asks for frame advance only from a playing game that is not busy.
// The hold reads as text, and the game keeps its keyboard focus.
fn frame_advance_key_and_status() {
    use pinch64_player::{MenuCommand, Pending, Phase};
    use slint::platform::{Key, WindowEvent};

    let settle =
        || i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(50));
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
    let held = "Frame advance: 0 fields. F9 steps, Esc pauses.";
    let shown = |ui: &AppWindow, text: &str| {
        ElementHandle::find_by_accessible_label(ui, text)
            .next()
            .is_some()
    };
    ui.window().set_size(LogicalSize::new(420., 400.));
    ui.set_screen(Screen {
        home: true,
        ..Default::default()
    });
    ui.show().unwrap();
    settle();
    assert_eq!(tap(Key::F9), []);
    let playing = Screen {
        playing: true,
        ..Default::default()
    };
    for screen in [
        Screen {
            waiting: true,
            ..playing.clone()
        },
        Screen {
            paused: true,
            playing: false,
            ..Default::default()
        },
    ] {
        ui.set_screen(screen);
        settle();
        assert_eq!(tap(Key::F9), []);
    }
    ui.set_screen(playing.clone());
    ui.invoke_focus_game();
    settle();
    assert!(!shown(&ui, held));
    assert_eq!(tap(Key::F9), [Intent::Advance]);
    // A held key repeats without stepping again.
    ui.window().dispatch_event(WindowEvent::KeyPressed {
        text: Key::F9.into(),
    });
    ui.window().dispatch_event(WindowEvent::KeyPressRepeated {
        text: Key::F9.into(),
    });
    ui.window().dispatch_event(WindowEvent::KeyReleased {
        text: Key::F9.into(),
    });
    assert_eq!(seen.take(), [Intent::Advance]);
    for (fields, blank, full, text) in [
        (
            0,
            false,
            false,
            "Frame advance: 0 fields. F9 steps, Esc pauses.",
        ),
        (
            1,
            false,
            false,
            "Frame advance: 1 field. F9 steps, Esc pauses.",
        ),
        (
            3,
            true,
            false,
            "Frame advance: 3 fields. Last step reached no field. F9 steps, Esc pauses.",
        ),
        (
            2,
            false,
            true,
            "Frame advance: 2 fields. F9 steps, Esc pauses.",
        ),
    ] {
        ui.set_screen(Screen {
            holding: true,
            held_fields: fields,
            held_blank: blank,
            full,
            ..playing.clone()
        });
        settle();
        assert!(shown(&ui, text), "{text}");
        assert!(ui.get_game_focused());
    }
    ui.set_screen(Screen {
        holding: true,
        ..playing.clone()
    });
    settle();
    assert_eq!(tap(Key::F9), [Intent::Advance]);
    assert_eq!(tap(Key::Escape), [Intent::Pause]);
    let pad = |phase, command| {
        app::menu::navigate(&ui, phase, Pending::None, vec![command]);
        seen.take()
    };
    assert_eq!(
        pad(Phase::Playing, MenuCommand::FrameAdvance),
        [Intent::Advance]
    );
    assert_eq!(
        pad(Phase::Playing, MenuCommand::TogglePause),
        [Intent::Pause]
    );
    ui.set_progress(ProgressView {
        focus: Intent::Resume,
        ..Default::default()
    });
    ui.set_screen(Screen {
        paused: true,
        can_resume: true,
        ..Default::default()
    });
    settle();
    assert_eq!(pad(Phase::Paused, MenuCommand::FrameAdvance), []);
    assert_eq!(pad(Phase::Paused, MenuCommand::Activate), [Intent::Resume]);
    ui.hide().unwrap();
}

// F2 and F1 quick-save and quick-load from play or the pause menu, and so
// does Back with a bumper. The pause a load needs stays hidden.
fn quick_state_keys_and_notice() {
    use pinch64_player::{MenuCommand, Pending, Phase};
    use slint::platform::{Key, WindowEvent};

    let settle =
        || i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(50));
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
    let shown = |ui: &AppWindow, text: &str| {
        ElementHandle::find_by_accessible_label(ui, text)
            .next()
            .is_some()
    };
    ui.window().set_size(LogicalSize::new(1040., 780.));
    ui.set_screen(Screen {
        home: true,
        ..Default::default()
    });
    ui.show().unwrap();
    settle();
    assert_eq!(tap(Key::F2), []);
    assert_eq!(tap(Key::F1), []);
    assert_eq!(tap(Key::F10), []);
    let playing = Screen {
        playing: true,
        ..Default::default()
    };
    ui.set_screen(Screen {
        waiting: true,
        ..playing.clone()
    });
    settle();
    assert_eq!(tap(Key::F2), [], "a busy game takes no quick keys");
    assert_eq!(tap(Key::F10), [], "a busy game takes no screenshot key");
    assert_eq!(tap(Key::F3), [], "a busy game keeps its state slot");
    assert_eq!(tap(Key::F5), [], "a busy game keeps its volume");
    ui.set_screen(playing.clone());
    ui.invoke_focus_game();
    settle();
    assert_eq!(tap(Key::F2), [Intent::QuickSave]);
    assert_eq!(tap(Key::F1), [Intent::QuickLoad]);
    assert_eq!(tap(Key::F10), [Intent::Screenshot]);
    assert_eq!(tap(Key::F3), [Intent::NextSlot]);
    for (command, intent) in [
        (MenuCommand::FrameAdvance, Intent::Advance),
        (MenuCommand::QuickSave, Intent::QuickSave),
        (MenuCommand::QuickLoad, Intent::QuickLoad),
        (MenuCommand::Screenshot, Intent::Screenshot),
        (MenuCommand::NextSlot, Intent::NextSlot),
    ] {
        app::menu::navigate(&ui, Phase::Playing, Pending::None, vec![command]);
        assert_eq!(seen.take(), [intent]);
    }
    // The volume follows a held key. A held mute key mutes once.
    let volume = [
        (Key::F4, Intent::Mute, 1),
        (Key::F5, Intent::Quieter, 3),
        (Key::F6, Intent::Louder, 3),
    ];
    for (key, intent, times) in volume {
        let text = slint::SharedString::from(key);
        for event in [
            WindowEvent::KeyPressed { text: text.clone() },
            WindowEvent::KeyPressRepeated { text: text.clone() },
            WindowEvent::KeyPressRepeated { text: text.clone() },
            WindowEvent::KeyReleased { text },
        ] {
            ui.window().dispatch_event(event);
        }
        assert_eq!(seen.take(), vec![intent; times]);
    }
    // A notice reads over the game.
    ui.set_screen(Screen {
        notice: "State saved".into(),
        ..playing.clone()
    });
    settle();
    assert!(shown(&ui, "State saved"));
    let paused = Screen {
        paused: true,
        ..Default::default()
    };
    ui.set_screen(paused.clone());
    settle();
    assert!(shown(&ui, "Resume"));
    assert_eq!(tap(Key::F2), [Intent::QuickSave]);
    assert_eq!(tap(Key::F10), [Intent::Screenshot]);
    assert_eq!(tap(Key::F3), [Intent::NextSlot]);
    for (key, intent, _) in volume {
        assert_eq!(tap(key), [intent]);
    }
    // The native filter takes Shift with the slot key.
    let shift = slint::SharedString::from(Key::Shift);
    ui.window().dispatch_event(WindowEvent::KeyPressed {
        text: shift.clone(),
    });
    assert_eq!(tap(Key::F3), []);
    ui.window()
        .dispatch_event(WindowEvent::KeyReleased { text: shift });
    // The row is below the start of the list. The one after it brings it in.
    ui.set_progress(ProgressView {
        focus: Intent::Picture,
        ..Default::default()
    });
    for waiting in [true, false] {
        ui.set_screen(Screen {
            waiting,
            ..paused.clone()
        });
        settle();
    }
    for (level, muted, caption) in [
        (100, false, "Volume · 100%"),
        (0, false, "Volume · 0%"),
        (30, true, "Volume · Muted"),
    ] {
        ui.set_screen(Screen {
            volume: level,
            muted,
            ..paused.clone()
        });
        settle();
        button(&ui, caption).invoke_accessible_default_action();
        assert_eq!(seen.take(), [Intent::Volume]);
    }
    // The pause before a quick load shows no menu.
    ui.set_screen(Screen {
        quick: true,
        waiting: true,
        ..paused.clone()
    });
    settle();
    assert!(!shown(&ui, "Resume"));
    assert_eq!(tap(Key::F1), []);
    // The keys still reach the pause menu afterwards.
    ui.set_screen(paused.clone());
    settle();
    assert_eq!(tap(Key::F1), [Intent::QuickLoad]);
    // The open Controls guide blocks the quick keys.
    let mut guide = ui.get_keyboard();
    guide.showing = true;
    guide.controls = true;
    guide.keys = slint::ModelRc::new(slint::VecModel::from(
        std::iter::repeat_n("", 18)
            .chain([
                "<", "Tab", "F8", "F2", "F1", "F9", "F10", "F11", "F7", "F3", "F4", "F5", "F6", "`",
            ])
            .map(slint::SharedString::from)
            .collect::<Vec<_>>(),
    ));
    ui.set_keyboard(guide.clone());
    settle();
    assert!(ui.get_showing_controls());
    // The guide has these below the game keys, in this order.
    for line in [
        "F11 or Alt+Enter switches fullscreen.",
        "Press F2 to quick save or F1 to quick load. Quick save replaces the current state without asking unless it’s protected. F3 goes to the next slot, and to the previous one with Shift.",
        "To quick save or load during frame advance or while running until a Pak change, pause first.",
        "Press F5 for quieter, F6 for louder or F4 to mute. Only this computer’s sound changes.",
        "Hold Left with the stick keys to tilt the stick only half way, for example to walk.",
        "Press F9 to hold the game, then F9 for each video field. Saves still apply. Pause and choose Resume to play normally. Frame advance is unavailable while running until a Pak change.",
        "Hold Tab to fast-forward or F8 for slow motion. Press Shift with either key to toggle it.",
        "Hold ` to go back through the last 30 seconds. Turn on Rewind in the pause menu first. It uses up to about 400 MB of memory. It never goes back past a save the game has made.",
        "Hold F7 as the GameShark button. Only cheats made for that button use it.",
    ] {
        for _ in 0..8 {
            if shown(&ui, line) {
                break;
            }
            tap(Key::DownArrow);
        }
        assert!(shown(&ui, line), "{line}");
    }
    assert_eq!(tap(Key::F2), []);
    assert_eq!(tap(Key::F1), []);
    assert_eq!(tap(Key::F10), []);
    assert_eq!(tap(Key::F4), []);
    app::menu::navigate(
        &ui,
        Phase::Paused,
        Pending::None,
        vec![
            MenuCommand::QuickSave,
            MenuCommand::QuickLoad,
            MenuCommand::Screenshot,
            MenuCommand::NextSlot,
        ],
    );
    assert_eq!(seen.take(), []);
    // Back from the guide returns focus, and the keys work again.
    guide.showing = false;
    guide.return_focus = true;
    ui.set_keyboard(guide);
    settle();
    assert_eq!(tap(Key::F2), [Intent::QuickSave]);
    // Rebound hotkeys follow the window's bound keys, from the keyboard and
    // from the gamepad chords. The old keys do nothing.
    ui.set_hotkeys(slint::ModelRc::new(slint::VecModel::from(
        [
            Key::F5,
            Key::F6,
            Key::F7,
            Key::F3,
            Key::F4,
            Key::F8,
            Key::F12,
        ]
        .map(slint::SharedString::from)
        .to_vec(),
    )));
    settle();
    assert_eq!(tap(Key::F5), [Intent::QuickSave]);
    assert_eq!(tap(Key::F6), [Intent::QuickLoad]);
    assert_eq!(tap(Key::F3), [Intent::Screenshot]);
    assert_eq!(tap(Key::F4), [Intent::Fullscreen]);
    assert_eq!(tap(Key::F12), [Intent::NextSlot]);
    for old in [Key::F1, Key::F2, Key::F10, Key::F11] {
        assert_eq!(tap(old), []);
    }
    // Frame advance follows its key, and so does its notice.
    let playing = Screen {
        playing: true,
        ..Default::default()
    };
    ui.set_screen(playing.clone());
    ui.invoke_focus_game();
    settle();
    assert_eq!(tap(Key::F9), []);
    // A hotkey with a modifier does nothing.
    ui.window().dispatch_event(WindowEvent::KeyPressed {
        text: Key::Shift.into(),
    });
    assert_eq!(tap(Key::F7), []);
    assert_eq!(tap(Key::F4), []);
    ui.window().dispatch_event(WindowEvent::KeyReleased {
        text: Key::Shift.into(),
    });
    assert_eq!(tap(Key::F7), [Intent::Advance]);
    app::menu::navigate(
        &ui,
        Phase::Playing,
        Pending::None,
        vec![MenuCommand::FrameAdvance],
    );
    assert_eq!(seen.take(), [Intent::Advance]);
    ui.set_advance_key("F7".into());
    ui.set_screen(Screen {
        holding: true,
        ..playing
    });
    settle();
    assert!(shown(&ui, "Frame advance: 0 fields. F7 steps, Esc pauses."));
    ui.set_screen(paused.clone());
    settle();
    app::menu::navigate(
        &ui,
        Phase::Paused,
        Pending::None,
        vec![MenuCommand::QuickLoad],
    );
    assert_eq!(seen.take(), [Intent::QuickLoad]);
    ui.hide().unwrap();
}

// Slint allows one testing platform per thread. Keep the successive
// surfaces in one test, and reacquire every control after a transition.
#[test]
fn desktop_controls_on_the_semantic_backend() {
    i_slint_backend_testing::init_no_event_loop();
    theme_roles();
    home_button_releases();
    opening_transfers_focus_to_the_game();
    frame_advance_key_and_status();
    quick_state_keys_and_notice();
    a_refused_quick_load_reason_is_on_the_focused_back_row();
    open_game_carries_the_home_result();
    recent_games_on_home();
    a_recent_games_picture_beside_home();
    a_recent_games_own_picture_follows_the_player();
    recovery_actions();
    card_confirmation();
    mounted_card_controls();
    home_gamepads();
    let ui = AppWindow::new().unwrap();
    let profile = std::env::temp_dir().join(format!("pinch64-ui-test-{}", std::process::id()));
    assert!(!profile.exists());
    let app = app::Desktop::connect(
        &ui,
        Startup {
            profile: profile.clone(),
            brand: None,
            game: None,
            portable: false,
            exit_after_game: false,
            fullscreen: false,
            add_on: None,
        },
    )
    .unwrap();
    ui.window().set_size(LogicalSize::new(420., 400.));
    ui.show().unwrap();
    assert!(ui.get_screen().home);
    assert_eq!(ui.get_settings_warning(), "");
    let problem = |problem| app::problem_message(&ui, problem);
    use pinch64_player::Problem;
    assert!(problem(Problem::OptionalExpansionRenderer).contains("Standard (4 MB)"));
    assert!(!problem(Problem::Renderer).contains("4 MB"));
    assert!(problem(Problem::Renderer).contains("Vulkan"));
    assert!(problem(Problem::NoGraphicsDriver).contains("Install or update the driver"));
    assert!(problem(Problem::CardConflict).contains("No accessory"));
    assert!(problem(Problem::MissingCardWithHistory).contains("backups"));
    for issue in [
        Problem::MissingCard,
        Problem::MissingCardWithHistory,
        Problem::GameCardUnavailable,
    ] {
        assert!(problem(issue).contains("Restore previous card…"));
        assert!(problem(issue).contains("No accessory"));
    }
    let full = problem(Problem::GameCardDriveFull);
    assert!(full.contains("Controller Pak"));
    assert!(full.contains("Free space on the profile drive"));
    assert!(full.contains("open the game again"));
    assert!(!full.contains("Restore previous card"));
    assert!(!full.contains("No accessory"));
    for issue in [Problem::MissingSaveWithHistory, Problem::SaveSize] {
        assert!(problem(issue).contains("Import cartridge save…"));
    }
    assert!(problem(Problem::SaveSize).contains("leave it in place"));
    assert!(problem(Problem::None).is_empty());
    inside(&ui, "Open game");

    // The real callback must fail visibly when the backend has no parent
    // handle. It must also release the modal guard and allow another action.
    button(&ui, "Open game").invoke_accessible_default_action();
    let failed = ui.get_screen();
    assert!(failed.status.contains("file chooser"));
    assert!(failed.home && !failed.modal && !failed.waiting);
    assert_eq!(button(&ui, "Open game").accessible_enabled(), Some(true));
    // Room for the Controls row without scrolling.
    ui.window().set_size(LogicalSize::new(420., 480.));
    home_controls(&ui);
    // Room for the Gamepads page without devices, also with Windows's font.
    ui.window().set_size(LogicalSize::new(420., 560.));
    gamepad_controls(&ui);
    ui.window().set_size(LogicalSize::new(420., 400.));
    report_preview(&ui);
    assert!(!profile.exists());
    setup_controls(&ui, &profile);
    app::Desktop::finish(app).unwrap();
    ui.hide().unwrap();

    unreadable_defaults(&profile);

    // An unreadable toggle file warns at startup like the other settings,
    // and the file stays as it was.
    let toggles = profile.join("toggles.bin");
    std::fs::create_dir_all(&profile).unwrap();
    std::fs::write(&toggles, b"P64TGL\x03").unwrap();
    let ui = AppWindow::new().unwrap();
    let app = app::Desktop::connect(
        &ui,
        Startup {
            profile: profile.clone(),
            brand: None,
            game: None,
            portable: false,
            exit_after_game: false,
            fullscreen: false,
            add_on: None,
        },
    )
    .unwrap();
    assert!(ui.get_settings_warning().contains("could not be read"));
    app::Desktop::finish(app).unwrap();
    assert_eq!(std::fs::read(&toggles).unwrap(), b"P64TGL\x03");
    std::fs::remove_file(&toggles).unwrap();

    // So does an unreadable speed file, which also can't be edited.
    let speed = profile.join("speed.bin");
    std::fs::write(&speed, b"P64SPD\x09\x00\x00\x32").unwrap();
    let ui = AppWindow::new().unwrap();
    let app = app::Desktop::connect(
        &ui,
        Startup {
            profile: profile.clone(),
            brand: None,
            game: None,
            portable: false,
            exit_after_game: false,
            fullscreen: false,
            add_on: None,
        },
    )
    .unwrap();
    assert!(ui.get_settings_warning().contains("could not be read"));
    assert!(!ui.get_screen().speed_editable);
    app::Desktop::finish(app).unwrap();
    assert_eq!(std::fs::read(&speed).unwrap(), b"P64SPD\x09\x00\x00\x32");
    std::fs::remove_file(&speed).unwrap();

    // And an unreadable display file, which leaves the speed editable.
    let display = profile.join("display.bin");
    std::fs::write(&display, b"P64DSP\x01\x03\x00").unwrap();
    let ui = AppWindow::new().unwrap();
    let app = app::Desktop::connect(
        &ui,
        Startup {
            profile: profile.clone(),
            brand: None,
            game: None,
            portable: false,
            exit_after_game: false,
            fullscreen: false,
            add_on: None,
        },
    )
    .unwrap();
    assert!(ui.get_settings_warning().contains("could not be read"));
    assert!(ui.get_screen().speed_editable && !ui.get_screen().display_editable);
    app::Desktop::finish(app).unwrap();
    assert_eq!(std::fs::read(&display).unwrap(), b"P64DSP\x01\x03\x00");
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
    let memory = "Expansion Pak required. End the game and choose Auto in Game setup.";
    let card = "Saving needs a Controller Pak on controller 2. Check Game setup.";
    ui.set_screen(Screen {
        playing: true,
        full: true,
        memory_conflict: true,
        missing_pak: 2,
        pad_missing: true,
        primary_missing: true,
        conflict: true,
        save_blocked: true,
        ..Screen::default()
    });
    assert!(shown(&format!("{reconnect} Press Esc for Gamepads.")));
    let hardware = format!("{memory} {card}");
    assert!(shown(&hardware));
    let info = ElementHandle::find_by_accessible_label(&ui, &hardware)
        .next()
        .unwrap();
    assert!(info.absolute_position().y >= 0.);
    assert!(info.absolute_position().y + info.size().height <= 400.);
    assert!(shown(
        "Progress changed outside Pinch64. Pause for recovery steps."
    ));
    ui.set_screen(Screen {
        paused: true,
        memory_conflict: true,
        missing_pak: 2,
        pad_missing: true,
        primary_missing: true,
        can_resume: true,
        ..Screen::default()
    });
    assert!(shown(&format!("{reconnect} You can also open Gamepads.")));
    assert!(shown(&hardware));
    ui.set_screen(Screen {
        interrupted: true,
        pad_missing: true,
        primary_missing: true,
        ..Screen::default()
    });
    assert!(shown(reconnect));
    assert!(!shown(&hardware));
    assert!(!shown("Gamepads…"));
    for buffered in [true, false] {
        ui.set_screen(Screen {
            paused: true,
            can_resume: true,
            buffered,
            rejected_write: !buffered,
            ..Screen::default()
        });
        let notice = button(&ui, "Resume").accessible_description().unwrap();
        assert!(notice.contains(if buffered {
            "same save file"
        } else {
            "rejected some save writes"
        }));
        assert!(shown(&notice));
    }
    ui.set_screen(Screen {
        paused: true,
        can_resume: true,
        ..Screen::default()
    });
    inside(&ui, "Resume");
    inside(&ui, "End game");
    inside(&ui, "Game progress…");
    assert!(
        ElementHandle::find_by_accessible_label(&ui, "Save state")
            .next()
            .is_none()
    );
    let requested = std::rc::Rc::new(std::cell::Cell::new(Intent::OpenGame));
    let events = requested.clone();
    ui.on_request(move |intent| events.set(intent));
    return_from_gamepads(&ui, &requested);
    gamepad_shortcuts(&ui);
    gamepad_toggles(&ui);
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
    copy_controls(&ui);
    speed_controls(&ui, &requested);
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
    // A long export list leaves the pause menu scrolled. On entry the
    // first action must be readable even though Back has initial focus.
    within_scroll(&ui, "SessionPanel", "Save state");
    assert_eq!(button(&ui, "Load state").accessible_enabled(), Some(false));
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
    assert_eq!(requested.get(), Intent::StateSlot);
    tap(Key::Backtab);
    tap(Key::Return);
    assert_eq!(requested.get(), Intent::Back);
    button(&ui, "Save state").invoke_accessible_default_action();
    assert_eq!(requested.get(), Intent::Capture);
    let key = "9007199254740999";
    let answered = std::rc::Rc::new(std::cell::RefCell::new(String::new()));
    let answer = answered.clone();
    ui.on_confirm(move |token| *answer.borrow_mut() = token.to_string());
    let mut progress = ProgressView {
        showing: true,
        focus: Intent::Capture,
        slot: 2,
        slots: 5,
        saved: "2026-12-22 17:05".into(),
        has_state: true,
        status: PointStatus::Captured,
        ..ProgressView::default()
    };
    ui.set_progress(progress.clone());
    assert_eq!(button(&ui, "Load state").accessible_enabled(), Some(true));
    button(&ui, "Replace state…").invoke_accessible_default_action();
    assert_eq!(requested.get(), Intent::Capture);
    let slot = button(&ui, "State slot 2 of 5 · Saved 2026-12-22 17:05");
    slot.invoke_accessible_default_action();
    assert_eq!(requested.get(), Intent::StateSlot);
    progress.key = key.into();
    for (question, warning) in [
        (Question::PictureDamaged, "The damaged file stays"),
        (Question::PictureNewer, "cancel and update Pinch64"),
    ] {
        progress.question = question;
        ui.set_progress(progress.clone());
        assert!(shown("Repair this game’s picture settings?"));
        for label in ["Cancel", "Use the settings for every game"] {
            inside(&ui, label);
            let detail = button(&ui, label).accessible_description().unwrap();
            assert!(detail.contains(warning), "{detail}");
        }
    }
    progress.question = Question::PictureDelete;
    ui.set_progress(progress.clone());
    assert!(shown("Delete this game’s own picture settings?"));
    for label in ["Cancel", "Delete this game’s own picture settings"] {
        inside(&ui, label);
        let detail = button(&ui, label).accessible_description().unwrap();
        assert!(detail.contains("You can’t undo this."), "{detail}");
    }
    for (question, title, confirm) in [
        (
            Question::EndUnkept,
            "End without keeping your place?",
            "End game anyway",
        ),
        (
            Question::CloseUnkept,
            "Close without keeping your place?",
            "Close anyway",
        ),
    ] {
        progress.question = question;
        ui.set_progress(progress.clone());
        assert!(shown(title));
        for label in ["Cancel", confirm] {
            inside(&ui, label);
            let detail = button(&ui, label).accessible_description().unwrap();
            for message in [
                "couldn’t keep your place",
                "you can’t continue from here later",
                "Cancel and resume the game",
                "check free space and the profile folder",
                "Saves from inside the game are already written.",
            ] {
                assert!(detail.contains(message), "{detail}");
            }
        }
    }
    progress.question = Question::Replace;
    ui.set_progress(progress.clone());
    inside(&ui, "Cancel");
    inside(&ui, "Replace state");
    assert!(shown(
        "This replaces the state saved 2026-12-22 17:05 in slot 2. Undo save state can bring it back until you save there again."
    ));
    // Nothing can bring back one that only this session has.
    progress.unkept = true;
    ui.set_progress(progress.clone());
    assert!(shown(
        "You’ll lose the state saved 2026-12-22 17:05 in slot 2, because it couldn’t be written. You can’t undo this. Choose another state slot to keep it."
    ));
    progress.unkept = false;
    ui.set_progress(progress.clone());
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
    requested.set(Intent::Quit);
    tap(Key::Return);
    assert_eq!(requested.get(), Intent::Back);
    // Restart is below the fold of the small window.
    let size = ui.window().size();
    ui.window().set_size(LogicalSize::new(1040., 780.));
    assert_eq!(
        button(&ui, "Restart game…").accessible_enabled(),
        Some(false)
    );
    ui.set_screen(Screen {
        paused: true,
        can_resume: true,
        ..Screen::default()
    });
    button(&ui, "Restart game…").invoke_accessible_default_action();
    assert_eq!(requested.get(), Intent::Restart);
    // The first page offers where the game ended last, unless a card
    // warning comes first.
    let showing = ui.get_progress();
    let row = "Continue where you left off · 2026-12-22 17:05";
    ui.set_progress(ProgressView::default());
    assert!(!shown("Continue where you left off · "));
    ui.set_progress(ProgressView {
        left_off: "2026-12-22 17:05".into(),
        ..ProgressView::default()
    });
    button(&ui, row).invoke_accessible_default_action();
    assert_eq!(requested.get(), Intent::ContinueGame);
    let screen = ui.get_screen();
    ui.set_screen(Screen {
        can_resume: false,
        ..screen.clone()
    });
    assert_eq!(button(&ui, row).accessible_enabled(), Some(false));
    ui.set_screen(screen);
    ui.set_progress(showing);
    // The row is there only with a load to undo, or an undo to take back.
    let undo = |label| {
        ElementHandle::find_by_accessible_label(&ui, label)
            .next()
            .is_some()
    };
    assert!(!undo("Undo load state"));
    let mut undoing = ProgressView {
        undo: true,
        ..ui.get_progress()
    };
    ui.set_progress(undoing.clone());
    assert!(!undo("Redo load state"));
    button(&ui, "Undo load state").invoke_accessible_default_action();
    assert_eq!(requested.get(), Intent::UndoLoad);
    undoing.redo = true;
    undoing.status = PointStatus::Undone;
    ui.set_progress(undoing.clone());
    assert!(shown("Load undone. Resume from the pause menu."));
    requested.set(Intent::Quit);
    button(&ui, "Redo load state").invoke_accessible_default_action();
    assert_eq!(requested.get(), Intent::UndoLoad);
    // The same for a save in the slot.
    assert!(!undo("Undo save state"));
    let mut saving = ProgressView {
        undo: false,
        undo_save: true,
        slot: 2,
        status: PointStatus::SlotChanged,
        ..undoing
    };
    ui.set_progress(saving.clone());
    assert!(shown(
        "Another window changed slot 2, so nothing was changed yet. Check the slot, then choose again."
    ));
    assert!(!undo("Redo save state"));
    button(&ui, "Undo save state").invoke_accessible_default_action();
    assert_eq!(requested.get(), Intent::UndoSave);
    saving.redo_save = true;
    saving.status = PointStatus::SaveUndone;
    ui.set_progress(saving.clone());
    assert!(shown(
        "Slot 2 has its earlier state again. Your game didn’t change."
    ));
    requested.set(Intent::Quit);
    button(&ui, "Redo save state").invoke_accessible_default_action();
    assert_eq!(requested.get(), Intent::UndoSave);
    ui.set_progress(ProgressView {
        undo_save: false,
        redo_save: false,
        ..saving
    });
    // Protection says why saving has to go elsewhere, and how to change that.
    let open = ProgressView {
        saved: "2026-12-22 17:05".into(),
        has_state: true,
        slot: 2,
        slots: 5,
        ..ui.get_progress()
    };
    ui.set_progress(open.clone());
    button(&ui, "Protect this state").invoke_accessible_default_action();
    assert_eq!(requested.get(), Intent::Protect);
    let mut protected = ProgressView {
        protected: true,
        status: PointStatus::Protected,
        ..open.clone()
    };
    ui.set_progress(protected.clone());
    let check_protection = |label: &str, reason: &str| {
        assert!(shown(reason));
        assert_eq!(
            button(&ui, label).accessible_description().as_deref(),
            Some(reason)
        );
    };
    let locked = "State slot 2 of 5 · Saved 2026-12-22 17:05 · Protected";
    assert!(shown("Saving won’t replace the state in slot 2 now."));
    check_protection(
        locked,
        "To save, choose another slot or stop protecting this state.",
    );
    let replace = button(&ui, "Replace state…");
    assert_eq!(replace.accessible_enabled(), Some(false));
    requested.set(Intent::Quit);
    button(&ui, "Stop protecting this state").invoke_accessible_default_action();
    assert_eq!(requested.get(), Intent::Protect);
    protected.unkept = true;
    ui.set_progress(protected.clone());
    check_protection(
        "State slot 2 of 5 · Saved 2026-12-22 17:05, only until you end the game",
        "The state kept in this slot is protected. To save, choose another slot.",
    );
    protected.unkept = false;
    protected.protection_unknown = true;
    ui.set_progress(protected);
    check_protection(
        locked,
        "Pinch64 can’t read which states are protected, so it won’t replace this one until you stop protecting it.",
    );
    ui.set_progress(open);
    assert!(
        button(&ui, "State slot 2 of 5 · Saved 2026-12-22 17:05")
            .accessible_description()
            .is_none_or(|s| s.is_empty())
    );
    let progress = ui.get_progress();
    ui.set_progress(ProgressView {
        slot: 1,
        slots: 5,
        saved: "2026-12-22 17:05".into(),
        has_state: true,
        unkept: true,
        ..progress.clone()
    });
    button(
        &ui,
        "State slot 1 of 5 · Saved 2026-12-22 17:05, only until you end the game",
    );
    ui.set_progress(progress);
    ui.window().set_size(size);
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
    let selected = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let choices = selected.clone();
    ui.on_choose(move |key, row| choices.borrow_mut().push((key, row)));
    ui.set_archive_key("original".into());
    let press_enter = || {
        ui.window().dispatch_event(WindowEvent::KeyPressed {
            text: Key::Return.into(),
        })
    };
    let release_enter = || {
        ui.window().dispatch_event(WindowEvent::KeyReleased {
            text: Key::Return.into(),
        })
    };
    tap(Key::Home);
    let active = |state| window_activation(&ui, state);
    active(true);
    press_enter();
    active(false);
    active(true);
    release_enter();
    assert!(
        selected.borrow().is_empty(),
        "selected a ZIP entry across focus loss"
    );
    press_enter();
    active(false);
    active(true);
    press_enter();
    release_enter();
    assert_eq!(
        selected.take(),
        [(slint::SharedString::from("original"), 0)]
    );
    press_enter();
    assert!(selected.borrow().is_empty());
    tap(Key::DownArrow);
    release_enter();
    assert!(selected.borrow().is_empty());
    press_enter();
    ui.set_archive_key("new".into());
    release_enter();
    assert!(selected.borrow().is_empty());
    // Space belongs to the list. Only Return chooses a member.
    tap(Key::Space);
    assert!(selected.borrow().is_empty());
    tap(Key::End);
    press_enter();
    assert!(selected.borrow().is_empty());
    release_enter();
    assert_eq!(selected.take(), [(slint::SharedString::from("new"), 199)]);
    inside(&ui, "Cancel");
    ui.set_recovery(crate::RecoveryView {
        importing: true,
        ..Default::default()
    });
    inside(&ui, "Import save");
    inside(&ui, "Cancel");
    assert!(
        button(&ui, "Import save")
            .accessible_description()
            .unwrap()
            .contains("creates a missing save immediately")
    );
    assert_eq!(
        ElementHandle::find_by_accessible_label(&ui, "Open selected game").count(),
        0
    );
    ui.set_recovery(crate::RecoveryView::default());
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

fn mounted_card_controls() {
    use crate::{SetupAction as Act, SetupChoice as Choice};
    use pinch64_player::{MenuCommand::*, Pending, Phase};
    let ui = AppWindow::new().unwrap();
    ui.window().set_size(LogicalSize::new(420., 400.));
    ui.set_screen(Screen {
        paused: true,
        can_resume: true,
        ..Default::default()
    });
    let requested = std::rc::Rc::new(std::cell::Cell::new(Intent::Resume));
    let result = requested.clone();
    ui.on_request(move |intent| result.set(intent));
    let actions = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let log = actions.clone();
    ui.on_setup_action(move |kind, number, value, key| {
        log.borrow_mut()
            .push((kind, number, value, key.to_string()))
    });
    let send = |commands| app::menu::navigate(&ui, Phase::Paused, Pending::None, commands);
    ui.show().unwrap();
    let settle =
        || i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(320));
    // Back from the list of cheats, its row has the focus.
    let mut screen = ui.get_screen();
    screen.cheats = true;
    ui.set_screen(screen.clone());
    let mut list = SetupView {
        key: "76".into(),
        live: true,
        page: SetupPage::Cheats,
        ..Default::default()
    };
    ui.set_setup(list.clone());
    let cheats = || ElementHandle::find_by_accessible_label(&ui, "Cheats…").count();
    assert_eq!(cheats(), 0, "the list hides the pause menu");
    list.page = SetupPage::Closed;
    list.focus = Act::OpenCheats;
    list.return_focus = true;
    ui.set_setup(list);
    // Finding the menu makes its rows, which then take the focus.
    ElementHandle::find_by_element_id(&ui, "SessionPanel::scroll")
        .next()
        .unwrap()
        .size();
    settle();
    let row = button(&ui, "Cheats…").accessible_description().unwrap();
    assert!(row.contains("doesn’t undo"), "{row}");
    send(vec![Activate]);
    assert_eq!(requested.get(), Intent::Cheats);
    screen.cheats = false;
    ui.set_screen(screen);
    assert_eq!(cheats(), 0);
    ui.set_setup(SetupView::default());
    settle();
    button(&ui, "Paks…").invoke_accessible_default_action();
    assert_eq!(requested.get(), Intent::Paks);
    let ports = vec![
        SetupPort {
            active_mode: Choice::Connected,
            active_pak: Choice::NoPak,
            ..Default::default()
        },
        SetupPort {
            active_mode: Choice::Connected,
            active_pak: Choice::Controller,
            active_card: 2,
            ..Default::default()
        },
        SetupPort {
            active_mode: Choice::Empty,
            ..Default::default()
        },
        SetupPort {
            active_mode: Choice::Empty,
            ..Default::default()
        },
    ];
    let mut panel = SetupView {
        key: "77".into(),
        game: true,
        available: true,
        live: true,
        page: SetupPage::Paks,
        ports: ModelRc::new(VecModel::from(ports.clone())),
        pak: PakView {
            free_cards: ModelRc::new(VecModel::from(vec![1, 3, 4])),
            ..Default::default()
        },
        ..Default::default()
    };
    ui.set_setup(panel.clone());
    let enabled = |name| button(&ui, name).accessible_enabled().unwrap();
    inside(&ui, "Back to pause menu");
    let reminder = || {
        ElementHandle::find_by_accessible_label(
            &ui,
            "To load the state, use the same voice unit, mouse and Paks on the same ports as when you saved it.",
        )
        .count()
    };
    assert_eq!(reminder(), 0);
    ui.set_progress(ProgressView {
        has_state: true,
        ..Default::default()
    });
    assert_eq!(reminder(), 1);
    assert!(!enabled("Controller 3 · Empty in game"));
    send(vec![Next, Activate]);
    assert_eq!(
        actions.take(),
        [(Act::Inspect, 0, Choice::Auto, "77".into())]
    );
    panel.page = SetupPage::Slot;
    panel.key = "78".into();
    ui.set_setup(panel.clone());
    assert!(
        ElementHandle::find_by_accessible_label(&ui, "Insert Card 2")
            .next()
            .is_none()
    );
    inside(&ui, "Back to Paks");
    assert_eq!(reminder(), 1);
    button(&ui, "Insert Card 4").invoke_accessible_default_action();
    assert_eq!(
        actions.take(),
        [(Act::ChangePak, 4, Choice::Controller, "78".into())]
    );
    panel.status = SetupStatus::Changing;
    ui.set_setup(panel.clone());
    assert!(!enabled("Back to Paks"));
    assert!(!enabled("Insert Card 4"));
    let feedback = || {
        button(&ui, "Back to Paks")
            .accessible_description()
            .unwrap()
    };
    panel.status = SetupStatus::PakResult;
    panel.pak.feedback = PakFeedback::Locked;
    ui.set_setup(panel.clone());
    assert!(feedback().contains("Another game"));
    panel.status = SetupStatus::Ready;
    ui.set_setup(panel.clone());
    assert!(!feedback().contains("Another game"));
    panel.key = "78-busy".into();
    panel.pak.feedback = PakFeedback::Busy;
    panel.pak.can_wait = true;
    ui.set_setup(panel.clone());
    assert!(feedback().contains("Controller busy"));
    settle();
    // Keep the suggested action beside the busy explanation. The
    // receipt itself keeps Back focused until the player moves.
    within_scroll(&ui, "PakPanel", "Resume until idle");
    send(vec![Next]);
    settle();
    within_scroll(&ui, "PakPanel", "Resume until idle");
    send(vec![Activate]);
    assert_eq!(
        actions.take(),
        [(Act::WaitIdle, 0, Choice::Auto, "78-busy".into())]
    );
    panel.key = "78-risk".into();
    panel.pak.can_wait = false;
    panel.pak.risk = true;
    ui.set_setup(panel.clone());
    assert!(feedback().contains("may erase"));
    assert!(
        ElementHandle::find_by_accessible_label(&ui, "Resume until idle")
            .next()
            .is_none()
    );
    let mut installed = ports;
    installed[0].active_pak = Choice::Controller;
    installed[0].active_card = 4;
    panel.ports = ModelRc::new(VecModel::from(installed.clone()));
    panel.status = SetupStatus::Ready;
    panel.key = "79".into();
    panel.pak = PakView {
        directory: Directory::Formatted,
        free_blocks: 116,
        free_notes: 15,
        note: "AZ".into(),
        extension: "7".into(),
        game: "HOM1".into(),
        count: 1,
        blocks: 7,
        ..Default::default()
    };
    ui.set_setup(panel.clone());
    settle();
    for label in [
        "Free blocks: 116. Free note slots: 15.",
        "Note 1 of 1 · AZ.7 · Game HOM1 · Blocks: 7",
    ] {
        assert!(
            ElementHandle::find_by_accessible_label(&ui, label)
                .next()
                .is_some(),
            "{label}"
        );
    }
    button(&ui, "Use Card 4 next launch").invoke_accessible_default_action();
    assert_eq!(
        actions.take(),
        [(Act::Remember, 0, Choice::Auto, "79".into())]
    );
    panel.status = SetupStatus::Failed;
    ui.set_setup(panel.clone());
    assert!(feedback().contains("saved file"));

    let mut saved = panel.clone();
    saved.status = SetupStatus::SavedGame;
    installed[0].pak = Choice::Numbered;
    installed[0].number = 4;
    installed[0].next_mode = Choice::Connected;
    installed[0].next_pak = Choice::Numbered;
    installed[0].next_card = 4;
    saved.ports = ModelRc::new(VecModel::from(installed.clone()));
    ui.set_setup(saved.clone());
    assert!(feedback().contains("Saved for the next launch"));
    assert!(!enabled("Card 4 saved for this game"));

    saved.conflict = 4;
    saved.first = 1;
    saved.second = 2;
    ui.set_setup(saved.clone());
    assert!(feedback().contains("Controllers 1 and 2 both request Card 4"));
    assert!(!feedback().contains("Saved for the next launch"));
    saved.conflict = 0;
    installed[0].next_mode = Choice::Empty;
    installed[0].next_pak = Choice::NoPak;
    installed[0].next_card = 0;
    saved.ports = ModelRc::new(VecModel::from(installed.clone()));
    ui.set_setup(saved.clone());
    assert!(feedback().contains("Controller 1 will be empty"));
    assert!(feedback().contains("Connected in Game setup"));
    assert!(!feedback().contains("Saved for the next launch"));
    installed[0].override_pak = true;
    saved.status = SetupStatus::Overridden;
    saved.ports = ModelRc::new(VecModel::from(installed.clone()));
    ui.set_setup(saved.clone());
    assert!(feedback().contains("Clear port overrides"));
    assert!(feedback().contains("controller is connected"));
    installed[0].next_mode = Choice::Connected;
    saved.ports = ModelRc::new(VecModel::from(installed));
    ui.set_setup(saved);
    assert!(feedback().contains("override prevents Card 4"));
    assert!(!feedback().contains("Saved for the next launch"));

    panel.status = SetupStatus::Ready;
    panel.uncertain = true;
    ui.set_setup(panel.clone());
    assert!(feedback().contains("earlier settings"));
    panel.uncertain = false;
    panel.blocked = true;
    ui.set_setup(panel);
    assert!(!enabled("Remove Pak"));
    assert!(!enabled("Use Card 4 next launch"));
    send(vec![TogglePause]);
    assert_eq!(actions.take(), [(Act::Back, 0, Choice::Auto, "79".into())]);
    assert_eq!(requested.get(), Intent::Paks);
    ui.hide().unwrap();
}

fn theme_roles() {
    fn luminance(color: slint::Color) -> f64 {
        let linear = |v: u8| {
            let c = f64::from(v) / 255.;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(color.red())
            + 0.7152 * linear(color.green())
            + 0.0722 * linear(color.blue())
    }

    let ui = AppWindow::new().unwrap();
    let theme = ui.global::<Theme>();
    for dark in [false, true] {
        for high in [false, true] {
            theme.set_dark(dark);
            theme.set_high_contrast(high);
            let text = if high { 7. } else { 4.5 };
            // Keep the contrast thresholds of the existing player palettes.
            macro_rules! pairs {
                ($ratio:expr; $($fg:ident on $bg:ident),+ $(,)?) => {
                    $({
                        let a = luminance(theme.$fg());
                        let b = luminance(theme.$bg());
                        let actual = (a.max(b) + 0.05) / (a.min(b) + 0.05);
                        assert!(actual >= $ratio, "{} on {} dark={dark} high={high}: {actual}",
                            stringify!($fg), stringify!($bg));
                    })+
                };
            }
            pairs!(text;
                get_text on get_background, get_text on get_header, get_text on get_surface,
                get_text on get_raised, get_text on get_hover, get_secondary on get_background,
                get_secondary on get_header, get_secondary on get_surface, get_error on get_header,
                get_error on get_background, get_error on get_surface, get_action_text on get_action,
                get_action_text on get_action_hover, get_selection_text on get_selection,
                get_control_text on get_raised, get_control_text on get_hover,
            );
            pairs!(if high { 4.5 } else { 3. }; get_disabled_text on get_surface);
            pairs!(3.;
                get_focus_ring on get_surface, get_focus_ring on get_raised, get_control_line on get_raised,
                get_control_line on get_surface, get_action on get_surface,
                get_control_focus on get_raised, get_control_focus on get_hover,
            );
        }
    }

    let swatch = |v| slint::Color::from_rgb_u8(v, 30, 40);
    theme.set_system_colors(SystemColors {
        active: true,
        window: swatch(1),
        text: swatch(2),
        button: swatch(3),
        button_text: swatch(4),
        disabled: swatch(5),
        highlight: swatch(6),
        highlighted_text: swatch(7),
    });
    assert_eq!(theme.get_background(), swatch(1));
    assert_eq!(theme.get_surface(), swatch(1));
    assert_eq!(theme.get_error(), swatch(2));
    assert_eq!(theme.get_text(), swatch(2));
    assert_eq!(theme.get_raised(), swatch(3));
    assert_eq!(theme.get_control_line(), swatch(4));
    assert_eq!(theme.get_control_text(), swatch(4));
    assert_eq!(theme.get_disabled_text(), swatch(5));
    assert_eq!(theme.get_focus_ring(), swatch(2));
    assert_eq!(theme.get_control_focus(), swatch(4));
    assert_eq!(theme.get_action(), swatch(6));
    assert_eq!(theme.get_selection(), swatch(6));
    assert_eq!(theme.get_action_text(), swatch(7));
    assert_eq!(theme.get_selection_text(), swatch(7));
    theme.set_high_contrast(false);
    assert_eq!(
        theme.get_surface(),
        slint::Color::from_rgb_u8(0x26, 0x21, 0x2b)
    );
}

fn a_refused_quick_load_reason_is_on_the_focused_back_row() {
    let ui = AppWindow::new().unwrap();
    ui.window().set_size(LogicalSize::new(1060., 690.));
    ui.set_screen(Screen {
        paused: true,
        can_resume: true,
        ..Default::default()
    });
    ui.set_progress(ProgressView {
        showing: true,
        ready: true,
        has_state: true,
        focus: Intent::Back,
        status: PointStatus::ProtectProgress,
        ..Default::default()
    });
    ui.show().unwrap();
    let back = button(&ui, "Back to pause menu");
    assert_eq!(
        back.accessible_description().unwrap(),
        "Loading would replace your cartridge progress. Save a new state to keep your current progress."
    );
    // A kept state can also come from another session.
    for (status, reason) in [
        (PointStatus::OtherVersion, "Another version of Pinch64"),
        (
            PointStatus::LoadedOtherVersion,
            "State loaded. Another version of Pinch64 saved it",
        ),
        (
            PointStatus::OtherMemory,
            "This state needs the console memory",
        ),
        (PointStatus::Unreadable, "The state file is damaged"),
        (
            PointStatus::CapturedUnkept,
            "State saved until you end the game.",
        ),
    ] {
        ui.set_progress(ProgressView {
            status,
            ..ui.get_progress()
        });
        let description = back.accessible_description().unwrap();
        assert!(description.starts_with(reason), "{description}");
    }
    ui.set_progress(ProgressView {
        status: PointStatus::Idle,
        ..ui.get_progress()
    });
    assert_eq!(back.accessible_description().unwrap(), "");
    ui.set_progress(ProgressView {
        status: PointStatus::ProtectProgress,
        ..ui.get_progress()
    });
    // A copy result still takes the row's description first.
    ui.set_progress(ProgressView {
        copy_result: CopyResult {
            status: CopyStatus::NoPicker,
            ..Default::default()
        },
        ..ui.get_progress()
    });
    assert_eq!(
        back.accessible_description().unwrap(),
        "The native folder chooser is unavailable."
    );
    ui.hide().unwrap();
}

pub(super) const OPEN_GAME_DESCRIPTION: &str =
    "Choose an N64 game, a ZIP or 7z archive, a BPS patch or a cheat file.";

fn open_game_carries_the_home_result() {
    let ui = AppWindow::new().unwrap();
    ui.window().set_size(LogicalSize::new(1060., 690.));
    let home = Screen {
        home: true,
        ..Default::default()
    };
    ui.set_screen(home.clone());
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let request = seen.clone();
    ui.on_request(move |intent| request.borrow_mut().push(intent));
    ui.show().unwrap();
    // Attaching the drop handler can change the instruction on screen.
    // Repeating the file list on a focused button interrupts the reader.
    for available in [false, true, false] {
        ui.set_accepts_drops(available);
        assert_eq!(
            button(&ui, "Open game").accessible_description().as_deref(),
            Some(OPEN_GAME_DESCRIPTION)
        );
    }
    // Focus returns here after a failed open, so the reason goes with it.
    ui.set_screen(Screen {
        waiting: true,
        ..home.clone()
    });
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(50));
    let failed = Screen {
        status: "Couldn’t read this game. Check the file and try again.".into(),
        ..home.clone()
    };
    ui.set_screen(failed.clone());
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(50));
    let open = button(&ui, "Open game");
    for event in [
        slint::platform::WindowEvent::KeyPressed {
            text: slint::platform::Key::Return.into(),
        },
        slint::platform::WindowEvent::KeyReleased {
            text: slint::platform::Key::Return.into(),
        },
    ] {
        ui.window().dispatch_event(event);
    }
    assert_eq!(seen.take(), [Intent::OpenGame]);
    assert_eq!(
        open.accessible_description().unwrap(),
        "Couldn’t read this game. Check the file and try again."
    );
    // So does the result of copying saves and ending the session.
    ui.set_screen(Screen {
        copied_folder: "Pinch64 saves".into(),
        ..home.clone()
    });
    assert_eq!(
        open.accessible_description().unwrap(),
        "Session ended. Copied N64 saves to Pinch64 saves. Game Boy saves stay in the profile. Reopening the game uses profile saves."
    );
    // The visible result reads the same text.
    assert!(
        ElementHandle::find_by_accessible_label(
            &ui,
            "Session ended. Copied N64 saves to Pinch64 saves. Game Boy saves stay in the profile. Reopening the game uses profile saves."
        )
        .next()
        .is_some()
    );
    // A new failure outranks the earlier copy.
    ui.set_screen(Screen {
        copied_folder: "Pinch64 saves".into(),
        ..failed.clone()
    });
    assert_eq!(
        open.accessible_description().unwrap(),
        "Couldn’t read this game. Check the file and try again."
    );
    // A failed launcher open also says how to go back, and a settings
    // warning from startup comes first, as on screen.
    ui.set_settings_warning("Couldn’t read settings.".into());
    ui.set_screen(Screen {
        launch_failed: true,
        ..failed
    });
    assert_eq!(
        open.accessible_description().unwrap(),
        "Couldn’t read settings. Couldn’t read this game. Check the file and try again. To return to your launcher, press the bottom face button on a gamepad or close this window."
    );
    // The visible hint reads the same text.
    assert!(
        ElementHandle::find_by_accessible_label(
            &ui,
            "To return to your launcher, press the bottom face button on a gamepad or close this window."
        )
        .next()
        .is_some()
    );
    ui.set_screen(home.clone());
    assert_eq!(
        open.accessible_description().unwrap(),
        "Couldn’t read settings."
    );
    // A save recovery result from Home follows the warning, as on screen.
    ui.set_recovery(RecoveryView {
        status: RecoveryStatus::Imported,
        ..Default::default()
    });
    assert_eq!(
        open.accessible_description().unwrap(),
        "Couldn’t read settings. Cartridge save imported. Open the game to continue. Controller Paks are separate."
    );
    assert!(
        ElementHandle::find_by_accessible_label(
            &ui,
            "Cartridge save imported. Open the game to continue. Controller Paks are separate."
        )
        .next()
        .is_some()
    );
    ui.set_recovery(RecoveryView::default());
    ui.set_settings_warning("".into());
    assert_eq!(
        open.accessible_description().as_deref(),
        Some(OPEN_GAME_DESCRIPTION)
    );
    ui.hide().unwrap();
}

/// The picture beside Home's panel, by its label.
fn recent_picture(ui: &AppWindow, label: &str) -> Option<ElementHandle> {
    let mut pictures = ElementHandle::find_by_accessible_label(ui, label);
    let picture = pictures.next();
    assert!(pictures.next().is_none(), "ambiguous picture {label}");
    picture
}

fn a_recent_games_picture_beside_home() {
    use slint::platform::{Key, PointerEventButton, WindowEvent};

    let settle =
        || i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(50));
    let ui = AppWindow::new().unwrap();
    ui.window().set_size(LogicalSize::new(1060., 690.));
    let home = Screen {
        home: true,
        ..Default::default()
    };
    ui.set_screen(home.clone());
    let looked = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = looked.clone();
    ui.on_look_at_recent(move |row| seen.borrow_mut().push(row));
    let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = opened.clone();
    ui.on_open_recent(move |row| seen.borrow_mut().push(row));
    let game = |label: &str| RecentGame {
        label: label.into(),
        found: true,
        ..Default::default()
    };
    ui.set_recent_games(ModelRc::new(VecModel::from(vec![
        game("Alpha.z64"),
        game("Beta.z64"),
    ])));
    ui.show().unwrap();
    settle();
    let place = |ui: &AppWindow| {
        let row = button(ui, "Beta.z64");
        let (at, size) = (row.absolute_position(), row.size());
        (at.x, at.y, size.width, size.height)
    };
    let without = place(&ui);

    let picture = |game: &str, left_off| RecentPicture {
        game: game.into(),
        patch: "".into(),
        cheats: "".into(),
        picture: slint::Image::from_rgba8(slint::SharedPixelBuffer::new(320, 240)),
        left_off,
    };
    ui.set_recent_picture(RecentPicture {
        patch: "Fix.bps".into(),
        cheats: "Lives.txt".into(),
        ..picture("Alpha.z64", true)
    });
    settle();
    let name = "Where you left off in Alpha.z64 with Fix.bps and Lives.txt";
    assert!(recent_picture(&ui, name).is_some());
    ui.set_recent_picture(picture("Alpha.z64", true));
    settle();
    let shown = recent_picture(&ui, "Where you left off in Alpha.z64").unwrap();
    let (at, size) = (shown.absolute_position(), shown.size());
    assert!(at.x >= without.0 + without.2, "{at:?} covers the list");
    assert!(at.x + size.width <= 1060. && size.width >= 152., "{size:?}");
    assert!((size.height - size.width * 0.75).abs() < 1., "{size:?}");
    assert_eq!(place(&ui), without, "the list moved");

    // The pointer and the focus choose the game, and a click still opens it.
    let at = slint::LogicalPosition::new(without.0 + without.2 / 2., without.1 + without.3 / 2.);
    ui.window()
        .dispatch_event(WindowEvent::PointerMoved { position: at });
    settle();
    assert_eq!(looked.take(), [1]);
    for event in [
        WindowEvent::PointerPressed {
            position: at,
            button: PointerEventButton::Left,
        },
        WindowEvent::PointerReleased {
            position: at,
            button: PointerEventButton::Left,
        },
    ] {
        ui.window().dispatch_event(event);
    }
    settle();
    assert_eq!(opened.take(), [1]);
    ui.window().dispatch_event(WindowEvent::PointerExited);
    looked.take();
    for _ in 0..12 {
        ui.window().dispatch_event(WindowEvent::KeyPressed {
            text: Key::Tab.into(),
        });
        settle();
    }
    // Tab goes round and can start anywhere. The games follow each other.
    let looked = looked.take();
    assert!(looked.starts_with(&[0, 1]), "{looked:?}");

    // A very long name can't push the picture out of a low window.
    ui.window().set_size(LogicalSize::new(1060., 400.));
    let long = "Long name ".repeat(25);
    ui.set_recent_picture(picture(&long, true));
    settle();
    let shown = recent_picture(&ui, &format!("Where you left off in {long}")).unwrap();
    let (at, size) = (shown.absolute_position(), shown.size());
    let below = 400. - at.y - size.height;
    assert!(at.y >= 66. && below < 140., "{at:?} {size:?}");
    ui.window().set_size(LogicalSize::new(1060., 690.));
    ui.set_recent_picture(picture("Beta.z64", false));
    settle();
    assert!(recent_picture(&ui, "Picture of Beta.z64").is_some());
    // An open, a failure, or a window without the room shows none.
    for screen in [
        Screen {
            opening: true,
            ..home.clone()
        },
        Screen {
            failed: true,
            ..home.clone()
        },
    ] {
        ui.set_screen(screen);
        settle();
        assert!(recent_picture(&ui, "Picture of Beta.z64").is_none());
    }
    ui.set_screen(home);
    for (width, height) in [(800., 690.), (1060., 260.)] {
        ui.window().set_size(LogicalSize::new(width, height));
        settle();
        assert!(recent_picture(&ui, "Picture of Beta.z64").is_none());
    }
    ui.hide().unwrap();
}

fn a_recent_games_own_picture_follows_the_player() {
    let directory = tempfile::tempdir().unwrap();
    let profile = directory.path().join("profile");
    let played = |name: &str, digest, cheats: bool| {
        let path = directory.path().join(name);
        std::fs::write(&path, b"").unwrap();
        pinch64_player::Played {
            member: None,
            transfers: Default::default(),
            path,
            digest: Some([digest; 32]),
            patched: None,
            add_on: cheats.then(|| pinch64_player::AddOn::Cheats {
                file: directory.path().join("Lives.txt"),
                on: None,
                patch: None,
            }),
        }
    };
    // Newest last. Gamma has no picture, and Alpha is listed twice.
    for game in [
        played("Alpha.z64", 1, true),
        played("Gamma.z64", 3, false),
        played("Beta.z64", 2, false),
        played("Alpha.z64", 1, false),
    ] {
        pinch64_player::Recent::add(&profile, &game).unwrap();
    }
    app::leave_off(&profile, &[1; 32]);
    app::leave_off(&profile, &[2; 32]);
    let ui = AppWindow::new().unwrap();
    let app = app::Desktop::connect(
        &ui,
        Startup {
            profile: profile.clone(),
            brand: None,
            game: None,
            portable: false,
            exit_after_game: false,
            fullscreen: false,
            add_on: None,
        },
    )
    .unwrap();
    let shows = |game: &str| {
        for _ in 0..1000 {
            ui.invoke_observe(false);
            let shown = ui.get_recent_picture();
            // One never stands without the other.
            assert_eq!(shown.game.is_empty(), shown.picture.size().width == 0);
            if shown.game == game {
                assert_eq!(shown.left_off, !game.is_empty());
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("{game:?} never showed");
    };
    shows("Alpha.z64");
    ui.invoke_look_at_recent(1);
    shows("Beta.z64");
    ui.invoke_look_at_recent(2);
    shows("");
    ui.invoke_look_at_recent(1);
    shows("Beta.z64");
    // The kept picture is that of the game without its cheats, which has
    // its own progress with them.
    ui.invoke_look_at_recent(3);
    shows("");
    let cheats = profile.join("cheats").join("01".repeat(32));
    app::leave_off(&cheats, &[1; 32]);
    ui.invoke_look_at_recent(1);
    shows("Beta.z64");
    ui.invoke_look_at_recent(3);
    shows("Alpha.z64");
    assert_eq!(ui.get_recent_picture().cheats, "Lives.txt");
    ui.invoke_look_at_recent(0);
    shows("Alpha.z64");

    // Back from the games folder, Home reads again, from the latest game.
    ui.invoke_look_at_recent(1);
    shows("Beta.z64");
    ui.invoke_library_action(LibraryAction::Show, -1, "".into());
    shows("");
    app::leave_off(&profile, &[3; 32]);
    ui.invoke_library_action(LibraryAction::Back, -1, "".into());
    shows("Alpha.z64");
    ui.invoke_look_at_recent(2);
    shows("Gamma.z64");
    // An add can end long after the games folder was left. Gamma has none
    // of its own. Its name stays with its picture until the new one is read.
    let source = directory.path().join("box.png");
    std::fs::write(&source, include_bytes!("../ui/brand/pinch64-256.png")).unwrap();
    app.borrow_mut().add_picture([3; 32], source);
    for tries in 0.. {
        assert!(tries < 1000, "the added picture never showed");
        ui.invoke_observe(false);
        let shown = ui.get_recent_picture();
        assert_eq!(shown.game, "Gamma.z64");
        if !shown.left_off {
            assert_eq!(shown.picture.size().width, 256);
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    pinch64_player::artwork::remove(&profile, &[3; 32]).unwrap();
    ui.invoke_look_at_recent(0);
    shows("Alpha.z64");
    // The row that takes a forgotten one's place takes its focus.
    ui.invoke_forget_recent(1);
    shows("Gamma.z64");
    app::Desktop::finish(app).unwrap();
}

fn recent_games_on_home() {
    use slint::platform::{Key, WindowEvent};

    let settle =
        || i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(50));
    let ui = AppWindow::new().unwrap();
    ui.window().set_size(LogicalSize::new(1060., 690.));
    let home = Screen {
        home: true,
        ..Default::default()
    };
    ui.set_screen(home.clone());
    let calls = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = calls.clone();
    ui.on_open_recent(move |row| seen.borrow_mut().push(("open", row)));
    let seen = calls.clone();
    ui.on_forget_recent(move |row| seen.borrow_mut().push(("forget", row)));
    let requested = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = requested.clone();
    ui.on_request(move |intent| seen.borrow_mut().push(intent));
    let tap = |key: Key| {
        ui.window()
            .dispatch_event(WindowEvent::KeyPressed { text: key.into() });
        ui.window()
            .dispatch_event(WindowEvent::KeyReleased { text: key.into() });
    };
    let heading = |ui: &AppWindow| {
        ElementHandle::find_by_accessible_label(ui, "Recent games")
            .next()
            .is_some()
    };
    let game = |label: &str, folder: &str, found| RecentGame {
        label: label.into(),
        folder: folder.into(),
        found,
        ..RecentGame::default()
    };
    let games = |rows: Vec<RecentGame>| ModelRc::new(VecModel::from(rows));
    ui.show().unwrap();
    settle();
    assert!(!heading(&ui));

    ui.set_recent_games(games(vec![
        game("Alpha.z64", "/games", true),
        game("Beta.z64", "/media/usb", false),
    ]));
    settle();
    assert!(heading(&ui));
    inside(&ui, "Alpha.z64");
    let alpha = button(&ui, "Alpha.z64");
    assert_eq!(alpha.accessible_enabled(), Some(true));
    assert_eq!(alpha.accessible_description().unwrap(), "/games");
    // A missing game stays listed, can be looked for again, or removed.
    let beta = button(&ui, "Beta.z64 (not found)");
    assert_eq!(beta.accessible_enabled(), Some(true));
    assert_eq!(
        beta.accessible_description().unwrap(),
        "Not found in /media/usb. Choose it to look again."
    );
    let forget = button(&ui, "Forget");
    assert_eq!(
        forget.accessible_description().unwrap(),
        "Remove Beta.z64 from recent games"
    );
    alpha.invoke_accessible_default_action();
    beta.invoke_accessible_default_action();
    forget.invoke_accessible_default_action();
    assert_eq!(calls.take(), [("open", 0), ("open", 1), ("forget", 1)]);
    // Past Games folder and Play with another player, Tab reaches every
    // row, found or not, and its Forget button.
    tap(Key::Tab);
    tap(Key::Tab);
    tap(Key::Tab);
    tap(Key::Tab);
    tap(Key::Return);
    tap(Key::Tab);
    tap(Key::Return);
    tap(Key::Tab);
    tap(Key::Return);
    assert_eq!(calls.take(), [("open", 0), ("open", 1), ("forget", 1)]);

    // After Forget, focus moves to the row that takes its place.
    ui.set_recent_focus(0);
    ui.set_recent_games(games(vec![
        game("Gamma.z64", "/media/usb", false),
        game("Alpha.z64", "/games", true),
    ]));
    settle();
    assert_eq!(ui.get_recent_focus(), -1);
    tap(Key::Return);
    assert_eq!(calls.take(), [("open", 0)]);
    ui.set_recent_focus(0);
    ui.set_recent_games(games(vec![game("Alpha.z64", "/games", true)]));
    settle();
    tap(Key::Return);
    assert_eq!(calls.take(), [("open", 0)]);
    // A row that changes in place keeps focus.
    ui.get_recent_games()
        .set_row_data(0, game("Alpha.z64", "/games", false));
    settle();
    button(&ui, "Alpha.z64 (not found)");
    tap(Key::Return);
    assert_eq!(calls.take(), [("open", 0)]);
    // Continue stands beside the row of a game to go on in, and its keys
    // are not those of the row, which starts the game as before.
    let going = RecentGame {
        continues: true,
        ..game("Alpha.z64", "/games", true)
    };
    let seen = calls.clone();
    ui.on_continue_recent(move |row| seen.borrow_mut().push(("continue", row)));
    ui.get_recent_games().set_row_data(0, going);
    settle();
    let button_size = button(&ui, "Continue").size();
    assert!(button_size.width > 50. && button_size.height < 50.);
    inside(&ui, "Continue");
    assert_eq!(
        button(&ui, "Continue").accessible_description().unwrap(),
        "Go on from where you left off in Alpha.z64"
    );
    button(&ui, "Continue").invoke_accessible_default_action();
    tap(Key::Return);
    tap(Key::Tab);
    tap(Key::Return);
    let pressed = [("continue", 0), ("open", 0), ("continue", 0)];
    assert_eq!(calls.take(), pressed);
    // Where names go on by themselves, it starts the game over instead.
    let seen = calls.clone();
    ui.on_start_recent(move |row| seen.borrow_mut().push(("start", row)));
    let mut screen = ui.get_screen();
    screen.resumes = true;
    ui.set_screen(screen.clone());
    settle();
    assert_eq!(
        button(&ui, "Start over").accessible_description().unwrap(),
        "Start Alpha.z64 from its beginning, with your save"
    );
    tap(Key::Return);
    assert_eq!(calls.take(), [("start", 0)]);
    // A game's own choice comes first, and one that can't be used is none.
    let last = ui.get_recent_games().row_data(0).unwrap();
    for (resumes, start, label) in [
        (true, GameStart::Beginning, "Continue"),
        (true, GameStart::Damaged, "Start over"),
        (false, GameStart::Damaged, "Continue"),
        (false, GameStart::LeftOff, "Start over"),
        (false, GameStart::LikeOthers, "Continue"),
    ] {
        screen.resumes = resumes;
        ui.set_screen(screen.clone());
        let row = RecentGame {
            start,
            ..last.clone()
        };
        ui.get_recent_games().set_row_data(0, row);
        settle();
        button(&ui, label);
        tap(Key::Return);
        let call = if label == "Continue" {
            "continue"
        } else {
            "start"
        };
        assert_eq!(calls.take(), [(call, 0)]);
    }
    // Its focus goes to the row when that is no longer possible.
    ui.get_recent_games()
        .set_row_data(0, game("Alpha.z64", "/games", false));
    settle();
    tap(Key::Return);
    assert_eq!(calls.take(), [("open", 0)]);
    // Its Forget button leaves when the file is found, and focus stays.
    tap(Key::Tab);
    ui.get_recent_games()
        .set_row_data(0, game("New.z64", "/games", true));
    settle();
    tap(Key::Return);
    assert_eq!(calls.take(), [("open", 0)]);
    // After Forget, Open game takes focus when no row is left.
    ui.set_recent_focus(-2);
    ui.set_recent_games(games(Vec::new()));
    settle();
    assert_eq!(ui.get_recent_focus(), -1);
    assert!(!heading(&ui));
    tap(Key::Return);
    assert_eq!(requested.take(), [Intent::OpenGame]);
    assert!(calls.take().is_empty());

    // A patched game says so, and which of its files is missing.
    let patched = |found: bool| RecentGame {
        patch: "English.bps".into(),
        missing: if found {
            MissingFile::None
        } else {
            MissingFile::Patch
        },
        ..game("Alpha.z64", "/games", found)
    };
    ui.set_recent_games(games(vec![patched(true), patched(false)]));
    settle();
    inside(&ui, "Alpha.z64 with English.bps");
    let missing = button(&ui, "Alpha.z64 with English.bps (not found)");
    let description = missing.accessible_description().unwrap();
    assert!(description.starts_with("Its patch was not found in /games."));
    let cheating = |patch: &str| RecentGame {
        patch: patch.into(),
        cheats: "Lives.txt".into(),
        missing: MissingFile::Cheats,
        ..game("Alpha.z64", "/games", false)
    };
    ui.set_recent_games(games(vec![cheating(""), cheating("English.bps")]));
    settle();
    for name in ["Lives.txt", "English.bps and Lives.txt"] {
        let missing = button(&ui, &format!("Alpha.z64 with {name} (not found)"));
        let description = missing.accessible_description().unwrap();
        assert!(description.starts_with("Its cheat file was not found in /games."));
    }

    // Nothing starts while another action is under way.
    ui.set_recent_games(games(vec![game("Alpha.z64", "/games", true)]));
    ui.set_screen(Screen {
        modal: true,
        ..home
    });
    settle();
    assert_eq!(button(&ui, "Alpha.z64").accessible_enabled(), Some(false));
    ui.hide().unwrap();

    // The player lists the profile's games and forgets one on request.
    let directory = tempfile::tempdir().unwrap();
    let profile = directory.path().join("profile");
    let kept = directory.path().join("Kept.z64");
    std::fs::write(&kept, b"").unwrap();
    let gone = directory.path().join("Gone.z64");
    let played = |path: &std::path::Path| pinch64_player::Played {
        member: None,
        transfers: Default::default(),
        path: path.to_owned(),
        digest: None,
        patched: None,
        add_on: None,
    };
    pinch64_player::Recent::add(&profile, &played(&kept)).unwrap();
    pinch64_player::Recent::add(&profile, &played(&gone)).unwrap();
    let ui = AppWindow::new().unwrap();
    let app = app::Desktop::connect(
        &ui,
        Startup {
            profile: profile.clone(),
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
    assert_eq!(ui.get_settings_warning(), "");
    let rows = |ui: &AppWindow| {
        ui.get_recent_games()
            .iter()
            .map(|game| (game.label.to_string(), game.found))
            .collect::<Vec<_>>()
    };
    // Files are checked, and games opened, away from the event thread.
    let until = |what: &str, done: &dyn Fn() -> bool| {
        for _ in 0..1000 {
            ui.invoke_observe(false);
            if done() && !ui.get_screen().waiting {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("{what} never happened: {:?}", rows(&ui));
    };
    until("the missing game shows", &|| {
        rows(&ui) == [("Gone.z64".into(), false), ("Kept.z64".into(), true)]
    });
    // Its short button keeps its label on one line.
    let forget = button(&ui, "Forget").size();
    assert!(forget.width > 50. && forget.height < 50., "{forget:?}");
    // Choosing a missing game tries it, and says why it did not open.
    let key = |key: slint::platform::Key| {
        for event in [
            WindowEvent::KeyPressed { text: key.into() },
            WindowEvent::KeyReleased { text: key.into() },
        ] {
            ui.window().dispatch_event(event);
        }
    };
    settle();
    key(Key::Tab);
    key(Key::Tab);
    // Not by Return: dispatching a key can draw Home while it opens the
    // game, and focus must also move when that never happened.
    ui.invoke_open_recent(0);
    until("the open fails", &|| !ui.get_screen().status.is_empty());
    let screen = ui.get_screen();
    assert!(screen.home);
    assert!(
        screen.status.contains("Couldn’t read this game"),
        "{}",
        screen.status
    );
    // However fast that was, focus is back on Open game with the reason.
    settle();
    assert_eq!(ui.get_recent_focus(), -1);
    assert!(
        button(&ui, "Open game")
            .accessible_description()
            .unwrap()
            .contains("Couldn’t read this game")
    );
    let picks = std::rc::Rc::new(std::cell::Cell::new(0));
    let picked = picks.clone();
    ui.on_request(move |intent| {
        assert_eq!(intent, Intent::OpenGame);
        picked.set(picked.get() + 1);
    });
    key(Key::Return);
    assert_eq!(picks.get(), 1);
    // A game that went missing since Home looked is found out by its open.
    std::fs::rename(&kept, directory.path().join("away")).unwrap();
    ui.invoke_open_recent(1);
    until("the vanished game shows as missing", &|| {
        rows(&ui) == [("Gone.z64".into(), false), ("Kept.z64".into(), false)]
    });
    // It is back. This file is empty, so it still can't play, but its row
    // no longer says it is missing.
    std::fs::rename(directory.path().join("away"), &kept).unwrap();
    ui.invoke_open_recent(1);
    until("the returned game shows", &|| {
        rows(&ui) == [("Gone.z64".into(), false), ("Kept.z64".into(), true)]
    });
    ui.invoke_forget_recent(0);
    assert_eq!(rows(&ui), [("Kept.z64".into(), true)]);
    settle();
    assert_eq!(ui.get_recent_focus(), -1, "no row took focus");
    assert_eq!(
        pinch64_player::Recent::load(&profile).unwrap().games(),
        [played(&kept)]
    );
    app::Desktop::finish(app).unwrap();
    ui.hide().unwrap();

    // Home opens a game with its patch or its cheats. Neither file works.
    let ready = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pinch64-headless/tests/fixtures/libdragon-overlay/overlay.z64");
    let entry = pinch64_player::Played {
        add_on: Some(pinch64_player::AddOn::Patch(ready.clone())),
        ..played(&ready)
    };
    let archive = directory.path().join("Two.zip");
    let mut writer = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
    for name in ["One.z64", "Other.z64"] {
        writer
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(&mut writer, &std::fs::read(&ready).unwrap()).unwrap();
    }
    writer.finish().unwrap();
    let zipped = pinch64_player::Played {
        add_on: Some(pinch64_player::AddOn::Patch(ready.clone())),
        ..played(&archive)
    };
    let cheats = directory.path().join("Lives.txt");
    std::fs::write(&cheats, "# Lives\n80001000 0163").unwrap();
    let cheating = pinch64_player::Played {
        add_on: Some(pinch64_player::AddOn::Cheats {
            file: cheats.clone(),
            on: None,
            patch: None,
        }),
        ..played(&ready)
    };
    // The patch is applied first, so its problem is the one shown.
    let both = pinch64_player::Played {
        add_on: Some(pinch64_player::AddOn::Cheats {
            file: cheats,
            on: None,
            patch: Some(ready.clone()),
        }),
        ..played(&ready)
    };
    pinch64_player::Recent::add(&profile, &both).unwrap();
    pinch64_player::Recent::add(&profile, &cheating).unwrap();
    pinch64_player::Recent::add(&profile, &zipped).unwrap();
    pinch64_player::Recent::add(&profile, &entry).unwrap();
    let ui = AppWindow::new().unwrap();
    let app = app::Desktop::connect(
        &ui,
        Startup {
            profile: profile.clone(),
            brand: None,
            game: None,
            portable: false,
            exit_after_game: false,
            fullscreen: false,
            add_on: None,
        },
    )
    .unwrap();
    let refused = |row, name: &str, problem: &str| {
        ui.invoke_open_recent(row);
        assert_eq!(ui.get_game_name(), name);
        for _ in 0..1000 {
            ui.invoke_observe(false);
            if !ui.get_screen().waiting && !ui.get_screen().status.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let status = ui.get_screen().status;
        assert!(status.contains(problem), "{status}");
    };
    let name = "overlay.z64 with overlay.z64";
    refused(0, name, "Couldn’t read this patch");
    let name = "overlay.z64 with Lives.txt";
    refused(2, name, "can’t use line 2 of this cheat file");
    let name = "overlay.z64 with overlay.z64 and Lives.txt";
    refused(3, name, "Couldn’t read this patch");
    // The game chosen from a ZIP is still named with its patch.
    ui.invoke_open_recent(1);
    assert_eq!(ui.get_game_name(), "Two.zip with overlay.z64");
    for _ in 0..1000 {
        ui.invoke_observe(false);
        if ui.get_screen().choosing {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    ui.invoke_choose(ui.get_archive_key(), 0);
    assert_eq!(ui.get_game_name(), "One.z64 with overlay.z64");
    app::Desktop::finish(app).unwrap();

    // A damaged list warns like other settings, and stays as it was.
    std::fs::write(profile.join("recent.bin"), b"damaged").unwrap();
    let ui = AppWindow::new().unwrap();
    let app = app::Desktop::connect(
        &ui,
        Startup {
            profile: profile.clone(),
            brand: None,
            game: None,
            portable: false,
            exit_after_game: false,
            fullscreen: false,
            add_on: None,
        },
    )
    .unwrap();
    assert_ne!(ui.get_settings_warning(), "");
    assert_eq!(ui.get_recent_games().row_count(), 0);
    app::Desktop::finish(app).unwrap();
    assert_eq!(
        std::fs::read(profile.join("recent.bin")).unwrap(),
        b"damaged"
    );
}

#[test]
fn update_row_on_home() {
    i_slint_backend_testing::init_no_event_loop();
    let settle =
        || i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(50));
    let ui = AppWindow::new().unwrap();
    ui.window().set_size(LogicalSize::new(1060., 690.));
    ui.set_screen(Screen {
        home: true,
        ..Default::default()
    });
    let asked = std::rc::Rc::new(std::cell::Cell::new(0));
    let count = asked.clone();
    ui.on_check_updates(move || count.set(count.get() + 1));
    let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let pages = opened.clone();
    ui.on_open_page(move |page| {
        pages.borrow_mut().push(page.to_string());
        true
    });
    ui.show().unwrap();
    settle();
    button(&ui, "Check for updates").invoke_accessible_default_action();
    assert_eq!(asked.get(), 1);

    let view = |step, page: &str| UpdateView {
        step,
        newest: "0.1.0-preview.15".into(),
        own: "0.1.0-preview.14".into(),
        page: page.into(),
    };
    let page = "https://github.com/boburning/pinch64/releases/tag/v0.1.0-preview.15";
    let open = "Open the page of 0.1.0-preview.15…";
    for (step, page, caption, text) in [
        (UpdateStep::Asking, "", "Checking for updates…", ""),
        (
            UpdateStep::Newer,
            page,
            open,
            "0.1.0-preview.15 is out. You have 0.1.0-preview.14.",
        ),
        (
            UpdateStep::Unpublished,
            page,
            open,
            "The newest release is 0.1.0-preview.15. This Pinch64 isn’t one of the published builds.",
        ),
        (
            UpdateStep::Newest,
            "",
            "Check for updates",
            "You have the newest release, 0.1.0-preview.15.",
        ),
        (
            UpdateStep::Failed,
            "",
            "Check for updates",
            "Couldn’t get an answer from GitHub. Check your internet connection, or try again later.",
        ),
    ] {
        ui.set_updates(view(step, page));
        settle();
        let row = button(&ui, caption);
        // A second voice beside the announcement.
        assert_eq!(row.accessible_description().unwrap(), "");
        if !text.is_empty() {
            let shown = ElementHandle::find_by_accessible_label(&ui, text).count();
            assert_eq!(shown, 2, "{text}");
        }
        // Only a release worth a visit is opened, and it isn't asked for.
        asked.set(0);
        row.invoke_accessible_default_action();
        assert_eq!(asked.get(), i32::from(page.is_empty()), "{caption}");
        let expected: &[&str] = if page.is_empty() { &[] } else { &[page] };
        assert_eq!(opened.take(), expected, "{caption}");
    }

    // Home still shows the answer after a game, but doesn't say it again.
    let count = |text: &str| ElementHandle::find_by_accessible_label(&ui, text).count();
    let failed =
        "Couldn’t get an answer from GitHub. Check your internet connection, or try again later.";
    let screen = |home| Screen {
        home,
        playing: !home,
        ..Default::default()
    };
    ui.set_updates(view(UpdateStep::Failed, ""));
    for (home, shown) in [(false, 0), (true, 1)] {
        ui.set_screen(screen(home));
        settle();
        assert_eq!(count(failed), shown);
    }

    // An answer that comes during a game isn't said over it.
    ui.set_updates(view(UpdateStep::Asking, ""));
    ui.set_screen(screen(false));
    settle();
    ui.set_updates(view(UpdateStep::Failed, ""));
    settle();
    assert_eq!(count(failed), 0);
    ui.set_screen(screen(true));
    settle();
    assert_eq!(count(failed), 1);

    // Without a browser, the page's address is there until Home is left.
    ui.on_open_page(|_| false);
    ui.set_updates(view(UpdateStep::Newer, page));
    settle();
    button(&ui, open).invoke_accessible_default_action();
    settle();
    let unopened = format!("Couldn’t open your browser. The page is {page}");
    assert_eq!(count(&unopened), 2);
    ui.set_screen(screen(false));
    settle();
    ui.set_screen(screen(true));
    settle();
    assert_eq!(count(&unopened), 0);
    assert_eq!(
        count("0.1.0-preview.15 is out. You have 0.1.0-preview.14."),
        1
    );
}

#[test]
fn open_with_row_on_home() {
    i_slint_backend_testing::init_no_event_loop();
    let settle =
        || i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(50));
    let ui = AppWindow::new().unwrap();
    ui.window().set_size(LogicalSize::new(1060., 690.));
    let home = |home| Screen {
        home,
        ..Default::default()
    };
    ui.set_screen(home(true));
    let pressed = std::rc::Rc::new(std::cell::Cell::new(0));
    let count = pressed.clone();
    ui.on_change_open_with(move || count.set(count.get() + 1));
    ui.show().unwrap();
    settle();
    let shown = |text: &str| ElementHandle::find_by_accessible_label(&ui, text).count();
    let open = "Open N64 files with Pinch64";
    let stop = "Stop opening N64 files with Pinch64";
    // Systems without it don't show it.
    assert_eq!(shown(open), 0);
    let failed = "Couldn’t change which applications open N64 files. Check the folder /apps";
    for (state, step, caption, text) in [
        (OpenWithState::Nowhere, OpenWithStep::Idle, open, ""),
        (
            OpenWithState::Nowhere,
            OpenWithStep::Working,
            "Changing how N64 files open…",
            "",
        ),
        (
            OpenWithState::This,
            OpenWithStep::Opens,
            stop,
            "Your file manager now opens N64 files (.z64, .n64 and .v64) with Pinch64.",
        ),
        (
            OpenWithState::This,
            OpenWithStep::Offered,
            stop,
            "Your file manager now lists Pinch64 under “Open with” for N64 files (.z64, .n64 and .v64). Another application still opens them by default.",
        ),
        (
            OpenWithState::This,
            OpenWithStep::Unchosen,
            stop,
            "Your file manager now lists Pinch64 under “Open with” for N64 files (.z64, .n64 and .v64). To open them with a double-click, choose Pinch64 there as the app to always use.",
        ),
        (
            OpenWithState::Nowhere,
            OpenWithStep::Removed,
            open,
            "Your file manager no longer lists Pinch64 for N64 files.",
        ),
        (
            OpenWithState::Nowhere,
            OpenWithStep::NoTools,
            open,
            "Nothing was changed, because system tools are missing. Install desktop-file-utils and GLib’s gio command, then try again.",
        ),
        (
            OpenWithState::Nowhere,
            OpenWithStep::DefaultNotKept,
            open,
            "Pinch64 wasn’t added, because the application that opens N64 files now wouldn’t have stayed the default.",
        ),
        (
            OpenWithState::Nowhere,
            OpenWithStep::Refused,
            open,
            "Your desktop doesn’t accept Pinch64 for N64 files. This can come from removing it from “Open with” before.",
        ),
        (
            OpenWithState::Other,
            OpenWithStep::Changed,
            "Open N64 files with this Pinch64",
            "Nothing was changed. Another Pinch64 window changed this in the meantime, so check the button and choose again if you like.",
        ),
        (
            OpenWithState::Other,
            OpenWithStep::Failed,
            "Open N64 files with this Pinch64",
            failed,
        ),
    ] {
        ui.set_open_with(OpenWithView {
            state,
            step,
            folder: "/apps".into(),
        });
        settle();
        pressed.set(0);
        let row = button(&ui, caption);
        // A second voice beside the announcement.
        assert_eq!(row.accessible_description().unwrap(), "");
        row.invoke_accessible_default_action();
        assert_eq!(pressed.get(), 1, "{caption}");
        if !text.is_empty() {
            // The line and its announcement.
            assert_eq!(shown(text), 2, "{text}");
        }
    }
    // Where there is no folder to look at.
    ui.set_open_with(OpenWithView {
        state: OpenWithState::Other,
        step: OpenWithStep::Failed,
        ..Default::default()
    });
    settle();
    let later = "Couldn’t change which applications open N64 files. Try again later.";
    assert_eq!(shown(later), 2);
    ui.set_open_with(OpenWithView {
        state: OpenWithState::Other,
        step: OpenWithStep::Failed,
        folder: "/apps".into(),
    });
    // It stays on Home after a game, but isn't said again.
    ui.set_screen(home(false));
    settle();
    assert_eq!(shown(failed), 0);
    ui.set_screen(home(true));
    settle();
    assert_eq!(shown(failed), 1);
}
