// SPDX-License-Identifier: GPL-3.0-or-later

use std::{io, path::Path};

use pinch64_player::WindowSettings;
use slint::winit_030::{WinitWindowAccessor, winit::event::WindowEvent};

// AppWindow's preferred size is also the fallback if no monitor is known.
const DEFAULT: WindowSettings = WindowSettings {
    width: 1060,
    height: 690,
    maximized: false,
};

/// Leave room for the title bar, borders and a desktop panel. Winit exposes
/// monitor dimensions, not the work area. Never go below AppWindow's minimum.
fn fit(mut size: WindowSettings, monitor: Option<(u16, u16)>) -> WindowSettings {
    let (width, height) = monitor
        .map(|(w, h)| (w.saturating_sub(32), h.saturating_sub(80)))
        .unwrap_or((DEFAULT.width, DEFAULT.height));
    size.width = size.width.clamp(420, width.max(420));
    size.height = size.height.clamp(400, height.max(400));
    size
}

pub(super) struct Placement {
    saved: io::Result<Option<WindowSettings>>,
    initial: Option<WindowSettings>,
    current: WindowSettings,
}

impl Placement {
    pub(super) fn load(profile: &Path) -> Self {
        let saved = WindowSettings::load(profile);
        let current = match saved {
            Ok(Some(size)) => size,
            _ => DEFAULT,
        };
        Self {
            saved,
            initial: None,
            current,
        }
    }

    pub(super) fn readable(&self) -> bool {
        self.saved.is_ok()
    }

    pub(super) fn event(&mut self, window: &slint::Window, event: &WindowEvent) {
        // The native window and its actual screen can appear after show().
        // Once restored, this does no monitor queries or polling on redraw.
        if !(matches!(event, WindowEvent::Resized(_) | WindowEvent::CloseRequested)
            || self.initial.is_none() && matches!(event, WindowEvent::RedrawRequested))
            || window.is_fullscreen()
        {
            return;
        }
        window.with_winit_window(|native| {
            // The event filter runs before Slint updates the window state.
            // Sample size and state together, even for queued resize events.
            if native.fullscreen().is_some() || native.is_minimized() == Some(true) {
                return;
            }
            let scale = f64::from(window.scale_factor());
            let size = native.inner_size().to_logical::<u16>(scale);
            if size.width == 0 || size.height == 0 {
                return;
            }
            let maximized = native.is_maximized();
            let monitor = native.current_monitor().map(|m| {
                let size = m.size().to_logical::<u16>(scale);
                (size.width, size.height)
            });
            if self.initial.is_none() {
                let target = fit(self.current, monitor);
                self.initial = Some(target);
                self.current = target;
                if maximized {
                    self.current.maximized = true;
                    return;
                }
                if (size.width, size.height) != (target.width, target.height) {
                    window.set_size(slint::LogicalSize::new(
                        target.width.into(),
                        target.height.into(),
                    ));
                }
                if target.maximized {
                    window.set_maximized(true);
                }
                return;
            }
            self.remember(size.width, size.height, maximized, monitor);
        });
    }

    fn remember(&mut self, width: u16, height: u16, maximized: bool, monitor: Option<(u16, u16)>) {
        // The X11 window manager can enter fullscreen without either
        // fullscreen flag changing. A client covering the whole monitor
        // leaves no room for a normal window. Keep its prior state.
        if !maximized && monitor.is_some_and(|(w, h)| width >= w && height >= h) {
            return;
        }
        self.current.maximized = maximized;
        if !maximized && width >= 420 && height >= 400 {
            self.current.width = width;
            self.current.height = height;
        }
    }

    pub(super) fn save(self, profile: &Path) {
        if let Ok(previous) = self.saved
            && self.initial.is_some_and(|initial| initial != self.current)
            && self.current.save(profile, previous).is_err()
        {
            // Never unwind shutdown on a diagnostic write error either.
            use std::io::Write;
            let _ = writeln!(io::stderr(), "Could not confirm the window preference.");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_fits_a_smaller_screen_without_shrinking_below_the_minimum() {
        let saved = WindowSettings {
            width: 1800,
            height: 1200,
            maximized: true,
        };
        assert_eq!(fit(saved, Some((1920, 1440))), saved);
        let smaller = fit(saved, Some((1024, 768)));
        assert_eq!((smaller.width, smaller.height), (992, 688));
        assert!(smaller.maximized);
        let tiny = fit(saved, Some((300, 300)));
        assert_eq!((tiny.width, tiny.height), (420, 400));
        assert_eq!(fit(DEFAULT, None), DEFAULT);
    }

    #[test]
    fn desktop_fullscreen_does_not_replace_the_last_windowed_state() {
        let directory = tempfile::tempdir().unwrap();
        let mut window = Placement::load(directory.path());
        let monitor = Some((1600, 1050));
        window.remember(840, 560, false, monitor);
        for maximized in [false, true] {
            if maximized {
                window.remember(1600, 1020, true, monitor);
            }
            window.remember(1600, 1050, false, monitor);
            assert_eq!(window.current.maximized, maximized);
            assert_eq!((window.current.width, window.current.height), (840, 560));
        }
        window.remember(900, 600, false, monitor);
        assert!(!window.current.maximized);
        assert_eq!((window.current.width, window.current.height), (900, 600));
    }

    #[test]
    fn damaged_preference_still_uses_the_small_screen_fallback() {
        let directory = tempfile::tempdir().unwrap();
        let profile = directory.path();
        let path = profile.join("window.bin");
        std::fs::write(&path, b"unsupported").unwrap();
        let mut window = Placement::load(profile);
        assert!(!window.readable());
        assert_eq!(window.current, DEFAULT);
        let target = fit(window.current, Some((800, 600)));
        assert_eq!((target.width, target.height), (768, 520));
        window.initial = Some(target);
        window.remember(640, 480, false, Some((1920, 1080)));
        window.save(profile);
        assert_eq!(std::fs::read(&path).unwrap(), b"unsupported");
        assert!(!profile.join("window.lock").exists());
    }

    #[test]
    fn write_only_a_changed_preference_and_keep_the_last_normal_size() {
        let directory = tempfile::tempdir().unwrap();
        let profile = directory.path();
        let mut window = Placement::load(profile);
        window.initial = Some(DEFAULT);
        window.save(profile);
        assert!(profile.read_dir().unwrap().next().is_none());
        let mut window = Placement::load(profile);
        window.initial = Some(DEFAULT);
        window.remember(720, 480, false, Some((1920, 1080)));
        window.remember(1920, 1010, true, Some((1920, 1080)));
        assert!(profile.read_dir().unwrap().next().is_none());
        window.save(profile);
        let mut window = Placement::load(profile);
        assert_eq!((window.current.width, window.current.height), (720, 480));
        assert!(window.current.maximized);
        window.remember(720, 480, false, Some((1920, 1080)));
        assert!(!window.current.maximized);
    }
}
