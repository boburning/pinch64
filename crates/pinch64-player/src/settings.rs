// SPDX-License-Identifier: GPL-3.0-or-later

use std::path::{Path, PathBuf};

use pinch64_host::WriteStateError;
use pinch64_sdl::{
    Unusable, appearance::Appearance, display, game_ports::GamePorts, keyboard, launch,
    layouts::Layouts, pad_bindings, pad_order::Order, setup::Setup, speed, stick_settings,
    text_size::TextSize, toggles, volume::Volume, wider_view::WiderView,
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

/// A file that couldn't even be read may still be fine.
fn repairable(problem: Option<Unusable>) -> Option<Unusable> {
    problem.filter(|&problem| problem != Unusable::Unread)
}

/// Only the service can prepare a write. The worker gets both versions and
/// does the stale check and sync without holding the observation lock.
pub struct SettingsWrite {
    profile: PathBuf,
    pub(crate) change: Change,
}

pub(crate) enum Change {
    Console {
        old: crate::ConsoleChoices,
        next: crate::ConsoleChoices,
        digest: [u8; 32],
    },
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
    GameButtons {
        old: Option<pad_bindings::GameBindings>,
        next: pad_bindings::GameBindings,
        digest: [u8; 32],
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
        old: Option<display::GameSettings>,
        next: display::GameSettings,
        digest: [u8; 32],
    },
    /// Return the game to the shared settings, and keep none of its own.
    DeleteButtons {
        old: pad_bindings::GameBindings,
        digest: [u8; 32],
    },
    DeleteDisplay {
        old: display::GameSettings,
        digest: [u8; 32],
    },
    /// Return the game to the shared settings, and keep its unusable file.
    RepairButtons {
        reason: Unusable,
        digest: [u8; 32],
    },
    RepairDisplay {
        reason: Unusable,
        digest: [u8; 32],
    },
    RepairPorts {
        reason: Unusable,
        digest: [u8; 32],
    },
    Layouts {
        old: Layouts,
        next: Layouts,
    },
    Appearance {
        old: Appearance,
        next: Appearance,
    },
    TextSize {
        old: TextSize,
        next: TextSize,
    },
    PadOrder {
        old: Order,
        next: Order,
    },
    Launch {
        old: launch::Settings,
        next: launch::Settings,
    },
    GameStart {
        old: launch::GameStart,
        next: launch::GameStart,
        digest: [u8; 32],
    },
    RepairStart {
        reason: Unusable,
        digest: [u8; 32],
    },
    WiderView {
        old: WiderView,
        next: WiderView,
        digest: [u8; 32],
    },
    RepairWiderView {
        reason: Unusable,
        digest: [u8; 32],
    },
}

impl SettingsWrite {
    /// Whether it changes only what this player's window shows, never the game.
    pub(crate) fn is_window(&self) -> bool {
        matches!(
            self.change,
            Change::Display { .. }
                | Change::GameDisplay { .. }
                | Change::DeleteDisplay { .. }
                | Change::RepairDisplay { .. }
                | Change::TextSize { .. }
                | Change::Appearance { .. }
        )
    }

    pub(crate) fn save(self) -> (EditResult, Change) {
        let result = match &self.change {
            Change::Console { old, next, digest } => {
                crate::progress::console::save(&self.profile, *digest, *old, *next)
            }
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
            Change::GameButtons { old, next, digest } => next.save(&self.profile, *digest, *old),
            Change::Range { old, next } => next.save(&self.profile, *old),
            Change::Toggles { old, next } => next.save(&self.profile, *old),
            Change::Layouts { old, next } => next.save(&self.profile, old),
            Change::TextSize { old, next } => next.save(&self.profile, *old),
            Change::Appearance { old, next } => next.save(&self.profile, *old),
            Change::PadOrder { old, next } => next.save(&self.profile, old),
            Change::Launch { old, next } => next.save(&self.profile, *old),
            Change::GameStart { old, next, digest } => next.save(&self.profile, *digest, *old),
            Change::Speed { old, next } => next.save(&self.profile, *old),
            Change::Display { old, next } => next.save(&self.profile, *old),
            Change::GameDisplay { old, next, digest } => {
                display::Settings::save_game(*next, &self.profile, *digest, *old)
            }
            Change::DeleteButtons { old, digest } => old.delete(&self.profile, *digest),
            Change::DeleteDisplay { old, digest } => {
                display::Settings::delete_game(&self.profile, *digest, *old)
            }
            Change::RepairButtons { reason, digest } => {
                pad_bindings::GameBindings::set_aside(&self.profile, *digest, *reason)
            }
            Change::RepairDisplay { reason, digest } => {
                display::Settings::set_aside_game(&self.profile, *digest, *reason)
            }
            Change::RepairPorts { reason, digest } => {
                GamePorts::set_aside(&self.profile, *digest, *reason)
            }
            Change::RepairStart { reason, digest } => {
                launch::GameStart::set_aside(&self.profile, *digest, *reason)
            }
            Change::WiderView { old, next, digest } => next.save(&self.profile, *digest, *old),
            Change::RepairWiderView { reason, digest } => {
                WiderView::set_aside(&self.profile, *digest, *reason)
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
    pub volume: bool,
    pub text_size: bool,
    pub appearance: bool,
    pub launch: bool,
    /// Layouts of controllers that the player set up.
    pub layouts: bool,
    /// Which gamepads come first.
    pub pad_order: bool,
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
        let volume = Volume::load(profile);
        let text_size = TextSize::load(profile);
        let appearance = Appearance::load(profile);
        let launch = launch::Settings::load(profile);
        let layouts = Layouts::load(profile);
        let pad_order = Order::load(profile);
        let status = SettingsStatus {
            keyboard: keys.is_ok(),
            pads: pads.is_ok(),
            sticks: sticks.is_ok(),
            toggles: toggles.is_ok(),
            speed: speed.is_ok(),
            display: display.is_ok(),
            volume: volume.is_ok(),
            text_size: text_size.is_ok(),
            appearance: appearance.is_ok(),
            launch: launch.is_ok(),
            layouts: layouts.is_ok(),
            pad_order: pad_order.is_ok(),
            hardware: self.load_setup(profile),
        };
        self.key_bindings = keys.unwrap_or_default();
        self.pad_bindings = pads.unwrap_or_default();
        self.set_sticks(sticks.unwrap_or_default());
        self.set_toggles(toggles.unwrap_or_default());
        self.set_speed(speed.unwrap_or_default());
        self.display = display.unwrap_or_default();
        self.set_volume(volume.unwrap_or_default());
        self.text_size = text_size.unwrap_or_default();
        self.appearance = appearance.unwrap_or_default();
        self.launch_settings = launch.unwrap_or_default();
        self.set_layouts(layouts.unwrap_or_default());
        self.set_pad_order(pad_order.unwrap_or_default());
        status
    }

    pub fn volume(&self) -> Volume {
        self.volume
    }

    /// Play the sound this loud from now on, also in the middle of a game.
    /// Nothing is saved here, so no key press waits for a disk:
    /// [`Volume::save`] keeps the level for the next start.
    pub fn set_volume(&mut self, volume: Volume) {
        self.volume = volume;
        self.audio().set_gain(volume.gain());
    }

    pub fn keys(&self) -> &[u8; keyboard::KEY_COUNT] {
        &self.key_bindings.0
    }

    /// None restores the default keyboard map. Reassigning a key swaps the
    /// displaced action according to the shared bindings policy.
    pub fn change_key(&mut self, profile: &Path, binding: Option<(usize, u8)>) -> bool {
        if !self.can_edit_settings() {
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
        if !self.can_edit_settings() {
            return false;
        }
        let old = self.key_bindings;
        let next = keyboard::Bindings::layout(layout);
        self.queue_settings(profile, Change::Keys { old, next })
    }

    pub fn pad_source(&self, port: usize, action: usize) -> Option<u8> {
        self.buttons().0.get(port)?.get(action).copied()
    }

    /// The gamepad buttons in use: the open game's own, or else the shared
    /// ones.
    pub(crate) fn buttons(&self) -> pad_bindings::Bindings {
        self.game_buttons()
            .0
            .saved
            .filter(|game| game.in_use)
            .map_or(self.pad_bindings, |game| game.map)
    }

    /// Give the paused game its own gamepad buttons, or return it to the
    /// shared ones. Its own start from those in use, and wait while it uses
    /// the shared ones. On acceptance, wait for Observation::edit_result
    /// before another edit.
    pub fn toggle_own_buttons(&mut self, profile: &Path) -> bool {
        let next = match self.game_buttons().0.saved {
            Some(game) => pad_bindings::GameBindings {
                in_use: !game.in_use,
                ..game
            },
            None => pad_bindings::GameBindings {
                in_use: true,
                map: self.pad_bindings,
            },
        };
        self.change_game_buttons(profile, next)
    }

    /// Delete the paused game's own gamepad buttons, in use or not, and return
    /// it to the shared ones. On acceptance, wait for Observation::edit_result
    /// before another edit.
    pub fn delete_own_buttons(&mut self, profile: &Path) -> bool {
        let (game, digest) = self.game_buttons();
        self.can_edit_bindings()
            && game.saved.is_some_and(|old| {
                self.queue_settings(profile, Change::DeleteButtons { old, digest })
            })
    }

    /// Return the paused game to the shared gamepad buttons if its own can't
    /// be used, and keep their file under another name. On acceptance, wait
    /// for Observation::edit_result before another edit.
    pub fn repair_own_buttons(&mut self, profile: &Path) -> bool {
        let (game, digest) = self.game_buttons();
        self.can_edit_bindings()
            && repairable(game.problem).is_some_and(|reason| {
                self.queue_settings(profile, Change::RepairButtons { reason, digest })
            })
    }

    fn change_game_buttons(&mut self, profile: &Path, next: pad_bindings::GameBindings) -> bool {
        if !self.can_edit_bindings() {
            return false;
        }
        let (game, digest) = self.game_buttons();
        let old = game.saved;
        game.readable && self.queue_settings(profile, Change::GameButtons { old, next, digest })
    }

    pub(crate) fn queue_settings(&mut self, profile: &Path, change: Change) -> bool {
        self.request(Action::SaveSettings(SettingsWrite {
            profile: profile.to_owned(),
            change,
        }))
    }

    /// Change the gamepad buttons, for the open game alone if it uses its own.
    /// Not while its own can't be used: the change was meant for it, and would
    /// reach every game. On acceptance, wait for Observation::edit_result before another edit.
    pub fn change_pad(
        &mut self,
        profile: &Path,
        port: usize,
        binding: Option<(usize, u8)>,
    ) -> bool {
        if !self.can_edit_settings() || self.game_buttons().0.problem.is_some() {
            return false;
        }
        let old = self.buttons();
        let next = match binding {
            Some((action, source)) => old.bind(port, action, source),
            None => old.reset(port),
        };
        let Some(next) = next else {
            return false;
        };
        if let Some(game) = self.game_buttons().0.saved
            && game.in_use
        {
            let next = pad_bindings::GameBindings { map: next, ..game };
            return self.change_game_buttons(profile, next);
        }
        self.queue_settings(profile, Change::Buttons { old, next })
    }

    pub fn stick_range(&self, port: usize) -> Option<[u8; 2]> {
        self.sticks().get(port)
    }

    pub fn change_stick(&mut self, profile: &Path, port: usize, dead: u8, full: u8) -> bool {
        if !self.can_edit_settings() {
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
        self.toggles().toggles.get(port).copied()
    }

    /// The controller buttons that press again and again while held on
    /// `port`, as a button mask. A room treats them as ordinary buttons.
    pub fn repeat_mask(&self, port: usize) -> Option<u16> {
        self.toggles().repeats.get(port).copied()
    }

    /// Save which buttons toggle and which repeat on one port. No button can
    /// do both. When the file is replaced, every latched button is released,
    /// on every port. On acceptance, wait for Observation::edit_result before
    /// another edit.
    pub fn change_toggles(
        &mut self,
        profile: &Path,
        port: usize,
        toggles: u16,
        repeats: u16,
    ) -> bool {
        if !self.can_edit_settings() {
            return false;
        }
        let old = self.toggles();
        let Some(next) = old.with(port, toggles, repeats) else {
            return false;
        };
        self.queue_settings(profile, Change::Toggles { old, next })
    }

    /// Save new speed settings. They apply to the next fast-forward or
    /// slow-motion step once saved. On acceptance, wait for
    /// Observation::edit_result before another edit.
    pub fn change_speed(&mut self, profile: &Path, next: speed::Settings) -> bool {
        if !self.can_edit_settings() {
            return false;
        }
        let old = self.speed();
        self.queue_settings(profile, Change::Speed { old, next })
    }

    /// How large the frontend shows its own text.
    pub fn text_size(&self) -> TextSize {
        self.text_size
    }

    /// Save how large the frontend shows its own text. On acceptance, wait
    /// for Observation::edit_result before another edit.
    pub fn change_text_size(&mut self, profile: &Path, next: TextSize) -> bool {
        let old = self.text_size;
        self.can_edit_settings() && self.queue_settings(profile, Change::TextSize { old, next })
    }

    /// The saved window preference, independent of game picture settings.
    pub fn appearance(&self) -> Appearance {
        self.appearance
    }

    /// Commit the new appearance only after the settings worker reports
    /// replacement, just like text size.
    pub fn change_appearance(&mut self, profile: &Path, next: Appearance) -> bool {
        let old = self.appearance;
        self.can_edit_settings() && self.queue_settings(profile, Change::Appearance { old, next })
    }

    /// What the player chose for every game that opens. The frontend asks for
    /// it, or for the game's own choice, with [`Player::open_as_chosen`].
    pub fn launch_settings(&self) -> launch::Settings {
        self.launch_settings
    }

    /// Save what happens when a game opens, from the next one on. On
    /// acceptance, wait for Observation::edit_result before another edit.
    pub fn change_launch(&mut self, profile: &Path, next: launch::Settings) -> bool {
        let old = self.launch_settings;
        self.can_edit_settings() && self.queue_settings(profile, Change::Launch { old, next })
    }

    /// Save where the paused game starts when it opens, the next choice after
    /// its present one. If that can't be used, return the game to the choice
    /// for every game and keep the file under another name. On acceptance, wait
    /// for Observation::edit_result before another edit.
    pub fn change_game_start(&mut self, profile: &Path) -> bool {
        if !self.can_edit_bindings() {
            return false;
        }
        let (start, problem, digest) = self.game_start();
        let change = match (start, repairable(problem)) {
            (Some(old), _) => Change::GameStart {
                old,
                next: old.next(),
                digest,
            },
            (None, Some(reason)) => Change::RepairStart { reason, digest },
            (None, None) => return false,
        };
        self.queue_settings(profile, change)
    }

    /// Turn the wider view of the paused game on or off. It holds from the
    /// next field. If the game's choice can't be used, turn it off and keep the
    /// file under another name. A room has no wider view, so nothing can change
    /// there. On acceptance, wait for Observation::edit_result before another
    /// edit.
    pub fn change_wider_view(&mut self, profile: &Path) -> bool {
        if !self.can_edit_bindings() {
            return false;
        }
        let (view, digest) = self.wider_view();
        let change = match (view.saved, repairable(view.problem)) {
            (Some(old), _) => Change::WiderView {
                old,
                next: old.toggle(),
                digest,
            },
            (None, Some(reason)) => Change::RepairWiderView { reason, digest },
            (None, None) => return false,
        };
        self.queue_settings(profile, change)
    }

    /// Keep scores and menus in proportion for this paused game.
    /// Only available with Wider 3D view. Uses the same save and field boundary.
    pub fn change_flat_shape(&mut self, profile: &Path) -> bool {
        if !self.can_edit_bindings() {
            return false;
        }
        let (view, digest) = self.wider_view();
        let Some(old) = view.saved.filter(|v| v.enabled) else {
            return false;
        };
        self.queue_settings(
            profile,
            Change::WiderView {
                old,
                next: WiderView {
                    flat_shape: !old.flat_shape,
                    ..old
                },
                digest,
            },
        )
    }

    /// The display settings in use, as in Observation::display.
    pub fn display(&self) -> display::Settings {
        self.game_display().0.in_use(self.display)
    }

    /// Give the paused game its own display settings, or return it to the
    /// shared ones. Its own start from those in use, and wait while it uses
    /// the shared ones. On acceptance, wait for Observation::edit_result
    /// before another edit.
    pub fn toggle_own_display(&mut self, profile: &Path) -> bool {
        let next = match self.game_display().0.saved {
            Some(game) => display::GameSettings {
                in_use: !game.in_use,
                ..game
            },
            None => display::GameSettings {
                in_use: true,
                settings: self.display,
            },
        };
        self.change_game_display(profile, next)
    }

    /// Delete the paused game's own display settings, in use or not, and
    /// return it to the shared ones. On acceptance, wait for
    /// Observation::edit_result before another edit.
    pub fn delete_own_display(&mut self, profile: &Path) -> bool {
        let (game, digest) = self.game_display();
        self.can_edit_bindings()
            && game.saved.is_some_and(|old| {
                self.queue_settings(profile, Change::DeleteDisplay { old, digest })
            })
    }

    /// Return the paused game to the shared display settings if its own can't
    /// be used, and keep their file under another name. On acceptance, wait
    /// for Observation::edit_result before another edit.
    pub fn repair_own_display(&mut self, profile: &Path) -> bool {
        let (game, digest) = self.game_display();
        self.can_edit_bindings()
            && repairable(game.problem).is_some_and(|reason| {
                self.queue_settings(profile, Change::RepairDisplay { reason, digest })
            })
    }

    /// Return the paused game to the profile's connections and Paks from its
    /// next launch if its own can't be used, and keep their file under another
    /// name. That file can name a numbered card, which the game then no longer
    /// gets. On acceptance, wait for Observation::edit_result before another
    /// edit.
    pub fn repair_game_ports(&mut self, profile: &Path) -> bool {
        let (problem, digest) = self.game_ports_problem();
        self.can_edit_bindings()
            && repairable(problem).is_some_and(|reason| {
                self.queue_settings(profile, Change::RepairPorts { reason, digest })
            })
    }

    fn change_game_display(&mut self, profile: &Path, next: display::GameSettings) -> bool {
        if !self.can_edit_bindings() {
            return false;
        }
        let (game, digest) = self.game_display();
        let old = game.saved;
        game.readable && self.queue_settings(profile, Change::GameDisplay { old, next, digest })
    }

    /// Save how the window draws the picture, for the open game alone if it
    /// has its own settings, and not while those can't be used. On acceptance,
    /// wait for Observation::edit_result before another edit.
    pub fn change_display(&mut self, profile: &Path, next: display::Settings) -> bool {
        if !self.can_edit_settings() || self.game_display().0.problem.is_some() {
            return false;
        }
        if self.game_display().0.uses_own() {
            let next = display::GameSettings {
                in_use: true,
                settings: next,
            };
            return self.change_game_display(profile, next);
        }
        let old = self.display;
        self.queue_settings(profile, Change::Display { old, next })
    }
}
