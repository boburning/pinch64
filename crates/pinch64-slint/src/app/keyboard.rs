// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_player::{EditResult, Observation, Pending, Phase, Player, Problem};
use slint::winit_030::winit::keyboard::{KeyCode, PhysicalKey};
use slint::{ModelRc, SharedString, VecModel};

use crate::input::portable;
use crate::{AppWindow, KeyboardAction, KeyboardStatus as Status, KeyboardView};

pub(super) struct Editor {
    view: KeyboardView,
    serial: u64,
}

fn available(view: &Observation) -> bool {
    view.phase == Phase::Paused && view.pending == Pending::None && view.problem != Problem::Worker
}

fn labels(keys: &[u8; 18]) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(
        keys.iter()
            .map(|k| SharedString::from(char::from(*k).to_string()))
            .collect::<Vec<_>>(),
    ))
}

impl Editor {
    pub fn new(readable: bool) -> Self {
        Self {
            serial: 0,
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

    pub fn open(&mut self, player: &Player, view: &Observation) -> bool {
        if !available(view) || self.showing() {
            return false;
        }
        self.view.showing = true;
        self.clear_focus();
        self.view.keys = labels(player.keys());
        self.view.status = Status::Ready;
        true
    }

    pub fn cancel(&mut self) {
        if self.capturing() {
            self.view.capture = 0;
            self.view.status = Status::Canceled;
        }
    }

    pub fn reconcile(&mut self, player: &Player, next: &Observation, closing: bool) {
        if self.view.status == Status::Saving && next.pending == Pending::SavingSettings {
            return;
        }
        if closing || !available(next) {
            self.view.capture = 0;
            self.view.showing = false;
            self.view.status = Status::Ready;
            self.clear_focus();
        } else if self.view.status == Status::Saving {
            let reset = self.view.capture == 0;
            self.view.capture = 0;
            let result = next.edit_result.unwrap_or(EditResult::Invalid);
            if matches!(result, EditResult::Saved | EditResult::Unsynced) {
                self.view.keys = labels(player.keys());
            }
            self.view.status = match result {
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
        if self.player.change_key(&self.profile, binding) {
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
            || !available(&self.view)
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
            KeyboardAction::Choose if (0..18).contains(&row) => {
                self.keyboard.view.capture = row + 1;
            }
            KeyboardAction::Reset => self.set_key(None),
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
                portable(k)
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
