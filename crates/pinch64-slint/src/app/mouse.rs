// SPDX-License-Identifier: GPL-3.0-or-later

//! The grab belongs to a separate thread. Neither a blocked window event
//! loop nor a stalled guest can keep it alive indefinitely.
use super::{AppWindow, Context, Desktop, Player};
use slint::{
    ComponentHandle,
    winit_030::{
        WinitWindowAccessor,
        winit::raw_window_handle::{HasWindowHandle, RawWindowHandle},
    },
};
use std::{
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
pub(crate) mod windows;

#[derive(Default)]
pub(super) struct Capture {
    input: Option<Arc<Mutex<Input>>>,
    pressed: bool,
    accepted: bool,
    attempted: bool,
    announced: bool,
    failed: bool,
}

#[derive(Default)]
struct Input {
    dx: i32,
    dy: i32,
    left: bool,
    right: bool,
    ready: bool,
    #[cfg(windows)]
    removed: bool,
    ticks: u64,
    advanced: Option<Instant>,
    heartbeat: Option<Instant>,
}

impl Input {
    fn update(&mut self, ticks: u64) {
        let now = Instant::now();
        #[cfg(windows)]
        if self.removed {
            return;
        }
        self.heartbeat = Some(now);
        if self.ticks != ticks || self.advanced.is_none() {
            self.ticks = ticks;
            self.advanced = Some(now);
        }
    }

    fn alive(&self) -> bool {
        self.heartbeat
            .is_some_and(|at| at.elapsed() < Duration::from_secs(1))
            && self
                .advanced
                .is_some_and(|at| at.elapsed() < Duration::from_secs(5))
    }

    fn add(&mut self, dx: i32, dy: i32, left: bool, right: bool) {
        self.dx = self.dx.saturating_add(dx);
        self.dy = self.dy.saturating_add(dy);
        self.left = left;
        self.right = right;
        self.ready = true;
    }
}

type Result = std::result::Result<(), Box<dyn std::error::Error>>;

impl Capture {
    pub(super) fn running(&self) -> bool {
        self.input.is_some()
    }

    pub(super) fn stop(&mut self, player: &Player) {
        if let Some(input) = self.input.take() {
            let mut state = input.lock().unwrap();
            state.heartbeat = None;
            player.release_mouse_with_motion(state.dx, state.dy);
        }
        self.pressed = false;
        self.accepted = false;
        self.attempted = false;
        self.announced = false;
        self.failed = false;
    }

    pub(super) fn escape(&mut self, player: &Player) {
        self.stop(player);
        self.attempted = true;
    }

    fn start(&mut self, handle: RawWindowHandle, ticks: u64) {
        self.attempted = true;
        let input = Arc::new(Mutex::new(Input::default()));
        input.lock().unwrap().update(ticks);
        #[cfg(windows)]
        windows::listen(&input);
        let shared = input.clone();
        let id = match handle {
            #[cfg(target_os = "linux")]
            RawWindowHandle::Xlib(h) => h.window as u32,
            #[cfg(target_os = "linux")]
            RawWindowHandle::Xcb(h) => h.window.get(),
            #[cfg(windows)]
            RawWindowHandle::Win32(h) => h.hwnd.get(),
            _ => return,
        };
        if thread::Builder::new()
            .name("N64 Mouse".into())
            .spawn(move || {
                #[cfg(target_os = "linux")]
                let _ = linux::capture(id, &shared);
                #[cfg(windows)]
                let _ = windows::capture(id, &shared);
            })
            .is_ok()
        {
            self.input = Some(input);
        }
    }
}

impl Desktop {
    fn automatic_mouse(&self) -> bool {
        use pinch64_player::{PakChoice, PakPreference};
        self.view
            .installed_paks
            .iter()
            .enumerate()
            .any(|(port, pak)| {
                *pak == PakChoice::Mouse
                    && self.view.requested_paks[port] != PakPreference::Manual(PakChoice::Mouse)
            })
    }

    // Start after release. X11 still holds the window's implicit grab
    // during a press, and the capture click must never reach guest A.
    pub(super) fn capture_click(&mut self, pressed: bool) -> bool {
        if self.context() != Context::Game
            || !self.automatic_mouse()
            || (self.view.movie == pinch64_player::MovieStatus::Watching && !self.view.practicing)
            || self.view.hold.is_some()
            || self.view.rewind.is_some()
        {
            self.mouse.pressed = false;
            return false;
        }
        if pressed {
            self.mouse.pressed = true;
            return true;
        }
        if !std::mem::take(&mut self.mouse.pressed) {
            return false;
        }
        self.mouse.announced = false;
        self.mouse.accepted = true;
        self.mouse.attempted = false;
        true
    }

    pub(super) fn follow_mouse(&mut self, ui: &AppWindow) {
        if !self
            .view
            .installed_paks
            .contains(&pinch64_player::PakChoice::Mouse)
            || (self.view.movie == pinch64_player::MovieStatus::Watching && !self.view.practicing)
            || self.context() != Context::Game
            || self.view.hold.is_some()
            || self.view.rewind.is_some()
        {
            self.mouse.stop(&self.player);
            return;
        }
        let messages = ui.global::<crate::PlayerMessages>();
        if self.automatic_mouse() && !self.mouse.accepted && !self.mouse.failed {
            if !self.mouse.announced && !self.mouse.attempted && self.current_notice().is_none() {
                self.mouse.announced = true;
                self.tell(messages.get_mouse_offer());
            }
            return;
        }
        if !self.mouse.attempted {
            ui.window().with_winit_window(|w| {
                if let Ok(handle) = w.window_handle() {
                    self.mouse.start(handle.as_raw(), self.view.guest_ticks);
                }
            });
        } else if !self.mouse.running() && !self.mouse.failed {
            return;
        }
        if let Some(input) = &self.mouse.input
            && Arc::strong_count(input) > 1
        {
            let (ready, dx, dy, left, right) = {
                let mut state = input.lock().unwrap();
                state.update(self.view.guest_ticks);
                let sample = (state.ready, state.dx, state.dy, state.left, state.right);
                state.dx = 0;
                state.dy = 0;
                sample
            };
            if ready {
                self.player.mouse_motion(dx, dy, left, right);
            }
            if ready && !self.mouse.announced && self.current_notice().is_none() {
                self.mouse.announced = true;
                self.tell(messages.get_mouse_held());
            }
        } else {
            self.mouse.escape(&self.player);
            self.mouse.failed = self.current_notice().is_some();
            if self.mouse.failed {
                return;
            }
            self.tell_fitting(
                messages.get_mouse_failed(),
                messages.get_mouse_brief(),
                super::quick::OFFER,
            );
        }
    }
}

#[cfg(all(test, slint_inspection))]
#[test]
fn capture_feedback_waits_for_the_progress_notice() {
    i_slint_backend_testing::init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let (ui, app) = super::setup::folder::tests::connect(&root.path().join("profile"), false, None);
    let mut desktop = app.borrow_mut();
    desktop.view.phase = pinch64_player::Phase::Playing;
    desktop.view.pause_on_disconnect = true;
    desktop.view.missing_gamepads = 1;
    assert!(super::quick::primary_missing(&desktop.view));
    desktop.view.installed_paks[0] = pinch64_player::PakChoice::Mouse;
    assert!(!super::quick::primary_missing(&desktop.view));
    desktop.focused = true;
    desktop.game_focused = true;
    desktop.view.movie = pinch64_player::MovieStatus::Watching;
    desktop.follow_mouse(&ui);
    assert!(!desktop.mouse.attempted);
    desktop.view.practicing = true;
    desktop.follow_mouse(&ui);
    assert!(!desktop.mouse.attempted);
    assert_eq!(
        desktop.notice(),
        ui.global::<crate::PlayerMessages>().get_mouse_offer()
    );
    desktop.notice = None;
    assert!(!desktop.capture_click(false));
    assert!(desktop.capture_click(true));
    desktop.follow_mouse(&ui);
    assert!(!desktop.mouse.attempted);
    desktop.focused = false;
    desktop.follow_mouse(&ui);
    desktop.focused = true;
    assert!(!desktop.capture_click(false));
    assert!(desktop.capture_click(true));
    assert!(desktop.capture_click(false));
    desktop.tell("Continue available".into());
    desktop.follow_mouse(&ui);
    assert_eq!(desktop.notice(), "Continue available");
    assert_eq!(desktop.told.0, "Continue available");
    assert!(desktop.mouse.failed);
    desktop.notice = None;
    desktop.follow_mouse(&ui);
    assert_eq!(
        desktop.notice(),
        ui.global::<crate::PlayerMessages>().get_mouse_failed()
    );
    assert!(!desktop.mouse.failed);
    desktop.view.practicing = false;
    desktop.follow_mouse(&ui);
    assert!(!desktop.mouse.attempted);
}
