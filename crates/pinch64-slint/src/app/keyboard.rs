// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_player::speed::{Control, HOTKEYS};
use pinch64_player::{
    EditResult, KEY_COUNT, KeyLayout, Observation, Pending, Phase, Player, Problem, SpeedSettings,
};
use slint::winit_030::winit::event::KeyEvent;
use slint::winit_030::winit::keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey};
use slint::{ModelRc, SharedString, VecModel};

use crate::input::{player_code, portable, speed_label};
use crate::{AppWindow, KeyboardAction, KeyboardStatus as Status, KeyboardView};

pub(super) struct Editor {
    view: KeyboardView,
    serial: u64,
    /// Reset all keys restores the game keys, then the speed keys.
    reset_speed: bool,
    /// The game keys are restored and the speed keys are saving.
    resetting_speed: bool,
    /// A one-handed layout is saving.
    layout: Option<KeyLayout>,
}

/// The layout a one-handed action chooses.
fn hand_layout(action: KeyboardAction) -> Option<KeyLayout> {
    match action {
        KeyboardAction::LeftHand => Some(KeyLayout::LeftHand),
        KeyboardAction::RightHand => Some(KeyLayout::RightHand),
        _ => None,
    }
}

/// The window's number for a saving layout: 1 left, 2 right, 0 none.
fn hand_row(layout: Option<KeyLayout>) -> i32 {
    match layout {
        Some(KeyLayout::LeftHand) => 1,
        Some(KeyLayout::RightHand) => 2,
        _ => 0,
    }
}

/// Rows 19 and 20 are the fast-forward and slow-motion keys, and rows 21
/// to 30 the player hotkeys and row 31 the rewind key, in `SpeedSettings::controls` order.
const PLAYER_ROWS: std::ops::Range<usize> = KEY_COUNT..KEY_COUNT + 13;

fn control(row: usize) -> Option<Control> {
    SpeedSettings::controls().nth(row.checked_sub(PLAYER_ROWS.start)?)
}

/// The stored code a key press gives the row being captured.
fn row_code(row: usize, physical: KeyCode, logical: &Key) -> Option<u8> {
    match control(row) {
        // A physical game binding takes priority in play. Don't offer
        // that same key as a second, potentially unreachable shortcut.
        Some(_) if portable(physical).is_some() => None,
        Some(control) => player_code(physical, logical).filter(|&code| control.accepts(code)),
        None => portable(physical),
    }
}

/// Physical Page Up/Down are menu scrolling keys, not binding candidates.
/// Keep physical game/keypad bindings when the logical name of a different
/// key changes (for example, Num Lock or a keyboard's Fn layer).
pub(super) fn capture_page_scroll(
    physical: PhysicalKey,
    logical: &Key,
    modifiers: ModifiersState,
    synthetic: bool,
) -> bool {
    !synthetic
        && modifiers.is_empty()
        && matches!(logical, Key::Named(NamedKey::PageUp | NamedKey::PageDown))
        && matches!(
            physical,
            PhysicalKey::Code(KeyCode::PageUp | KeyCode::PageDown) | PhysicalKey::Unidentified(_)
        )
}

/// The settings after binding a player row's key. None if the key's
/// current control can't take the row's key in a swap.
fn speed_change(speed: SpeedSettings, row: usize, code: u8) -> Option<SpeedSettings> {
    speed.bind(control(row)?, code)
}

/// One-based row that owns a key before an edit. On success it shows
/// the other side of a swap. On rejection it explains what to change.
fn other_row(keys: &[u8; KEY_COUNT], speed: SpeedSettings, row: usize, code: u8) -> i32 {
    let other = if PLAYER_ROWS.contains(&row) {
        SpeedSettings::controls()
            .position(|control| speed.key(control) == code)
            .map(|index| KEY_COUNT + index)
    } else {
        keys.iter().position(|&key| key == code)
    };
    other
        .filter(|&index| index != row)
        .map_or(0, |index| (index + 1) as i32)
}

/// The window's key text for each bound hotkey. Hotkeys are F1 to F12.
pub(super) fn hotkey_keys(hotkeys: [u8; HOTKEYS]) -> ModelRc<SharedString> {
    use slint::platform::Key::*;
    const KEYS: [slint::platform::Key; 12] = [F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12];
    ModelRc::new(VecModel::from(
        hotkeys
            .iter()
            .map(|&code| {
                KEYS.get(usize::from(code.wrapping_sub(0xF1)))
                    .map_or_else(SharedString::default, |&key| key.into())
            })
            .collect::<Vec<_>>(),
    ))
}

fn available(view: &Observation) -> bool {
    matches!(view.phase, Phase::Home | Phase::Paused)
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
            .chain(SpeedSettings::controls().map(|control| speed_label(speed.key(control))))
            .map(SharedString::from)
            .collect::<Vec<_>>(),
    ))
}

impl Editor {
    pub fn new(readable: bool, speed_readable: bool) -> Self {
        Self {
            serial: 0,
            reset_speed: false,
            resetting_speed: false,
            layout: None,
            view: KeyboardView {
                readable,
                speed_unreadable: !speed_readable,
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
        if !available(view) || self.showing() {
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
        if closing || !available(next) {
            self.reset_speed = false;
            self.resetting_speed = false;
            self.layout = None;
            self.view.layout = 0;
            self.view.capture = 0;
            self.view.showing = false;
            self.view.status = Status::Ready;
            self.clear_focus();
        } else if self.view.status == Status::Saving {
            let reset = self.view.capture == 0 && self.layout.is_none();
            self.view.capture = 0;
            let result = next.edit_result.unwrap_or(EditResult::Invalid);
            if matches!(result, EditResult::Saved | EditResult::Unsynced) {
                self.view.keys = labels(player);
            }
            // The game keys are reset. Now the speed keys, in their own file.
            // An unconfirmed game-key save stops there and says so.
            let second = std::mem::take(&mut self.resetting_speed);
            let layout = self.layout.take();
            self.view.layout = 0;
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
                EditResult::Saved if layout == Some(KeyLayout::LeftHand) => Status::LeftHand,
                EditResult::Saved if layout == Some(KeyLayout::RightHand) => Status::RightHand,
                EditResult::Saved if reset && self.view.speed_unreadable => Status::GameKeysReset,
                EditResult::Saved if reset => Status::Reset,
                EditResult::Saved => Status::Saved,
                EditResult::Invalid => Status::Unavailable,
                EditResult::Failed => Status::Failed,
                EditResult::Unsynced if reset && !second => Status::GameKeysUnsynced,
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
        editor.other_row = binding.map_or(0, |(row, code)| {
            other_row(self.player.keys(), self.player.speed(), row, code)
        });
        let queued = match binding {
            Some((row, code)) if PLAYER_ROWS.contains(&row) => {
                let Some(next) = speed_change(self.player.speed(), row, code) else {
                    // The key's control can't take this row's key, such as
                    // a hotkey offered Tab.
                    editor.capture = 0;
                    editor.status = Status::Taken;
                    return;
                };
                self.speed_readable && self.player.change_speed(&self.profile, next)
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
            // Reset can queue a second save while the observation still
            // shows the first receipt. Keep Back disabled across both.
            || self.keyboard.view.status == Status::Saving
            || self.picking
            || self.closing
            || !available(&self.view)
            // Controls shares the editor's live labels but has no write actions.
            || (self.keyboard.view.controls
                && !matches!(action, KeyboardAction::Back | KeyboardAction::Edit))
            || key != self.keyboard.view.key
        {
            return;
        }
        // Consume even a reset which finishes before the next projection.
        self.keyboard.view.key = SharedString::default();
        match action {
            KeyboardAction::Back if self.keyboard.capturing() => self.keyboard.cancel(),
            KeyboardAction::Edit => {
                // A room saves only picture settings in the profile.
                self.keyboard.view.controls =
                    self.view.phase != Phase::Home || self.view.room.is_some();
                self.keyboard.view.status = Status::Ready;
                self.keyboard.clear_focus();
            }
            // Home reaches the keys through Controls.
            KeyboardAction::Back
                if self.view.phase == Phase::Home && !self.keyboard.view.controls =>
            {
                self.keyboard.view.controls = true;
                self.keyboard.view.return_focus = true;
            }
            KeyboardAction::Back => {
                self.keyboard.view.showing = false;
                self.keyboard.view.return_focus = true;
            }
            _ if self.keyboard.capturing() || !self.keyboard.view.readable => {}
            KeyboardAction::Choose
                if PLAYER_ROWS.contains(&(row as usize)) && !self.speed_readable =>
            {
                self.keyboard.view.status = Status::SpeedUnreadable;
            }
            KeyboardAction::Choose if (0..PLAYER_ROWS.end as i32).contains(&row) => {
                self.keyboard.view.capture = row + 1;
            }
            KeyboardAction::LeftHand | KeyboardAction::RightHand => {
                let layout = hand_layout(action);
                if let Some(layout) = layout
                    && self.player.choose_key_layout(&self.profile, layout)
                {
                    self.keyboard.layout = Some(layout);
                    self.keyboard.view.layout = hand_row(Some(layout));
                    self.keyboard.view.status = Status::Saving;
                } else {
                    self.keyboard.view.status = Status::Unavailable;
                }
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
    pub(super) fn capture_key(&mut self, ui: &AppWindow, event: &KeyEvent, synthetic: bool) {
        let code = match event.physical_key {
            PhysicalKey::Code(k) => {
                if !self.keys.capture(k, event.repeat, synthetic) {
                    return;
                }
                if k == KeyCode::Escape {
                    self.keyboard.cancel();
                    self.observe(ui, false);
                    return;
                }
                let row = (self.keyboard.view.capture - 1) as usize;
                row_code(row, k, &event.logical_key)
            }
            _ if event.repeat || synthetic => return,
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
    use pinch64_player::speed::{Hotkey, key};

    #[test]
    fn capture_reserves_only_plain_page_scroll_keys() {
        for (physical, logical) in [
            (KeyCode::PageUp, NamedKey::PageUp),
            (KeyCode::PageDown, NamedKey::PageDown),
        ] {
            let logical = logical.into();
            for row in 0..PLAYER_ROWS.end {
                assert_eq!(row_code(row, physical, &logical), None);
            }
            let physical = PhysicalKey::Code(physical);
            assert!(capture_page_scroll(
                physical,
                &logical,
                ModifiersState::empty(),
                false
            ));
            assert!(!capture_page_scroll(
                physical,
                &logical,
                ModifiersState::SHIFT,
                false
            ));
            assert!(!capture_page_scroll(
                physical,
                &logical,
                ModifiersState::empty(),
                true
            ));
        }
        assert!(!capture_page_scroll(
            PhysicalKey::Code(KeyCode::Numpad3),
            &NamedKey::PageDown.into(),
            ModifiersState::empty(),
            false
        ));
        assert!(!capture_page_scroll(
            PhysicalKey::Code(KeyCode::ArrowUp),
            &NamedKey::PageUp.into(),
            ModifiersState::empty(),
            false
        ));
        assert!(!capture_page_scroll(
            PhysicalKey::Code(KeyCode::Escape),
            &NamedKey::Escape.into(),
            ModifiersState::empty(),
            false
        ));
        assert!(!capture_page_scroll(
            PhysicalKey::Code(KeyCode::PageDown),
            &NamedKey::F1.into(),
            ModifiersState::empty(),
            false
        ));
    }

    #[test]
    fn shortcuts_and_speed_keys_capture_the_function_name_shown_by_the_desktop() {
        assert_eq!(row_code(24, KeyCode::F10, &NamedKey::F6.into()), Some(0xF6));
        assert_eq!(
            row_code(24, KeyCode::Insert, &NamedKey::F6.into()),
            Some(0xF6)
        );
        assert_eq!(row_code(24, KeyCode::KeyX, &NamedKey::F6.into()), None);
        for (physical, code) in [(KeyCode::Tab, key::TAB), (KeyCode::Minus, b'-')] {
            assert_eq!(row_code(24, physical, &NamedKey::F6.into()), None);
            assert_eq!(row_code(19, physical, &NamedKey::F6.into()), Some(code));
        }
        assert_eq!(
            row_code(20, KeyCode::F10, &NamedKey::F8.into()),
            Some(key::F8)
        );
        assert_eq!(
            row_code(24, KeyCode::F10, &NamedKey::AudioVolumeUp.into()),
            None
        );
        assert_eq!(
            row_code(8, KeyCode::KeyX, &Key::Character("v".into())),
            Some(b'X')
        );
        assert_eq!(
            row_code(19, KeyCode::Minus, &Key::Character("ß".into())),
            Some(b'-')
        );
    }

    #[test]
    fn player_rows_take_their_keys_and_game_rows_take_game_keys() {
        let x = Key::Character("x".into());
        let f3 = NamedKey::F3.into();
        let tab = NamedKey::Tab.into();
        assert_eq!(row_code(0, KeyCode::KeyX, &x), Some(b'X'));
        assert_eq!(row_code(18, KeyCode::F3, &f3), None);
        for row in PLAYER_ROWS {
            assert_eq!(row_code(row, KeyCode::F3, &f3), Some(0xF3));
            assert_eq!(row_code(row, KeyCode::KeyX, &x), None);
        }
        // Speed rows also take Tab; hotkey rows take only function keys.
        assert_eq!(row_code(19, KeyCode::Tab, &tab), Some(key::TAB));
        assert_eq!(row_code(21, KeyCode::Tab, &tab), None);
        assert_eq!(
            row_code(25, KeyCode::Backquote, &Key::Character("`".into())),
            None
        );
        // Rewind is held like the speeds and takes the same keys.
        assert_eq!(row_code(31, KeyCode::Tab, &tab), Some(key::TAB));
        assert_eq!(row_code(32, KeyCode::F3, &f3), None);
    }

    #[test]
    fn each_player_row_binds_its_own_control() {
        let defaults = SpeedSettings::default();
        let fast = speed_change(defaults, 19, b'`').unwrap();
        assert_eq!((fast.fast_key, fast.slow_key), (b'`', key::F8));
        let slow = speed_change(defaults, 20, b'`').unwrap();
        assert_eq!((slow.fast_key, slow.slow_key), (key::TAB, b'`'));
        // The other control's key swaps them.
        let swapped = speed_change(defaults, 20, key::TAB).unwrap();
        assert_eq!((swapped.fast_key, swapped.slow_key), (key::F8, key::TAB));
        // Rows 21 to 30: quick save, quick load, frame advance, screenshot,
        // fullscreen, the GameShark button, the next state slot, mute,
        // quieter and louder.
        for (row, default) in (21..31).zip(Hotkey::DEFAULTS) {
            assert_eq!(defaults.key(control(row).unwrap()), default);
        }
        let quick = speed_change(defaults, 21, key::F9).unwrap();
        assert_eq!(quick.hotkeys[..3], [key::F9, key::F1, key::F2]);
        // Frame advance can't move to Tab, so fast-forward can't take F9.
        assert_eq!(speed_change(defaults, 19, key::F9), None);
        // The conflict should name the current owner, even after a swap.
        let keys = *b"<>v^TGFHXCASZIKJL\rD";
        assert_eq!(other_row(&keys, defaults, 19, key::F9), 24);
        assert_eq!(speed_change(quick, 19, key::F9), None);
        assert_eq!(other_row(&keys, quick, 19, key::F9), 22);
        assert_eq!(other_row(&keys, quick, 0, b'>'), 2);
        assert_eq!(other_row(&keys, quick, 1, b'>'), 0);
        assert_eq!(other_row(&keys, quick, 1, b'W'), 0);
        let rewind = speed_change(defaults, 31, key::F12).unwrap();
        assert_eq!((rewind.rewind_key, rewind.fast_key), (key::F12, key::TAB));
        assert_eq!(speed_change(defaults, 32, 0xF3), None);
    }

    #[test]
    fn each_hand_chooses_its_own_layout() {
        assert_eq!(
            hand_layout(KeyboardAction::LeftHand),
            Some(KeyLayout::LeftHand)
        );
        assert_eq!(
            hand_layout(KeyboardAction::RightHand),
            Some(KeyLayout::RightHand)
        );
        assert_eq!(hand_layout(KeyboardAction::Reset), None);
        assert_eq!(hand_row(Some(KeyLayout::LeftHand)), 1);
        assert_eq!(hand_row(Some(KeyLayout::RightHand)), 2);
        assert_eq!(hand_row(None), 0);
    }

    #[test]
    fn a_saved_layout_reports_its_hand_and_a_failure_reports_nothing_changed() {
        let profile =
            std::env::temp_dir().join(format!("pinch64-key-layout-{}", std::process::id()));
        assert!(!profile.exists());
        let (mut player, _) = Player::connect(&profile, || {}).unwrap();
        let mut view = player.observe(false);
        view.phase = Phase::Paused;
        for (layout, result, status) in [
            (KeyLayout::LeftHand, EditResult::Saved, Status::LeftHand),
            (KeyLayout::RightHand, EditResult::Saved, Status::RightHand),
            (KeyLayout::LeftHand, EditResult::Failed, Status::Failed),
            (KeyLayout::RightHand, EditResult::Unsynced, Status::Unsynced),
        ] {
            let mut editor = Editor::new(true, true);
            assert!(editor.open(&player, &view, false));
            editor.layout = Some(layout);
            editor.view.layout = hand_row(Some(layout));
            editor.view.status = Status::Saving;
            view.edit_result = Some(result);
            editor.reconcile(&mut player, &profile, &view, false);
            assert_eq!(editor.view.status, status, "{layout:?} {result:?}");
            assert_eq!((editor.layout, editor.view.layout), (None, 0));
            // The next save without a layout is a plain reset.
            editor.view.status = Status::Saving;
            view.edit_result = Some(EditResult::Saved);
            editor.reconcile(&mut player, &profile, &view, false);
            assert_eq!(editor.view.status, Status::Reset);
        }
        // Closing as a layout save ends forgets the layout, so a later key
        // save reports itself.
        let mut editor = Editor::new(true, true);
        assert!(editor.open(&player, &view, false));
        editor.layout = Some(KeyLayout::LeftHand);
        editor.view.layout = 1;
        editor.view.status = Status::Saving;
        view.edit_result = Some(EditResult::Saved);
        editor.reconcile(&mut player, &profile, &view, true);
        assert_eq!((editor.layout, editor.view.layout), (None, 0));
        assert!(editor.open(&player, &view, false));
        editor.view.capture = 9;
        editor.view.status = Status::Saving;
        editor.reconcile(&mut player, &profile, &view, false);
        assert_eq!(editor.view.status, Status::Saved);
        player.finish().unwrap();
        assert!(!profile.exists());
    }

    #[cfg(slint_inspection)]
    #[test]
    fn reset_does_not_claim_unreadable_shortcuts_were_restored() {
        use crate::app::Desktop;
        use crate::app::setup::folder::tests::{connect, press};
        use slint::Model;
        use std::time::{Duration, Instant};

        i_slint_backend_testing::init_no_event_loop();
        let folder = tempfile::tempdir().unwrap();
        let profile = folder.path();
        let speed = profile.join("speed.bin");
        std::fs::write(&speed, b"unreadable").unwrap();
        let (ui, app) = connect(profile, false, None);
        press(&ui, "Controls…");
        press(&ui, "Change keys…");
        let save = |label| {
            let scope = press(&ui, label);
            let started = Instant::now();
            while ui.get_keyboard().status == Status::Saving {
                assert!(started.elapsed() < Duration::from_secs(30));
                std::thread::sleep(Duration::from_millis(2));
                app.borrow_mut().observe(&ui, false);
            }
            (scope, ui.get_keyboard())
        };
        let (_, left) = save("Left-hand keys");
        assert_eq!(left.keys.row_data(0).unwrap(), "A");
        let (scope, result) = save("Reset game keys");
        assert_eq!(result.keys.row_data(0).unwrap(), "<");
        assert_eq!(std::fs::read(&speed).unwrap(), b"unreadable");
        assert_eq!(result.status, Status::GameKeysReset);
        assert!(scope.contains("only game keys"));
        Desktop::finish(app).unwrap();
    }

    #[test]
    fn an_unconfirmed_first_save_stops_before_resetting_shortcuts() {
        let folder = tempfile::tempdir().unwrap();
        let profile = folder.path();
        let initial = SpeedSettings::default()
            .bind(Control::Rewind, key::F12)
            .unwrap();
        initial.save(profile, SpeedSettings::default()).unwrap();
        let (mut player, _) = Player::connect(profile, || {}).unwrap();
        let mut view = player.observe(false);
        let mut editor = Editor::new(true, true);
        assert!(editor.open(&player, &view, false));
        editor.reset_speed = true;
        editor.view.status = Status::Saving;
        view.edit_result = Some(EditResult::Unsynced);
        editor.reconcile(&mut player, profile, &view, false);
        assert_eq!(editor.view.status, Status::GameKeysUnsynced);
        player.finish().unwrap();
        assert_eq!(SpeedSettings::load(profile).unwrap(), initial);
    }

    #[cfg(slint_inspection)]
    #[test]
    fn back_between_reset_writes_keeps_the_second_result_visible() {
        use crate::app::Desktop;
        use crate::app::setup::folder::tests::{connect, press};
        use std::time::{Duration, Instant};

        i_slint_backend_testing::init_no_event_loop();
        let folder = tempfile::tempdir().unwrap();
        let profile = folder.path();
        let initial = SpeedSettings::default()
            .bind(Control::Rewind, key::F12)
            .unwrap();
        initial.save(profile, SpeedSettings::default()).unwrap();
        let (ui, app) = connect(profile, false, None);
        press(&ui, "Controls…");
        press(&ui, "Change keys…");

        // Someone else changed the speed keys. The game-key reset will
        // succeed but the speed reset must not overwrite this newer file.
        let newer = initial.bind(Control::Rewind, b';').unwrap();
        newer.save(profile, initial).unwrap();
        press(&ui, "Reset all keys");
        let started = Instant::now();
        let observe = || {
            assert!(started.elapsed() < Duration::from_secs(30));
            std::thread::sleep(Duration::from_millis(2));
            app.borrow_mut().observe(&ui, false);
        };
        while app.borrow().view.pending == Pending::SavingSettings {
            observe();
        }
        let shown = ui.get_keyboard();
        assert!(app.borrow().keyboard.resetting_speed);
        assert_eq!(app.borrow().view.pending, Pending::None);
        assert_eq!(shown.status, Status::Saving);
        ui.invoke_keyboard_action(KeyboardAction::Back, 0, shown.key.clone());
        assert_eq!(ui.get_keyboard(), shown);
        while ui.get_keyboard().status == Status::Saving {
            observe();
        }
        let result = ui.get_keyboard();
        assert!(result.showing && !result.controls);
        assert_eq!(result.status, Status::SpeedFailed);
        assert_eq!(SpeedSettings::load(profile).unwrap(), newer);
        press(&ui, "Done");
        assert!(ui.get_showing_controls());
        Desktop::finish(app).unwrap();
    }

    #[test]
    fn hotkeys_reach_the_window_as_its_function_keys() {
        use slint::Model;
        use slint::platform::Key;
        let keys = hotkey_keys([0xF1, 0xFC, 0xF5, 0xF9, 0x09, 0xF7, 0xF3, 0xF4, 0xF2, 0xF6]);
        let text = |key: Key| SharedString::from(key);
        assert_eq!(
            keys.iter().collect::<Vec<_>>(),
            [
                text(Key::F1),
                text(Key::F12),
                text(Key::F5),
                text(Key::F9),
                SharedString::default(),
                text(Key::F7),
                text(Key::F3),
                text(Key::F4),
                text(Key::F2),
                text(Key::F6),
            ]
        );
    }
}
