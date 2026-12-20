// SPDX-License-Identifier: GPL-3.0-or-later

//! A game drop is one copy-capable local file, accepted only on idle Home.
//! Winit 0.30 reports each path separately and discards the allowed actions.

use std::{
    cell::RefCell,
    path::PathBuf,
    rc::{Rc, Weak},
};

use slint::ComponentHandle;
use slint::winit_030::{
    WinitWindowAccessor,
    winit::{
        event::WindowEvent,
        raw_window_handle::{HasWindowHandle, RawWindowHandle},
    },
};

use super::{AppWindow, Desktop, GameOpen};

#[cfg(windows)]
mod ole;
#[cfg(target_os = "linux")]
mod x11;

#[derive(Clone)]
struct Target {
    state: Weak<RefCell<Desktop>>,
    window: slint::Weak<AppWindow>,
}

impl Target {
    fn ready(&self) -> bool {
        self.state
            .upgrade()
            .is_some_and(|state| state.try_borrow().is_ok_and(|app| app.idle()))
    }

    fn open(&self, path: PathBuf) -> bool {
        let (Some(state), Some(ui)) = (self.state.upgrade(), self.window.upgrade()) else {
            return false;
        };
        state
            .try_borrow_mut()
            .is_ok_and(|mut app| app.open(&ui, path, GameOpen::Drop))
    }
}

pub(super) struct Site {
    target: Target,
    attached: bool,
    #[cfg(target_os = "linux")]
    listener: x11::Listener,
}

impl Site {
    pub(super) fn new(state: &Rc<RefCell<Desktop>>, ui: &AppWindow) -> Self {
        Self {
            target: Target {
                state: Rc::downgrade(state),
                window: ui.as_weak(),
            },
            attached: false,
            #[cfg(target_os = "linux")]
            listener: x11::Listener::default(),
        }
    }

    // Slint can defer creating the native window until its event loop runs.
    // Never hold a strong window or desktop reference across callbacks.
    pub(super) fn attach(&mut self, window: &slint::Window, event: &WindowEvent) {
        if matches!(event, WindowEvent::Destroyed) {
            self.attached = false;
            #[cfg(target_os = "linux")]
            {
                self.listener = x11::Listener::default();
            }
            return;
        }
        if self.attached {
            return;
        }
        self.attached = window
            .with_winit_window(|w| {
                let Ok(handle) = w.window_handle() else {
                    return false;
                };
                match handle.as_raw() {
                    #[cfg(windows)]
                    RawWindowHandle::Win32(h) => {
                        if ole::install(h.hwnd, self.target.clone()).is_err() {
                            eprintln!("Game drop unavailable. Use Open game.");
                        }
                    }
                    #[cfg(target_os = "linux")]
                    RawWindowHandle::Xlib(h) => {
                        self.listener = x11::listen(h.window as u32, self.target.clone());
                    }
                    #[cfg(target_os = "linux")]
                    RawWindowHandle::Xcb(h) => {
                        self.listener = x11::listen(h.window.get(), self.target.clone());
                    }
                    _ => {}
                }
                true
            })
            .unwrap_or(false);
    }
}
