// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_player::{EditResult, Observation, Pending, Phase, Player, Problem, SpeedSettings};
use slint::winit_030::winit::keyboard::{KeyCode, PhysicalKey};
use slint::{ModelRc, SharedString, VecModel};

use crate::input::{portable, speed_code, speed_label};
use crate::{AppWindow, KeyboardAction, KeyboardStatus as Status, KeyboardView};

pub(super) struct Editor {
    view: KeyboardView,
    serial: u64,
    /// Reset all keys restores the game keys, then the speed keys.
    reset_speed: bool,
    /// The game keys are restored and the speed keys are saving.
    resetting_speed: bool,
}

/// Rows 18 and 19 are the fast-forward and slow-motion keys.
const SPEED_ROWS: std::ops::Range<usize> = 18..20;

/// The stored code a key press gives the row being captured.
fn row_code(row: usize, key: KeyCode) -> Option<u8> {
    if SPEED_ROWS.contains(&row) {
        speed_code(key)
    } else {
        portable(key)
    }
}

/// The speed settings after binding a speed row's key.
fn speed_change(speed: SpeedSettings, row: usize, code: u8) -> Option<SpeedSettings> {
    speed.bind(row == SPEED_ROWS.start, code)
}

fn available(view: &Observation, controls: bool) -> bool {
    (view.phase == Phase::Paused || (controls && view.phase == Phase::Home))
        && view.pending == Pending::None
        && view.problem != Problem::Worker
}

fn labels(player: &Player) -> ModelRc<SharedString> {
    let speed = player.speed();
    ModelRc::new(VecModel::from(
        player
            .keys()
            .iter()
            .map(|k| char::from(*k).to_string())
            .chain([speed_label(speed.fast_key), speed_label(speed.slow_key)])
            .map(SharedString::from)
            .collect::<Vec<_>>(),
    ))
}

impl Editor {
    pub fn new(readable: bool) -> Self {
        Self {
            serial: 0,
            reset_speed: false,
            resetting_speed: false,
            view: KeyboardView {
                readable,
                ..KeyboardView::default()
            },
        }
    }

    pub fn showing(&self) -> bool {
        self.view.showing
    }

    pub fn capturing(&self) -> bool {
        self.view.capture > 0 && self.view.status != Status::Saving
    }

    pub fn clear_focus(&mut self) {
        self.view.return_focus = false;
    }

    pub fn open(&mut self, player: &Player, view: &Observation, controls: bool) -> bool {
        if !available(view, controls) || self.showing() {
            return false;
        }
        self.view.showing = true;
        self.view.controls = controls;
        self.clear_focus();
        self.view.keys = labels(player);
        self.view.status = Status::Ready;
        true
    }

    pub fn cancel(&mut self) {
        if self.capturing() {
            self.view.capture = 0;
            self.view.status = Status::Canceled;
        }
    }

    pub fn reconcile(
        &mut self,
        player: &mut Player,
        profile: &std::path::Path,
        next: &Observation,
        closing: bool,
    ) {
        if self.view.status == Status::Saving && next.pending == Pending::SavingSettings {
            return;
        }
        if closing || !available(next, self.view.controls) {
            self.reset_speed = false;
            self.resetting_speed = false;
            self.view.capture = 0;
            self.view.showing = false;
            self.view.status = Status::Ready;
            self.clear_focus();
        } else if self.view.status == Status::Saving {
            let reset = self.view.capture == 0;
            self.view.capture = 0;
            let result = next.edit_result.unwrap_or(EditResult::Invalid);
            if matches!(result, EditResult::Saved | EditResult::Unsynced) {
                self.view.keys = labels(player);
            }
            // The game keys are reset. Now the speed keys, in their own file.
            // An unconfirmed game-key save stops there and says so.
            let second = std::mem::take(&mut self.resetting_speed);
            if std::mem::take(&mut self.reset_speed) && result == EditResult::Saved {
                if player.change_speed(profile, player.speed().default_keys()) {
                    self.resetting_speed = true;
                } else {
                    // The game keys are restored; the speed keys never queued.
                    self.view.status = Status::SpeedFailed;
                }
                return;
            }
            self.view.status = match result {
                // The game keys were already restored.
                EditResult::Invalid | EditResult::Failed if second => Status::SpeedFailed,
                EditResult::Saved if reset => Status::Reset,
                EditResult::Saved => Status::Saved,
                EditResult::Invalid => Status::Unavailable,
                EditResult::Failed => Status::Failed,
                EditResult::Unsynced => Status::Unsynced,
            };
        }
    }

    pub fn project(&mut self, ui: &AppWindow) -> bool {
        if self.view != ui.get_keyboard() {
            self.serial += 1;
            self.view.key = self.serial.to_string().into();
            ui.set_keyboard(self.view.clone());
            return true;
        }
        false
    }
}

impl super::Desktop {
    fn set_key(&mut self, binding: Option<(usize, u8)>) {
        let editor = &mut self.keyboard.view;
        // Retain the selected row until completion so the user returns
        // to it even if the save took several event-loop turns.
        let queued = match binding {
            Some((row, code)) if SPEED_ROWS.contains(&row) => {
                self.speed_readable
                    && speed_change(self.player.speed(), row, code)
                        .is_some_and(|next| self.player.change_speed(&self.profile, next))
            }
            _ => self.player.change_key(&self.profile, binding),
        };
        if queued {
            editor.status = Status::Saving;
        } else {
            editor.capture = 0;
            editor.status = Status::Unavailable;
        }
    }

    pub(super) fn keyboard_action(
        &mut self,
        ui: &AppWindow,
        action: KeyboardAction,
        row: i32,
        key: SharedString,
    ) {
        if !self.keyboard.showing()
            || self.picking
            || self.closing
            || !available(&self.view, self.keyboard.view.controls)
            // Controls shares the editor's live labels but has no write actions.
            || (self.keyboard.view.controls && action != KeyboardAction::Back)
            || key != self.keyboard.view.key
        {
            return;
        }
        // Consume even a reset which finishes before the next projection.
        self.keyboard.view.key = SharedString::default();
        match action {
            KeyboardAction::Back if self.keyboard.capturing() => self.keyboard.cancel(),
            KeyboardAction::Back => {
                self.keyboard.view.showing = false;
                self.keyboard.view.return_focus = true;
            }
            _ if self.keyboard.capturing() || !self.keyboard.view.readable => {}
            KeyboardAction::Choose
                if SPEED_ROWS.contains(&(row as usize)) && !self.speed_readable =>
            {
                self.keyboard.view.status = Status::SpeedUnreadable;
            }
            KeyboardAction::Choose if (0..SPEED_ROWS.end as i32).contains(&row) => {
                self.keyboard.view.capture = row + 1;
            }
            KeyboardAction::Reset => {
                self.set_key(None);
                // Unreadable speed settings stay untouched, as with the menu.
                self.keyboard.reset_speed = self.keyboard.view.status == Status::Saving
                    && self.speed_readable
                    && self.player.speed() != self.player.speed().default_keys();
            }
            _ => {}
        }
        self.observe(ui, false);
    }

    /// Winit supplies physical positions, including the keypad. Slint also
    /// receives synthesized navigation from the controller, never bindings.
    pub(super) fn capture_key(
        &mut self,
        ui: &AppWindow,
        key: PhysicalKey,
        repeat: bool,
        synthetic: bool,
    ) {
        let code = match key {
            PhysicalKey::Code(k) => {
                if !self.keys.capture(k, repeat, synthetic) {
                    return;
                }
                if k == KeyCode::Escape {
                    self.keyboard.cancel();
                    self.observe(ui, false);
                    return;
                }
                row_code((self.keyboard.view.capture - 1) as usize, k)
            }
            _ if repeat || synthetic => return,
            _ => None,
        };
        if self.modifiers.is_empty()
            && let Some(code) = code
        {
            let row = (self.keyboard.view.capture - 1) as usize;
            self.set_key(Some((row, code)));
        } else {
            self.keyboard.view.capture = 0;
            self.keyboard.view.status = Status::Unsupported;
        }
        self.observe(ui, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pinch64_player::speed::key;

    #[test]
    fn speed_rows_take_speed_keys_and_game_rows_take_game_keys() {
        assert_eq!(row_code(0, KeyCode::KeyX), Some(b'X'));
        assert_eq!(row_code(17, KeyCode::F3), None);
        for row in SPEED_ROWS {
            assert_eq!(row_code(row, KeyCode::F3), Some(0xF3));
            assert_eq!(row_code(row, KeyCode::KeyX), None);
        }
    }

    #[test]
    fn each_speed_row_binds_its_own_control() {
        let defaults = SpeedSettings::default();
        let fast = speed_change(defaults, 18, b'`').unwrap();
        assert_eq!((fast.fast_key, fast.slow_key), (b'`', key::F8));
        let slow = speed_change(defaults, 19, b'`').unwrap();
        assert_eq!((slow.fast_key, slow.slow_key), (key::TAB, b'`'));
        // The other control's key swaps them.
        let swapped = speed_change(defaults, 19, key::TAB).unwrap();
        assert_eq!((swapped.fast_key, swapped.slow_key), (key::F8, key::TAB));
        assert_eq!(speed_change(defaults, 18, key::F9), None);
    }
}
