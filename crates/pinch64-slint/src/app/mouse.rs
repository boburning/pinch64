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
mod windows;

#[derive(Default)]
pub(super) struct Capture {
    input: Option<Arc<Mutex<Input>>>,
    attempted: bool,
    announced: bool,
}

#[derive(Default)]
struct Input {
    dx: i32,
    dy: i32,
    left: bool,
    right: bool,
    ready: bool,
    ticks: u64,
    advanced: Option<Instant>,
    heartbeat: Option<Instant>,
}

impl Input {
    fn update(&mut self, ticks: u64) {
        let now = Instant::now();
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
            input.lock().unwrap().heartbeat = None;
            player.release_mouse();
        }
        self.attempted = false;
        self.announced = false;
    }

    pub(super) fn escape(&mut self, player: &Player) {
        self.stop(player);
        self.attempted = true;
    }

    fn start(&mut self, handle: RawWindowHandle, ticks: u64) {
        self.attempted = true;
        let input = Arc::new(Mutex::new(Input::default()));
        input.lock().unwrap().update(ticks);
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
    pub(super) fn follow_mouse(&mut self, ui: &AppWindow) {
        if !self
            .view
            .installed_paks
            .contains(&pinch64_player::PakChoice::Mouse)
            || self.context() != Context::Game
            || self.view.hold.is_some()
            || self.view.rewind.is_some()
        {
            self.mouse.stop(&self.player);
            return;
        }
        let messages = ui.global::<crate::PlayerMessages>();
        if !self.mouse.attempted {
            ui.window().with_winit_window(|w| {
                if let Ok(handle) = w.window_handle() {
                    self.mouse.start(handle.as_raw(), self.view.guest_ticks);
                }
            });
        } else if !self.mouse.running() {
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
            self.player.mouse_motion(dx, dy, left, right);
            if ready && !self.mouse.announced {
                self.mouse.announced = true;
                self.tell(messages.get_mouse_held());
            }
        } else {
            self.mouse.escape(&self.player);
            self.tell_fitting(
                messages.get_mouse_failed(),
                messages.get_mouse_brief(),
                super::quick::OFFER,
            );
        }
    }
}
