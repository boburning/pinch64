// SPDX-License-Identifier: GPL-3.0-or-later

use std::path::{Path, PathBuf};

use pinch64_host::WriteStateError;
use pinch64_sdl::{
    display, game_ports::GamePorts, keyboard, pad_bindings, setup::Setup, speed, stick_settings,
    toggles,
};

use crate::{Action, Player};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditResult {
    Saved,
    Invalid,
    Failed,
    /// The file was replaced. Keep using the new setting in this session.
    Unsynced,
}

impl EditResult {
    fn from_write(result: Result<(), WriteStateError>) -> Self {
        match result {
            Ok(()) => Self::Saved,
            Err(WriteStateError::BeforeReplacement(_)) => Self::Failed,
            Err(WriteStateError::DirectorySync(_)) => Self::Unsynced,
        }
    }

    pub(crate) fn replaced(self) -> bool {
        matches!(self, Self::Saved | Self::Unsynced)
    }
}

/// Only the service can prepare a write. The worker gets both versions and
/// does the stale check and sync without holding the observation lock.
pub struct SettingsWrite {
    profile: PathBuf,
    pub(crate) change: Change,
}

pub(crate) enum Change {
    Defaults {
        old: Setup,
        next: Setup,
    },
    Game {
        old: GamePorts,
        next: GamePorts,
        digest: [u8; 32],
        mounted: Option<usize>,
    },
    Keys {
        old: keyboard::Bindings,
        next: keyboard::Bindings,
    },
    Buttons {
        old: pad_bindings::Bindings,
        next: pad_bindings::Bindings,
    },
    Range {
        old: stick_settings::Settings,
        next: stick_settings::Settings,
    },
    Toggles {
        old: toggles::Settings,
        next: toggles::Settings,
    },
    Speed {
        old: speed::Settings,
        next: speed::Settings,
    },
    Display {
        old: display::Settings,
        next: display::Settings,
    },
    GameDisplay {
        old: Option<display::Settings>,
        next: Option<display::Settings>,
        digest: [u8; 32],
    },
}

impl SettingsWrite {
    pub(crate) fn save(self) -> (EditResult, Change) {
        let result = match &self.change {
            Change::Defaults { old, next } => next.save(&self.profile, old),
            Change::Game {
                old,
                next,
                digest,
                mounted,
            } => {
                if mounted.is_some_and(|card| {
                    !crate::progress::Progress::card_exists(&self.profile, card)
                }) {
                    return (EditResult::Failed, self.change);
                }
                next.save(&self.profile, *digest, *old)
            }
            Change::Keys { old, next } => next.save(&self.profile, *old),
            Change::Buttons { old, next } => next.save(&self.profile, *old),
            Change::Range { old, next } => next.save(&self.profile, *old),
            Change::Toggles { old, next } => next.save(&self.profile, *old),
            Change::Speed { old, next } => next.save(&self.profile, *old),
            Change::Display { old, next } => next.save(&self.profile, *old),
            Change::GameDisplay { old, next, digest } => {
                display::Settings::save_game(*next, &self.profile, *digest, *old)
            }
        };
        (EditResult::from_write(result), self.change)
    }
}

/// Each unreadable file has its own warning and safe fallback. Reading a
/// profile never replaces an existing file.
pub struct SettingsStatus {
    pub keyboard: bool,
    pub pads: bool,
    pub sticks: bool,
    pub toggles: bool,
    pub speed: bool,
    pub display: bool,
    pub hardware: bool,
}

impl Player {
    pub(crate) fn load_settings(&mut self, profile: &Path) -> SettingsStatus {
        let keys = keyboard::Bindings::load(profile);
        let pads = pad_bindings::Bindings::load(profile);
        let sticks = stick_settings::Settings::load(profile);
        let toggles = toggles::Settings::load(profile);
        let speed = speed::Settings::load(profile);
        let display = display::Settings::load(profile);
        let status = SettingsStatus {
            keyboard: keys.is_ok(),
            pads: pads.is_ok(),
            sticks: sticks.is_ok(),
            toggles: toggles.is_ok(),
            speed: speed.is_ok(),
            display: display.is_ok(),
            hardware: self.load_setup(profile),
        };
        self.key_bindings = keys.unwrap_or_default();
        self.pad_bindings = pads.unwrap_or_default();
        self.set_sticks(sticks.unwrap_or_default());
        self.set_toggles(toggles.unwrap_or_default());
        self.set_speed(speed.unwrap_or_default());
        self.display = display.unwrap_or_default();
        status
    }

    pub fn keys(&self) -> &[u8; 18] {
        &self.key_bindings.0
    }

    /// None restores the default keyboard map. Reassigning a key swaps the
    /// displaced action according to the shared bindings policy.
    pub fn change_key(&mut self, profile: &Path, binding: Option<(usize, u8)>) -> bool {
        if !self.can_edit_bindings() {
            return false;
        }
        let old = self.key_bindings;
        let next = match binding {
            None => keyboard::Bindings::default(),
            Some((index, key)) => {
                let Some(next) = old.bind(index, key) else {
                    return false;
                };
                next
            }
        };
        self.queue_settings(profile, Change::Keys { old, next })
    }

    /// Replace every key with a complete layout, such as a one-handed one.
    /// On acceptance, wait for Observation::edit_result before another edit.
    pub fn choose_key_layout(&mut self, profile: &Path, layout: keyboard::Layout) -> bool {
        if !self.can_edit_bindings() {
            return false;
        }
        let old = self.key_bindings;
        let next = keyboard::Bindings::layout(layout);
        self.queue_settings(profile, Change::Keys { old, next })
    }

    pub fn pad_source(&self, port: usize, action: usize) -> Option<u8> {
        self.pad_bindings.0.get(port)?.get(action).copied()
    }

    pub(crate) fn queue_settings(&mut self, profile: &Path, change: Change) -> bool {
        self.request(Action::SaveSettings(SettingsWrite {
            profile: profile.to_owned(),
            change,
        }))
    }

    /// On acceptance, wait for Observation::edit_result before another edit.
    pub fn change_pad(
        &mut self,
        profile: &Path,
        port: usize,
        binding: Option<(usize, u8)>,
    ) -> bool {
        if !self.can_edit_bindings() {
            return false;
        }
        let old = self.pad_bindings;
        let next = match binding {
            Some((action, source)) => old.bind(port, action, source),
            None => old.reset(port),
        };
        let Some(next) = next else {
            return false;
        };
        self.queue_settings(profile, Change::Buttons { old, next })
    }

    pub fn stick_range(&self, port: usize) -> Option<[u8; 2]> {
        self.sticks().get(port)
    }

    pub fn change_stick(&mut self, profile: &Path, port: usize, dead: u8, full: u8) -> bool {
        if !self.can_edit_bindings() {
            return false;
        }
        let old = self.sticks();
        let Some(next) = old.with(port, dead, full) else {
            return false;
        };
        self.queue_settings(profile, Change::Range { old, next })
    }

    /// The controller buttons that toggle on `port`, as a button mask.
    pub fn toggle_mask(&self, port: usize) -> Option<u16> {
        self.toggles().0.get(port).copied()
    }

    /// Save which buttons toggle on one port. When the file is replaced,
    /// every latched button is released, on every port. On acceptance, wait
    /// for Observation::edit_result before another edit.
    pub fn change_toggles(&mut self, profile: &Path, port: usize, mask: u16) -> bool {
        if !self.can_edit_bindings() {
            return false;
        }
        let old = self.toggles();
        let Some(next) = old.with(port, mask) else {
            return false;
        };
        self.queue_settings(profile, Change::Toggles { old, next })
    }

    /// Save new speed settings. They apply to the next fast-forward or
    /// slow-motion step once saved. On acceptance, wait for
    /// Observation::edit_result before another edit.
    pub fn change_speed(&mut self, profile: &Path, next: speed::Settings) -> bool {
        if !self.can_edit_bindings() {
            return false;
        }
        let old = self.speed();
        self.queue_settings(profile, Change::Speed { old, next })
    }

    /// How the window should draw the picture: the game's own settings, or
    /// else the shared ones. It is for the frontend: the service, its frames
    /// and screenshots don't use it.
    pub fn display(&self) -> display::Settings {
        self.game_display().0.own.unwrap_or(self.display)
    }

    /// Whether the open game has display settings of its own. None without a
    /// game, or if its file can't be read, so it uses the shared ones.
    pub fn own_display(&self) -> Option<bool> {
        let (game, _) = self.game_display();
        game.readable.then_some(game.own.is_some())
    }

    /// Give the paused game its own display settings, starting from those in
    /// use, or return it to the shared ones. On acceptance, wait for
    /// Observation::edit_result before another edit.
    pub fn set_own_display(&mut self, profile: &Path, own: bool) -> bool {
        let next = own.then(|| self.display());
        self.change_game_display(profile, next)
    }

    fn change_game_display(&mut self, profile: &Path, next: Option<display::Settings>) -> bool {
        if !self.can_edit_bindings() {
            return false;
        }
        let (game, digest) = self.game_display();
        let old = game.own;
        game.readable && self.queue_settings(profile, Change::GameDisplay { old, next, digest })
    }

    /// Save how the window draws the picture, for the open game alone if it
    /// has its own settings. On acceptance, wait for
    /// Observation::edit_result before another edit.
    pub fn change_display(&mut self, profile: &Path, next: display::Settings) -> bool {
        if !self.can_edit_bindings() {
            return false;
        }
        if self.own_display() == Some(true) {
            return self.change_game_display(profile, Some(next));
        }
        let old = self.display;
        self.queue_settings(profile, Change::Display { old, next })
    }
}
