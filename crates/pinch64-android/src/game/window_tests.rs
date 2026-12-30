// SPDX-License-Identifier: GPL-3.0-or-later

//! Drive the NativeActivity's real window. A synthetic click alone can
//! reach an off-screen control, so locate the targets in rendered pixels.

use super::{Game, guest};
use crate::window::GameWindow;
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, PhysicalSize, Rgba8Pixel, SharedPixelBuffer};
use std::cell::RefCell;
use std::rc::Rc;

struct Screen;

impl Platform for Screen {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer))
    }
}

fn refusal(header: &[u8; 5], medium: &str, cause: &str) -> String {
    let dir = tempfile::tempdir().unwrap();
    let mut rom = guest::rom(guest::refusal());
    rom[0x3b..0x40].copy_from_slice(header);
    let path = dir.path().join(pinch64_host::sha256_hex(&rom));
    std::fs::write(path.with_extension(medium), b"wrong size").unwrap();
    let error = Game::open(dir.path(), rom).err().expect("unsafe progress");
    assert!(error.contains(cause), "unexpected refusal: {error}");
    error
}

fn snapshot(ui: &GameWindow) -> SharedPixelBuffer<Rgba8Pixel> {
    slint::platform::update_timers_and_animations();
    ui.window().take_snapshot().unwrap()
}

// Skip the header for the mint button (the name shares its color).
fn bounds(
    image: &SharedPixelBuffer<Rgba8Pixel>,
    color: u32,
    skip: usize,
) -> (usize, usize, usize, usize) {
    let [_, r, g, b] = color.to_be_bytes();
    let matches = |p: &Rgba8Pixel| *p == Rgba8Pixel::new(r, g, b, 255);
    let width = image.width() as usize;
    let (mut left, mut top, mut right, mut bottom) = (width, image.height() as usize, 0, 0);
    for (y, row) in image.as_slice().chunks_exact(width).enumerate().skip(skip) {
        if let Some(x) = row.iter().position(matches) {
            left = left.min(x);
            top = top.min(y);
            right = right.max(row.iter().rposition(matches).unwrap() + 1);
            bottom = y + 1;
        }
    }
    (
        left,
        top,
        right.saturating_sub(left),
        bottom.saturating_sub(top),
    )
}

fn tap(ui: &GameWindow, position: LogicalPosition) {
    let button = PointerEventButton::Left;
    ui.window()
        .dispatch_event(WindowEvent::PointerPressed { position, button });
    ui.window()
        .dispatch_event(WindowEvent::PointerReleased { position, button });
}

#[test]
fn stopped_window_keeps_both_open_routes_after_a_save_error() {
    slint::platform::set_platform(Box::new(Screen)).unwrap();
    let ui = GameWindow::new().unwrap();
    let requests = Rc::new(RefCell::new(Vec::new()));
    let observed = requests.clone();
    ui.on_open_game(move |shortcut| observed.borrow_mut().push(shortcut));
    ui.show().unwrap();

    for message in [
        refusal(b"NP4E\0", "sav", "cartridge save"),
        refusal(b"NEDE\0", "sav", "no save board"),
        refusal(b"NP4E\0", "mpk", "Controller Pak"),
        ui.get_message().to_string(),
    ] {
        ui.set_message(message.as_str().into());
        for (width, height) in [
            (512, 268),
            (480, 240),
            (320, 268),
            (320, 568),
            (360, 800),
            (420, 400),
            (568, 320),
            (640, 360),
            (800, 360),
        ] {
            // Compare the same wrapped message with enough room to show
            // every line. Allow for subpixel placement of the first glyph.
            ui.window().set_size(PhysicalSize::new(width, 800));
            let full = bounds(&snapshot(&ui), 0xc9d2dd, 56).3;
            ui.window().set_size(PhysicalSize::new(width, height));
            let image = snapshot(&ui);
            let (x, y, w, h) = bounds(&image, 0x293846, 0);
            assert_eq!((w, h), (136, 48), "shortcut at {width}×{height}");
            let shortcut = LogicalPosition::new((x + w / 2) as f32, (y + h / 2) as f32);
            let (_, title, _, lines) = bounds(&image, 0xf5f8fc, y + h);
            let (_, text, _, ink) = bounds(&image, 0xc9d2dd, y + h);
            let (x, y, w, h) = bounds(&image, 0x67f5c7, y + h);
            assert_eq!((w, h), (188, 54), "Open at {width}×{height}: {message}");
            assert!(ink > 0 && ink.abs_diff(full) <= 2 && text + ink < y);
            assert!(lines == 0 || title + lines < text);
            if height >= 400 {
                assert!(lines > 0);
            }
            let open = LogicalPosition::new((x + w / 2) as f32, (y + h / 2) as f32);
            tap(&ui, shortcut);
            assert_eq!(requests.take(), [true]);
            ui.set_busy(true);
            tap(&ui, shortcut);
            tap(&ui, open);
            assert!(requests.take().is_empty());
            ui.set_busy(false);
            tap(&ui, open);
            assert_eq!(requests.take(), [false]);
        }
    }

    // Render the shorter busy label before focus returns. On the phone the
    // final letter of "Open game" could be clipped to the old text width.
    ui.window().set_size(PhysicalSize::new(480, 240));
    ui.set_message("Open canceled.".into());
    let label = bounds(&snapshot(&ui), 0x102229, 56);
    assert!(label.2 > 0);
    ui.set_busy(true);
    ui.set_message("Choose a cartridge file.".into());
    ui.window()
        .dispatch_event(WindowEvent::WindowActiveChanged(false));
    assert!(bounds(&snapshot(&ui), 0x9dabb4, 56).2 > 0);
    ui.window()
        .dispatch_event(WindowEvent::WindowActiveChanged(true));
    ui.set_message("Open canceled.".into());
    ui.set_busy(false);
    assert_eq!(bounds(&snapshot(&ui), 0x102229, 56), label);

    // An even longer error can scroll to the hint. The next error must
    // start at the top, even when the content height doesn't change.
    ui.window().set_size(PhysicalSize::new(320, 230));
    ui.set_message("Cannot open\n2\n3\n4\n5\n6\n7".into());
    let hint_visible = |image: &SharedPixelBuffer<Rgba8Pixel>| bounds(image, 0xabbcc9, 56).2 > 0;
    assert!(!hint_visible(&snapshot(&ui)));
    let button = PointerEventButton::Left;
    let point = |y| LogicalPosition::new(160., y);
    ui.window().dispatch_event(WindowEvent::PointerPressed {
        position: point(150.),
        button,
    });
    for y in [130., 90., 45., 10.] {
        ui.window()
            .dispatch_event(WindowEvent::PointerMoved { position: point(y) });
    }
    ui.window().dispatch_event(WindowEvent::PointerReleased {
        position: point(10.),
        button,
    });
    let scrolled = snapshot(&ui);
    assert!(hint_visible(&scrolled));
    assert_eq!(bounds(&scrolled, 0x67f5c7, 56).3, 54);
    ui.set_message("Cannot draw\n2\n3\n4\n5\n6\n7".into());
    assert!(!hint_visible(&snapshot(&ui)));
    assert!(requests.take().is_empty());
}
