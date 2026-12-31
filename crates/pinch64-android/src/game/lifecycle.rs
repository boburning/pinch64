// SPDX-License-Identifier: GPL-3.0-or-later

//! Whether the current window can run the mounted guest. A configuration
//! change may preserve a focused window without another focus callback.

use crate::window::GameWindow;
use slint::platform::WindowEvent;
use slint::{ComponentHandle, Weak};

#[derive(Clone, Copy, Default)]
pub(super) struct Lifecycle {
    pub resumed: bool,
    pub focused: bool,
    pub surface: bool,
}

pub(super) enum Event {
    Resume { focused: bool },
    Pause,
    Focus(bool),
    Surface(bool),
}

impl Lifecycle {
    fn active(self) -> bool {
        self.resumed && self.focused && self.surface
    }

    pub fn dispatch(
        &mut self,
        event: Event,
        view: Option<&Weak<GameWindow>>,
        post: impl FnOnce(bool),
    ) {
        let Some(active) = self.update(event) else {
            return;
        };
        post(active);
        // Android can interrupt a touch without delivering its release.
        // Once suspension is queued, drop Slint's grab too. A release
        // would click the old control, possibly even End game.
        if !active && let Some(ui) = view.and_then(Weak::upgrade) {
            ui.window().dispatch_event(WindowEvent::PointerExited);
        }
    }

    fn update(&mut self, event: Event) -> Option<bool> {
        let was_active = self.active();
        match event {
            Event::Resume { focused } => {
                self.resumed = true;
                self.focused = focused;
            }
            Event::Pause => self.resumed = false,
            Event::Focus(focused) => self.focused = focused,
            Event::Surface(surface) => self.surface = surface,
        }
        let active = self.active();
        (active != was_active).then_some(active)
    }
}

#[cfg(test)]
mod tests {
    use super::{Event::*, Lifecycle};

    #[test]
    fn a_preserved_window_needs_no_second_focus_gain() {
        let mut window = Lifecycle::default();
        assert_eq!(window.update(Resume { focused: true }), None);
        assert_eq!(window.update(Surface(true)), Some(true));
        assert_eq!(window.update(Focus(true)), None);
        assert_eq!(window.update(Focus(false)), Some(false));
        assert_eq!(window.update(Surface(false)), None);
        assert_eq!(window.update(Surface(true)), None);
        assert_eq!(window.update(Focus(true)), Some(true));
        assert_eq!(window.update(Pause), Some(false));
        // A dialog can still cover a resumed activity.
        assert_eq!(window.update(Resume { focused: false }), None);
        assert_eq!(window.update(Focus(true)), Some(true));
    }

    #[test]
    fn a_late_surface_or_focus_change_cannot_revive_a_paused_window() {
        let mut window = Lifecycle::default();
        assert_eq!(window.update(Resume { focused: true }), None);
        assert_eq!(window.update(Pause), None);
        assert_eq!(window.update(Surface(true)), None);
        assert_eq!(window.update(Focus(true)), None);
        assert_eq!(window.update(Resume { focused: true }), Some(true));
        assert_eq!(window.update(Surface(false)), Some(false));
        assert_eq!(window.update(Surface(true)), Some(true));
    }
}
