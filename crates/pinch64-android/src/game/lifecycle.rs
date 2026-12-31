// SPDX-License-Identifier: GPL-3.0-or-later

//! Whether the current window can run the mounted guest. A configuration
//! change may preserve a focused window without another focus callback.

use crate::window::GameWindow;
use i_slint_core::input::TouchPhase;
use i_slint_core::lengths::LogicalPoint;
use slint::platform::{InternalEvent, WindowEvent};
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
        // Queue all synthetic releases while the worker ignores input.
        // A delayed Down can also reach Slint during the interruption.
        if active {
            cancel_touches(view);
            post(true);
        } else {
            post(false);
            cancel_touches(view);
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

fn cancel_touches(view: Option<&Weak<GameWindow>>) {
    let Some(ui) = view.and_then(Weak::upgrade) else {
        return;
    };
    let window = ui.window();
    // Cancel the grab without clicking the old control. Slint 1.19.1
    // can emit a release even for a canceled touch.
    window.dispatch_event(WindowEvent::PointerExited);

    // PointerExited alone leaves the gesture recognizer tracking the old
    // finger. A different ID would look like a second finger on return.
    // Slint exposes neither the active IDs nor a cancel-all event. Use the
    // backend's touch path for Android's bounded ID range (MAX_POINTER_ID).
    // Unknown IDs are ignored. Keep any release outside the window.
    for id in 0..=31 {
        window.dispatch_event(WindowEvent::internal(InternalEvent::Touch {
            id,
            position: LogicalPoint::new(-1., -1.),
            phase: TouchPhase::Cancelled,
            event_time: None,
            history: Default::default(),
        }));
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
