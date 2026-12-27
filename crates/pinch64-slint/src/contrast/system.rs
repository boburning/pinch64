// SPDX-License-Identifier: GPL-3.0-or-later

use slint::{Color, ComponentHandle};
use windows::Foundation::TypedEventHandler;
use windows::UI::ViewManagement::{AccessibilitySettings, UIElementType, UISettings};

use crate::{AppWindow, SystemColors, Theme};

pub struct Watch {
    accessibility: AccessibilitySettings,
    colors: UISettings,
    enabled: Option<i64>,
    palette: Option<i64>,
    text: Option<i64>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        if let Some(token) = self.enabled {
            let _ = self.accessibility.RemoveHighContrastChanged(token);
        }
        if let Some(token) = self.palette {
            let _ = self.colors.RemoveColorValuesChanged(token);
        }
        if let Some(token) = self.text {
            let _ = self.colors.RemoveTextScaleFactorChanged(token);
        }
    }
}

fn system_colors(settings: &UISettings) -> windows::core::Result<SystemColors> {
    let get = |role| {
        settings
            .UIElementColor(role)
            .map(|c| Color::from_rgb_u8(c.R, c.G, c.B))
    };
    Ok(SystemColors {
        active: true,
        window: get(UIElementType::Window)?,
        text: get(UIElementType::WindowText)?,
        button: get(UIElementType::ButtonFace)?,
        button_text: get(UIElementType::ButtonText)?,
        disabled: get(UIElementType::GrayText)?,
        highlight: get(UIElementType::Highlight)?,
        highlighted_text: get(UIElementType::HighlightText)?,
    })
}

fn apply(ui: &AppWindow, accessibility: &AccessibilitySettings, colors: &UISettings) {
    if let Ok(scale) = colors.TextScaleFactor() {
        ui.set_desktop_text(scale as f32);
    }
    let Ok(high) = accessibility.HighContrast() else {
        return;
    };
    let theme = ui.global::<Theme>();
    if high {
        // Use the built-in contrast colors if any one system role is missing.
        theme.set_system_colors(system_colors(colors).unwrap_or_default());
    }
    theme.set_high_contrast(high);
}

fn refresh(ui: AppWindow) {
    if let (Ok(accessibility), Ok(colors)) = (AccessibilitySettings::new(), UISettings::new()) {
        apply(&ui, &accessibility, &colors);
    }
}

pub fn watch(ui: &AppWindow) -> Option<Watch> {
    let accessibility = AccessibilitySettings::new().ok()?;
    let colors = UISettings::new().ok()?;
    // WinRT can notify on other threads. Re-read the current values on the
    // event loop instead of delivering an older palette over a newer one.
    let weak = ui.as_weak();
    let enabled = accessibility
        .HighContrastChanged(&TypedEventHandler::new(move |_, _| {
            let _ = weak.upgrade_in_event_loop(refresh);
            Ok(())
        }))
        .ok();
    let weak = ui.as_weak();
    let palette = colors
        .ColorValuesChanged(&TypedEventHandler::new(move |_, _| {
            let _ = weak.upgrade_in_event_loop(refresh);
            Ok(())
        }))
        .ok();
    let weak = ui.as_weak();
    let text = colors
        .TextScaleFactorChanged(&TypedEventHandler::new(move |_, _| {
            let _ = weak.upgrade_in_event_loop(refresh);
            Ok(())
        }))
        .ok();
    apply(ui, &accessibility, &colors);
    Some(Watch {
        accessibility,
        colors,
        enabled,
        palette,
        text,
    })
}
