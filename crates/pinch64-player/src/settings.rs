// SPDX-License-Identifier: GPL-3.0-or-later

use std::path::Path;

use pinch64_host::WriteStateError;
use pinch64_sdl::{keyboard, pad_bindings, stick_settings, toggles};

use crate::Player;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditResult {
    Saved,
    Invalid,
    Failed,
    /// The file was replaced. Keep using the new setting in this session.
    Unsynced,
}

impl EditResult {
    pub(crate) fn publish(result: Result<(), WriteStateError>, apply: impl FnOnce()) -> Self {
        let status = match result {
            Ok(()) => Self::Saved,
            Err(WriteStateError::BeforeReplacement(_)) => return Self::Failed,
            Err(WriteStateError::DirectorySync(_)) => Self::Unsynced,
        };
        apply();
        status
    }
}

/// Each unreadable file has its own warning and safe fallback. Reading a
/// profile never replaces an existing file.
pub struct SettingsStatus {
    pub keyboard: bool,
    pub pads: bool,
    pub sticks: bool,
    pub toggles: bool,
    pub hardware: bool,
}

impl Player {
    pub(crate) fn load_settings(&mut self, profile: &Path) -> SettingsStatus {
        let keys = keyboard::Bindings::load(profile);
        let pads = pad_bindings::Bindings::load(profile);
        let sticks = stick_settings::Settings::load(profile);
        let toggles = toggles::Settings::load(profile);
        let status = SettingsStatus {
            keyboard: keys.is_ok(),
            pads: pads.is_ok(),
            sticks: sticks.is_ok(),
            toggles: toggles.is_ok(),
            hardware: self.load_setup(profile),
        };
        self.key_bindings = keys.unwrap_or_default();
        self.pad_bindings = pads.unwrap_or_default();
        self.set_sticks(sticks.unwrap_or_default());
        self.set_toggles(toggles.unwrap_or_default());
        status
    }

    pub fn keys(&self) -> &[u8; 18] {
        &self.key_bindings.0
    }

    /// None restores the default keyboard map. Reassigning a key swaps the
    /// displaced action according to the shared bindings policy.
    pub fn change_key(&mut self, profile: &Path, binding: Option<(usize, u8)>) -> EditResult {
        if !self.can_edit_bindings() {
            return EditResult::Invalid;
        }
        let old = self.key_bindings;
        let next = match binding {
            None => keyboard::Bindings::default(),
            Some((index, key)) => {
                let Some(next) = old.bind(index, key) else {
                    return EditResult::Invalid;
                };
                next
            }
        };
        EditResult::publish(next.save(profile, old), || self.key_bindings = next)
    }

    /// Replace every key with a complete layout, such as a one-handed one.
    pub fn choose_key_layout(&mut self, profile: &Path, layout: keyboard::Layout) -> EditResult {
        if !self.can_edit_bindings() {
            return EditResult::Invalid;
        }
        let old = self.key_bindings;
        let next = keyboard::Bindings::layout(layout);
        EditResult::publish(next.save(profile, old), || self.key_bindings = next)
    }

    pub fn pad_source(&self, port: usize, action: usize) -> Option<u8> {
        self.pad_bindings.0.get(port)?.get(action).copied()
    }

    pub fn change_pad(
        &mut self,
        profile: &Path,
        port: usize,
        binding: Option<(usize, u8)>,
    ) -> EditResult {
        if !self.can_edit_bindings() {
            return EditResult::Invalid;
        }
        let old = self.pad_bindings;
        let next = match binding {
            Some((action, source)) => old.bind(port, action, source),
            None => old.reset(port),
        };
        let Some(next) = next else {
            return EditResult::Invalid;
        };
        EditResult::publish(next.save(profile, old), || self.pad_bindings = next)
    }

    pub fn stick_range(&self, port: usize) -> Option<[u8; 2]> {
        self.sticks().get(port)
    }

    pub fn change_stick(&mut self, profile: &Path, port: usize, dead: u8, full: u8) -> EditResult {
        if !self.can_edit_bindings() {
            return EditResult::Invalid;
        }
        let old = self.sticks();
        let Some(next) = old.with(port, dead, full) else {
            return EditResult::Invalid;
        };
        EditResult::publish(next.save(profile, old), || self.set_sticks(next))
    }

    /// The controller buttons that toggle on `port`, as a button mask.
    pub fn toggle_mask(&self, port: usize) -> Option<u16> {
        self.toggles().0.get(port).copied()
    }

    /// Save which buttons toggle on one port. Every latched button is
    /// released, on every port.
    pub fn change_toggles(&mut self, profile: &Path, port: usize, mask: u16) -> EditResult {
        if !self.can_edit_bindings() {
            return EditResult::Invalid;
        }
        let old = self.toggles();
        let Some(next) = old.with(port, mask) else {
            return EditResult::Invalid;
        };
        EditResult::publish(next.save(profile, old), || self.set_toggles(next))
    }
}
