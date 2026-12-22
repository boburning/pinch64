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

// The desktop owns the only strong reference until the next offer or
// departure from idle Home. Neither a file manager nor a nested OLE dialog
// can extend the validity of a pending action.
#[derive(Default)]
pub(super) struct Generation {
    #[cfg(target_os = "linux")]
    pending: std::cell::Cell<Option<x11::Completion>>,
}

struct Offer {
    target: Target,
    key: Weak<Generation>,
}

impl Target {
    fn begin(&self) -> Option<Offer> {
        let state = self.state.upgrade()?;
        let mut app = state.try_borrow_mut().ok()?;
        if !app.idle() {
            return None;
        }
        Some(Offer {
            target: self.clone(),
            key: Rc::downgrade(app.drop_offer.insert(Rc::default())),
        })
    }
}

impl Offer {
    fn current(&self) -> bool {
        self.key.strong_count() != 0
    }

    fn open(self, path: PathBuf) -> bool {
        let (Some(state), Some(ui)) = (self.target.state.upgrade(), self.target.window.upgrade())
        else {
            return false;
        };
        state.try_borrow_mut().is_ok_and(|mut app| {
            if !self.current() {
                return false;
            }
            app.drop_offer = None;
            app.open(&ui, path, None, GameOpen::Drop)
        })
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
                if let Some(state) = self.target.state.upgrade() {
                    state.borrow_mut().drop_offer = None;
                }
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
