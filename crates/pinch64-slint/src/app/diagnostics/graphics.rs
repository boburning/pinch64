// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::Cell;
use std::rc::Rc;

use slint::wgpu_30::wgpu::Backend;
use slint::winit_030::WinitWindowAccessor;
use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::{GraphicsAPI, RenderingState, SetRenderingNotifierError, Window};

use crate::report::Ui;

const UNKNOWN: &str = "unavailable";

/// Installed only if the user opens diagnostics. In Slint 1.19 the
/// FemtoVG notifier needs a separate background flush on every redraw.
/// Never install it in an ordinary play or timing run.
#[derive(Default)]
pub(super) struct Graphics {
    initialized: bool,
    surface: Rc<Cell<Option<(&'static str, &'static str)>>>,
}

impl Graphics {
    pub(super) fn request(&mut self, window: &Window) {
        if !self.initialized {
            self.initialized = true;
            if !window.has_winit_window() {
                // A test or headless surface is not evidence of native UI.
                self.surface.set(Some((UNKNOWN, UNKNOWN)));
                return;
            }
            let surface = self.surface.clone();
            let result = window.set_rendering_notifier(move |state, api| {
                if matches!(state, RenderingState::RenderingTeardown) {
                    surface.set(None);
                } else if surface.get().is_none() || matches!(state, RenderingState::RenderingSetup)
                {
                    surface.set(Some(device(api)));
                }
            });
            if let Err(error) = result {
                // Of the two compiled Winit renderers, only the software
                // renderer lacks notifiers. Unknown errors prove neither.
                self.surface.set(Some(match error {
                    SetRenderingNotifierError::Unsupported => ("software", "software"),
                    _ => (UNKNOWN, UNKNOWN),
                }));
            }
        }
        if self.surface.get().is_none() {
            window.request_redraw();
        }
    }

    pub(super) fn observed(&self) -> bool {
        self.surface.get().is_some()
    }

    pub(super) fn read(&self, window: &Window) -> Ui {
        let platform =
            window.with_winit_window(|w| match w.window_handle().ok().map(|h| h.as_raw()) {
                Some(RawWindowHandle::Xlib(_) | RawWindowHandle::Xcb(_)) => "x11",
                Some(RawWindowHandle::Wayland(_)) => "wayland",
                Some(RawWindowHandle::Win32(_)) => "win32",
                _ => UNKNOWN,
            });
        let (renderer, graphics_api) = self.surface.get().unwrap_or((UNKNOWN, UNKNOWN));
        Ui {
            backend: if platform.is_some() { "winit" } else { UNKNOWN },
            window_system: platform.unwrap_or(UNKNOWN),
            renderer,
            graphics_api,
        }
    }
}

fn device(api: &GraphicsAPI<'_>) -> (&'static str, &'static str) {
    let GraphicsAPI::WGPU30 { device, .. } = api else {
        return (UNKNOWN, UNKNOWN);
    };
    let backend = match device.adapter_info().backend {
        Backend::Vulkan => "vulkan",
        Backend::Dx12 => "dx12",
        Backend::Metal => "metal",
        Backend::Gl => "gl",
        _ => UNKNOWN,
    };
    ("femtovg-wgpu", backend)
}
