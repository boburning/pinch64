// SPDX-License-Identifier: GPL-3.0-or-later

//! Hide the mouse pointer over the picture while it rests during play.
//! Slint changes a pointer only when the mouse does something, so this asks
//! the window itself.

use std::time::{Duration, Instant};

use slint::ComponentHandle;
use slint::winit_030::{
    WinitWindowAccessor,
    winit::{dpi::PhysicalPosition, event::WindowEvent},
};

use crate::AppWindow;

const REST: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(super) struct Pointer {
    at: Option<PhysicalPosition<f64>>,
    moved: Option<Instant>,
    hidden: bool,
}

impl Pointer {
    /// Whether the mouse was used, which shows the pointer again.
    fn event(&mut self, event: &WindowEvent, now: Instant) {
        match event {
            // Some systems repeat a position without any movement.
            WindowEvent::CursorMoved { position, .. } if self.at != Some(*position) => {
                self.at = Some(*position);
            }
            WindowEvent::MouseInput { .. } | WindowEvent::MouseWheel { .. } => {}
            WindowEvent::CursorLeft { .. } => self.at = None,
            _ => return,
        }
        self.moved = Some(now);
    }

    /// The pointer's new state, if it changes. `picture` is the top of the
    /// picture while the game has the keyboard and the gamepad.
    fn next(&mut self, picture: Option<f64>, now: Instant) -> Option<bool> {
        let over = picture.is_some_and(|top| self.at.is_some_and(|at| at.y >= top));
        if !over {
            // A game that goes on starts a new rest.
            self.moved = Some(now);
        }
        let hidden = over
            && self
                .moved
                .is_some_and(|moved| now.duration_since(moved) >= REST);
        (std::mem::replace(&mut self.hidden, hidden) != hidden).then_some(hidden)
    }
}

impl super::Desktop {
    pub(super) fn pointer_event(&mut self, ui: &AppWindow, event: &WindowEvent) {
        self.pointer.event(event, Instant::now());
        self.rest_pointer(ui);
    }

    pub(super) fn rest_pointer(&mut self, ui: &AppWindow) {
        // A quick load keeps the picture without a menu.
        let loading = self.quick.is_some_and(super::QuickRun::hides_menu) && self.focused;
        let picture = (loading || self.context() == super::Context::Game)
            .then(|| f64::from(ui.get_picture_top() * ui.window().scale_factor()));
        if let Some(hidden) = self.pointer.next(picture, Instant::now()) {
            ui.window()
                .with_winit_window(|window| window.set_cursor_visible(!hidden));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::winit_030::winit::event::{DeviceId, ElementState, MouseButton};

    const TOP: Option<f64> = Some(50.0);

    fn moved(x: f64, y: f64) -> WindowEvent {
        WindowEvent::CursorMoved {
            device_id: DeviceId::dummy(),
            position: PhysicalPosition::new(x, y),
        }
    }

    #[test]
    fn the_pointer_hides_after_a_rest_over_the_picture_and_returns_with_the_mouse() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut pointer = Pointer::default();
        assert_eq!(pointer.next(TOP, at(0)), None);
        pointer.event(&moved(10.0, 100.0), at(0));
        assert_eq!(pointer.next(TOP, at(1999)), None);
        assert_eq!(pointer.next(TOP, at(2000)), Some(true));
        assert_eq!(pointer.next(TOP, at(2008)), None);
        // The same place again is no movement.
        pointer.event(&moved(10.0, 100.0), at(3000));
        assert_eq!(pointer.next(TOP, at(3000)), None);
        pointer.event(&moved(11.0, 100.0), at(4000));
        assert_eq!(pointer.next(TOP, at(4000)), Some(false));
        assert_eq!(pointer.next(TOP, at(6000)), Some(true));
        pointer.event(
            &WindowEvent::MouseInput {
                device_id: DeviceId::dummy(),
                state: ElementState::Pressed,
                button: MouseButton::Left,
            },
            at(7000),
        );
        assert_eq!(pointer.next(TOP, at(7000)), Some(false));
    }

    #[test]
    fn a_pause_shows_the_pointer_and_play_starts_a_new_rest() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut pointer = Pointer::default();
        pointer.event(&moved(10.0, 100.0), at(0));
        assert_eq!(pointer.next(TOP, at(5000)), Some(true));
        assert_eq!(pointer.next(None, at(5008)), Some(false));
        assert_eq!(pointer.next(None, at(9000)), None);
        assert_eq!(pointer.next(TOP, at(9008)), None);
        assert_eq!(pointer.next(TOP, at(11000)), Some(true));
    }

    #[test]
    fn the_header_keeps_the_pointer() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut pointer = Pointer::default();
        pointer.event(&moved(10.0, 49.0), at(0));
        assert_eq!(pointer.next(TOP, at(9000)), None);
        // In fullscreen there is no header.
        assert_eq!(pointer.next(Some(0.0), at(11000)), Some(true));
    }
}
