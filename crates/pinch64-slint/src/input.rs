// SPDX-License-Identifier: GPL-3.0-or-later

//! Physical gameplay input. Menu shortcuts and text stay with Slint.
use std::collections::HashMap;

use pinch64_player::speed::{Control, Hotkey};
use pinch64_player::{KEY_COUNT, SpeedSettings};
use slint::winit_030::winit::keyboard::{Key, KeyCode, NamedKey};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Context {
    #[default]
    Blocked,
    Menu,
    Game,
}

/// A physical press retains its original action through modifier changes.
/// Keypad aliases have different identities but share the same stored code.
#[derive(Default)]
pub struct Keys {
    context: Context,
    down: HashMap<KeyCode, Held>,
    /// Fast-forward latched on by a modified fast-forward press.
    fast_latch: bool,
    /// Shift was pressed with the key for the next slot.
    previous_slot: bool,
    /// Slow motion latched on by a modified slow-motion press.
    slow_latch: bool,
}

/// Modifiers held with a press. Only Shift alone toggles a speed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mods {
    None,
    Shift,
    Other,
}

#[derive(Clone, Copy)]
enum Held {
    Game(u32),
    /// Holding the fast-forward key while the game has the keys.
    FastForward,
    /// Holding the slow-motion key while the game has the keys.
    SlowMotion,
    /// Holding the rewind key while the game has the keys.
    Rewind,
    /// Holding the GameShark button while the game has the keys.
    GameShark,
    Ui,
    Modified,
    Suppress,
}

fn activation(key: KeyCode) -> bool {
    matches!(key, KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Space)
}

impl Keys {
    pub fn context(&mut self, next: Context) -> bool {
        if self.context == next {
            return false;
        }
        self.context = next;
        self.fast_latch = false;
        self.slow_latch = false;
        // Releases from the previous context still belong to it. No repeat
        // may activate a menu action or republish a key after a resume.
        for (key, held) in &mut self.down {
            if activation(*key)
                || matches!(
                    held,
                    Held::Game(_)
                        | Held::FastForward
                        | Held::SlowMotion
                        | Held::Rewind
                        | Held::GameShark
                )
            {
                *held = Held::Suppress;
            }
        }
        true
    }

    pub fn clear(&mut self) {
        self.down.clear();
        self.context = Context::Blocked;
        self.fast_latch = false;
        self.slow_latch = false;
    }

    // Both physical Enter keys map to Slint's Return. In a menu expose
    // only the first press and last release. Otherwise releasing the
    // first key after a focus move can open a picker under a held key.
    fn other_menu_enter(&self, key: KeyCode) -> Option<Held> {
        let other = match key {
            KeyCode::Enter => KeyCode::NumpadEnter,
            KeyCode::NumpadEnter => KeyCode::Enter,
            _ => return None,
        };
        match (self.context, self.down.get(&other)) {
            (Context::Menu, Some(held @ (Held::Ui | Held::Modified))) => Some(*held),
            _ => None,
        }
    }

    /// True when the event belongs to the player instead of a Slint control.
    pub fn press_mapped(
        &mut self,
        (key, logical): (KeyCode, &Key),
        settings: SpeedSettings,
        mods: Mods,
        repeat: bool,
        synthetic: bool,
        bindings: &[u8; KEY_COUNT],
    ) -> bool {
        use std::collections::hash_map::Entry;

        let modified = mods != Mods::None;
        let other = self.other_menu_enter(key);
        let slot = match self.down.entry(key) {
            Entry::Occupied(entry) => return !matches!(entry.get(), Held::Ui) || activation(key),
            Entry::Vacant(slot) => slot,
        };
        if synthetic || self.context == Context::Blocked || (repeat && activation(key)) {
            slot.insert(Held::Suppress);
            return true;
        }
        if self.context == Context::Game
            && !modified
            && let Some(code) = portable(key)
            && let Some(index) = bindings.iter().position(|mapped| *mapped == code)
        {
            slot.insert(if repeat {
                Held::Suppress
            } else {
                Held::Game(1 << index)
            });
            return true;
        }
        if self.context == Context::Game
            && let Some(code) = player_code(key, logical)
            && let Some((latch, held)) = match code {
                c if c == settings.fast_key => Some((&mut self.fast_latch, Held::FastForward)),
                c if c == settings.slow_key => Some((&mut self.slow_latch, Held::SlowMotion)),
                _ => None,
            }
        {
            match mods {
                Mods::None => {
                    slot.insert(if repeat { Held::Suppress } else { held });
                }
                Mods::Shift => {
                    *latch ^= !repeat;
                    slot.insert(Held::Suppress);
                }
                // Other combinations such as Alt+Tab or Ctrl+Tab do nothing.
                Mods::Other => {
                    slot.insert(Held::Suppress);
                }
            }
            return true;
        }
        if self.context == Context::Game && player_code(key, logical) == Some(settings.rewind_key) {
            slot.insert(if repeat || modified {
                Held::Suppress
            } else {
                Held::Rewind
            });
            return true;
        }
        // A modifier pressed in another window can be down in Winit
        // without a press in Slint. Never forward a modified hotkey as
        // a plain quick save, load or other command after regaining focus.
        if modified && function_code(logical).is_some_and(|code| settings.hotkeys.contains(&code)) {
            self.previous_slot |= mods == Mods::Shift
                && !repeat
                && function_code(logical) == Some(settings.key(Control::Hotkey(Hotkey::NextSlot)));
            slot.insert(Held::Suppress);
            return true;
        }
        // The GameShark button is only for a game in play.
        if self.context == Context::Game
            && function_code(logical) == Some(settings.key(Control::Hotkey(Hotkey::GameShark)))
        {
            slot.insert(if repeat {
                Held::Suppress
            } else {
                Held::GameShark
            });
            return true;
        }
        // Tab never moves focus out of the game, even when it is no
        // longer a speed key. Escape pauses for menu access.
        if self.context == Context::Game && key == KeyCode::Tab {
            slot.insert(Held::Suppress);
            return true;
        }
        if let Some(held) = other {
            slot.insert(held);
            return true;
        }
        // A modifier held across a focus change may have no real press
        // in Slint. Keep the entire overlapping Return gesture together.
        if self.context == Context::Menu && modified && activation(key) {
            slot.insert(Held::Modified);
            return true;
        }
        slot.insert(Held::Ui);
        false
    }

    /// True once after a new press of Shift with the key for the next slot.
    pub fn take_previous_slot(&mut self) -> bool {
        std::mem::take(&mut self.previous_slot)
    }

    /// Consume a physical press until release. On X11 the first repeat
    /// after a synthetic press on focus gain can lack the repeat flag.
    pub fn take_press(&mut self, key: KeyCode, repeat: bool, synthetic: bool) -> bool {
        use std::collections::hash_map::Entry;
        if let Entry::Vacant(slot) = self.down.entry(key) {
            slot.insert(Held::Suppress);
            return !repeat && !synthetic;
        }
        false
    }

    pub fn capture(&mut self, key: KeyCode, repeat: bool, synthetic: bool) -> bool {
        self.take_press(key, repeat, synthetic) && self.context == Context::Menu
    }

    pub fn release(&mut self, key: KeyCode) -> bool {
        match self.down.remove(&key) {
            Some(
                Held::Game(_)
                | Held::FastForward
                | Held::SlowMotion
                | Held::Rewind
                | Held::GameShark
                | Held::Modified
                | Held::Suppress,
            ) => true,
            Some(Held::Ui) => self.other_menu_enter(key).is_some(),
            None => self.context == Context::Blocked || activation(key),
        }
    }

    /// Whether a fast-forward press from the current game context is held.
    pub fn fast_forward(&self) -> bool {
        self.fast_latch
            || self
                .down
                .values()
                .any(|held| matches!(held, Held::FastForward))
    }

    /// Whether a slow-motion press from the current game context is held
    /// or slow motion is latched on.
    pub fn slow_motion(&self) -> bool {
        self.slow_latch
            || self
                .down
                .values()
                .any(|held| matches!(held, Held::SlowMotion))
    }

    /// Whether the rewind key was pressed in the current game context and is
    /// still held.
    pub fn rewind(&self) -> bool {
        self.down.values().any(|held| matches!(held, Held::Rewind))
    }

    /// Whether the GameShark button was pressed in the current game context
    /// and is still held.
    pub fn gameshark(&self) -> bool {
        self.down
            .values()
            .any(|held| matches!(held, Held::GameShark))
    }

    pub fn mask(&self) -> u32 {
        self.down.values().fold(0, |mask, held| match held {
            Held::Game(value) => mask | value,
            _ => mask,
        })
    }
}

/// Match the function name Slint receives, even on a desktop that
/// sends it from outside the physical function row.
pub fn function_code(logical: &Key) -> Option<u8> {
    use NamedKey::*;
    const FUNCTIONS: [NamedKey; 12] = [F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12];
    let Key::Named(name) = logical else {
        return None;
    };
    let index = FUNCTIONS.iter().position(|key| name == key)?;
    Some(pinch64_player::speed::key::F1 + index as u8)
}

/// Editor and runtime share the function name. Tab and punctuation
/// keep their physical speed bindings even if remapped to a function key.
pub fn player_code(physical: KeyCode, logical: &Key) -> Option<u8> {
    use KeyCode::*;
    let code = match physical {
        Tab => b'\t',
        Backquote => b'`',
        Minus => b'-',
        Equal => b'=',
        BracketLeft => b'[',
        BracketRight => b']',
        Backslash => b'\\',
        Semicolon => b';',
        Quote => b'\'',
        Comma => b',',
        Period => b'.',
        Slash => b'/',
        _ => return function_code(logical),
    };
    debug_assert!(pinch64_player::speed::key::supported(code));
    Some(code)
}

/// How a speed key reads in the keyboard editor.
pub fn speed_label(code: u8) -> String {
    match code {
        b'\t' => "Tab".into(),
        0xF1..=0xFC => format!("F{}", code - 0xF0),
        _ => char::from(code).to_string(),
    }
}

pub fn portable(key: KeyCode) -> Option<u8> {
    use KeyCode::*;
    Some(match key {
        ArrowLeft => b'<',
        ArrowRight => b'>',
        ArrowUp => b'^',
        ArrowDown => b'v',
        Enter | NumpadEnter => b'\r',
        Space => b' ',
        KeyA => b'A',
        KeyB => b'B',
        KeyC => b'C',
        KeyD => b'D',
        KeyE => b'E',
        KeyF => b'F',
        KeyG => b'G',
        KeyH => b'H',
        KeyI => b'I',
        KeyJ => b'J',
        KeyK => b'K',
        KeyL => b'L',
        KeyM => b'M',
        KeyN => b'N',
        KeyO => b'O',
        KeyP => b'P',
        KeyQ => b'Q',
        KeyR => b'R',
        KeyS => b'S',
        KeyT => b'T',
        KeyU => b'U',
        KeyV => b'V',
        KeyW => b'W',
        KeyX => b'X',
        KeyY => b'Y',
        KeyZ => b'Z',
        Digit0 | Numpad0 => b'0',
        Digit1 | Numpad1 => b'1',
        Digit2 | Numpad2 => b'2',
        Digit3 | Numpad3 => b'3',
        Digit4 | Numpad4 => b'4',
        Digit5 | Numpad5 => b'5',
        Digit6 | Numpad6 => b'6',
        Digit7 | Numpad7 => b'7',
        Digit8 | Numpad8 => b'8',
        Digit9 | Numpad9 => b'9',
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use KeyCode::*;

    const FAST_FORWARD: KeyCode = Tab;
    const SLOW_MOTION: KeyCode = F8;
    const DEFAULT: &[u8; KEY_COUNT] = b"<>v^TGFHXCASZIKJL\rD";

    const FUNCTIONS: [(KeyCode, NamedKey); 12] = [
        (F1, NamedKey::F1),
        (F2, NamedKey::F2),
        (F3, NamedKey::F3),
        (F4, NamedKey::F4),
        (F5, NamedKey::F5),
        (F6, NamedKey::F6),
        (F7, NamedKey::F7),
        (F8, NamedKey::F8),
        (F9, NamedKey::F9),
        (F10, NamedKey::F10),
        (F11, NamedKey::F11),
        (F12, NamedKey::F12),
    ];

    fn unremapped(key: KeyCode) -> Key {
        FUNCTIONS
            .iter()
            .find(|(physical, _)| key == *physical)
            .map_or_else(|| Key::Character("".into()), |&(_, name)| name.into())
    }

    impl Keys {
        fn press(
            &mut self,
            key: KeyCode,
            mods: Mods,
            repeat: bool,
            synthetic: bool,
            bindings: &[u8; KEY_COUNT],
        ) -> bool {
            self.press_mapped(
                (key, &unremapped(key)),
                SpeedSettings::default(),
                mods,
                repeat,
                synthetic,
                bindings,
            )
        }
    }

    #[test]
    fn function_keys_follow_the_layout_but_the_original_press_owns_release() {
        let mut keys = Keys::default();
        keys.context(Context::Game);
        let settings = SpeedSettings::default();
        let screenshot = (F8, &NamedKey::F10.into());
        let slow = (F10, &NamedKey::F8.into());
        assert!(!keys.press_mapped(screenshot, settings, Mods::None, false, false, DEFAULT));
        assert!(!keys.slow_motion());
        assert!(keys.press_mapped(slow, settings, Mods::None, false, false, DEFAULT));
        assert!(keys.slow_motion());
        assert!(!keys.release(F8));
        assert!(keys.slow_motion());
        assert!(keys.release(F10));
        assert!(!keys.slow_motion());

        for active in [true, false] {
            assert!(keys.press_mapped(slow, settings, Mods::Shift, false, false, DEFAULT));
            assert!(keys.release(F10));
            assert_eq!(keys.slow_motion(), active);
        }

        for logical in [Key::Character("v".into()), NamedKey::F10.into()] {
            assert!(keys.press_mapped(
                (KeyX, &logical),
                settings,
                Mods::None,
                false,
                false,
                DEFAULT
            ));
            assert_eq!(keys.mask(), 1 << 8, "physical game input takes priority");
            assert!(keys.release(KeyX));
            assert_eq!(keys.mask(), 0);
        }
    }

    #[test]
    fn native_modifiers_guard_rebound_hotkeys_after_focus_returns() {
        let save = Control::Hotkey(Hotkey::QuickSave);
        let settings = SpeedSettings::default().bind(save, 0xF6).unwrap();
        for context in [Context::Game, Context::Menu] {
            for (modifier, mods) in [(ShiftLeft, Mods::Shift), (ControlLeft, Mods::Other)] {
                for physical in [F8, Insert, Minus] {
                    let command = (physical, &NamedKey::F6.into());
                    let mut keys = Keys::default();
                    keys.context(context);
                    // Slint never saw the synthetic modifier press.
                    assert!(keys.press(modifier, mods, false, true, DEFAULT));
                    assert!(keys.press_mapped(command, settings, mods, false, false, DEFAULT));
                    assert!(keys.release(modifier));
                    for repeat in [true, false] {
                        assert!(keys.press_mapped(
                            command,
                            settings,
                            Mods::None,
                            repeat,
                            false,
                            DEFAULT
                        ));
                    }
                    assert!(keys.release(physical));
                    assert!(!keys.slow_motion());
                    assert!(!keys.press_mapped(
                        command,
                        settings,
                        Mods::None,
                        false,
                        false,
                        DEFAULT
                    ));
                    assert!(!keys.release(physical));
                }
            }
        }
    }

    #[test]
    fn shift_with_the_slot_key_goes_back_once_for_each_press() {
        let slot = Control::Hotkey(Hotkey::NextSlot);
        let default = SpeedSettings::default();
        let moved = default.bind(slot, 0xFC).unwrap();
        for context in [Context::Game, Context::Menu] {
            for (settings, physical, logical) in
                [(default, F3, NamedKey::F3), (moved, F12, NamedKey::F12)]
            {
                let mut keys = Keys::default();
                keys.context(context);
                let mut press = |logical: NamedKey, mods, repeat, synthetic| {
                    let command = (physical, &logical.into());
                    let used =
                        keys.press_mapped(command, settings, mods, repeat, synthetic, DEFAULT);
                    let back = keys.take_previous_slot();
                    assert!(!keys.take_previous_slot());
                    // Held, it goes back once.
                    keys.press_mapped(command, settings, mods, true, false, DEFAULT);
                    assert!(!keys.take_previous_slot());
                    keys.release(physical);
                    (used, back)
                };
                assert_eq!(press(logical, Mods::Shift, false, false), (true, true));
                assert_eq!(press(logical, Mods::None, false, false), (false, false));
                assert_eq!(press(logical, Mods::Other, false, false), (true, false));
                assert_eq!(press(logical, Mods::Shift, true, false), (true, false));
                assert_eq!(press(logical, Mods::Shift, false, true), (true, false));
                assert_eq!(
                    press(NamedKey::F2, Mods::Shift, false, false),
                    (true, false)
                );
            }
        }
        // A blocked window, and a key that moved to something else.
        let mut keys = Keys::default();
        for (context, settings) in [(Context::Blocked, default), (Context::Game, moved)] {
            keys.context(context);
            let command = (F3, &NamedKey::F3.into());
            keys.press_mapped(command, settings, Mods::Shift, false, false, DEFAULT);
            assert!(!keys.take_previous_slot());
            keys.release(F3);
        }
    }

    #[test]
    fn physical_speed_keys_take_priority_in_play_but_still_guard_menu_shortcuts() {
        let settings = SpeedSettings::default()
            .bind(Control::SlowMotion, b'-')
            .unwrap();
        for physical in [Tab, Minus] {
            let press = (physical, &NamedKey::F2.into());
            let mut keys = Keys::default();
            keys.context(Context::Game);
            assert!(keys.press_mapped(press, settings, Mods::None, false, false, DEFAULT));
            assert_eq!(keys.fast_forward(), physical == Tab);
            assert_eq!(keys.slow_motion(), physical == Minus);
            assert!(keys.release(physical));
            assert!(!keys.fast_forward() && !keys.slow_motion());
            keys.context(Context::Menu);
            assert!(keys.press_mapped(press, settings, Mods::Shift, false, false, DEFAULT));
            assert!(keys.release(physical));
            assert!(!keys.press_mapped(press, settings, Mods::None, false, false, DEFAULT));
            assert!(!keys.release(physical));
        }
    }

    #[test]
    fn opening_only_takes_a_fresh_escape() {
        let mut keys = Keys::default();
        // A key held in another window is reported when focus returns.
        assert!(!keys.take_press(Escape, false, true));
        assert!(!keys.take_press(Escape, false, false));
        assert!(keys.release(Escape));
        assert!(keys.take_press(Escape, false, false));
        assert!(!keys.take_press(Escape, true, false));
        keys.context(Context::Game);
        assert!(keys.press(Escape, Mods::None, true, false, DEFAULT));
        assert!(keys.release(Escape));
        assert!(!keys.press(Escape, Mods::None, false, false, DEFAULT));
    }

    #[test]
    fn a_captured_key_cannot_reactivate_the_editor_or_become_game_input() {
        for key in [Enter, NumpadEnter, Space, KeyX, ArrowDown, Escape] {
            let mut keys = Keys::default();
            keys.context(Context::Menu);
            assert!(!keys.press(key, Mods::None, false, false, DEFAULT));
            // A second down, even without a repeat flag, is still held.
            assert!(!keys.capture(key, false, false));
            assert!(!keys.release(key));
            for (repeat, synthetic) in [(true, false), (false, true)] {
                assert!(!keys.capture(key, repeat, synthetic));
                assert!(!keys.capture(key, false, false));
                assert!(keys.release(key));
            }
            assert!(keys.capture(key, false, false));
            assert!(keys.press(key, Mods::None, true, false, DEFAULT));
            keys.context(Context::Game);
            assert!(keys.press(key, Mods::None, false, false, DEFAULT));
            assert_eq!(keys.mask(), 0);
            assert!(keys.release(key));
        }
    }

    #[test]
    fn native_modifiers_block_menu_activation_even_after_focus_returns() {
        for key in [Enter, NumpadEnter, Space] {
            let mut keys = Keys::default();
            keys.context(Context::Menu);
            // X11 can restore a held modifier without a real key press.
            assert!(keys.press(ControlLeft, Mods::Other, false, true, DEFAULT));
            assert!(keys.press(key, Mods::Other, false, false, DEFAULT));
            assert!(keys.release(ControlLeft));
            assert!(keys.press(key, Mods::None, true, false, DEFAULT));
            assert!(keys.release(key));
            assert!(!keys.press(key, Mods::None, false, false, DEFAULT));
            assert!(!keys.release(key));
        }
    }

    #[test]
    fn overlapping_menu_enters_have_one_down_and_up_for_slints_return_key() {
        for (first, second) in [(Enter, NumpadEnter), (NumpadEnter, Enter)] {
            for (up, last) in [(first, second), (second, first)] {
                let mut keys = Keys::default();
                keys.context(Context::Menu);
                assert!(!keys.press(first, Mods::None, false, false, DEFAULT));
                assert!(keys.press(second, Mods::None, false, false, DEFAULT));
                assert!(keys.release(up));
                assert!(keys.press(last, Mods::None, true, false, DEFAULT));
                assert!(!keys.release(last));
                assert!(!keys.press(second, Mods::None, false, false, DEFAULT));
                assert!(!keys.release(second));
            }
        }
    }

    #[test]
    fn both_menu_enters_follow_the_first_press_across_modifier_changes() {
        for first_modified in [true, false] {
            let mods = |modified| if modified { Mods::Other } else { Mods::None };
            for (up, last) in [(Enter, NumpadEnter), (NumpadEnter, Enter)] {
                let mut keys = Keys::default();
                keys.context(Context::Menu);
                assert_eq!(
                    keys.press(Enter, mods(first_modified), false, false, DEFAULT),
                    first_modified
                );
                assert!(keys.press(NumpadEnter, mods(!first_modified), false, false, DEFAULT));
                assert!(keys.release(up));
                assert_eq!(keys.release(last), first_modified);
                assert!(!keys.press(Enter, Mods::None, false, false, DEFAULT));
                assert!(!keys.release(Enter));
            }
        }
    }

    #[test]
    fn blocked_or_captured_enters_do_not_extend_a_menu_press() {
        let mut keys = Keys::default();
        keys.context(Context::Menu);
        assert!(!keys.press(Enter, Mods::None, false, false, DEFAULT));
        assert!(keys.capture(NumpadEnter, false, false));
        assert!(!keys.release(Enter));
        assert!(keys.release(NumpadEnter));
        assert!(!keys.press(Enter, Mods::None, false, false, DEFAULT));
        assert!(keys.press(NumpadEnter, Mods::None, false, false, DEFAULT));
        keys.context(Context::Blocked);
        keys.context(Context::Menu);
        assert!(keys.release(Enter));
        assert!(keys.release(NumpadEnter));
    }

    #[test]
    fn keypad_aliases_release_independently_and_use_the_existing_profile_codes() {
        let mut keys = Keys::default();
        keys.context(Context::Game);
        for (left, right, code) in [(Enter, NumpadEnter, b'\r'), (Digit3, Numpad3, b'3')] {
            let mut bindings = *DEFAULT;
            bindings[17] = code;
            for key in [left, right] {
                assert!(keys.press(key, Mods::None, false, false, &bindings));
            }
            assert!(keys.release(left));
            assert_eq!(keys.mask(), 1 << 17);
            assert!(keys.release(right));
            assert_eq!(keys.mask(), 0);
        }
        assert_eq!(portable(NumpadDecimal), None);
        assert_eq!(portable(Escape), None);
    }

    #[test]
    fn focus_and_menu_roundtrips_require_a_fresh_press() {
        let mut keys = Keys::default();
        keys.context(Context::Game);
        assert!(keys.press(KeyX, Mods::None, false, false, DEFAULT));
        assert_eq!(keys.mask(), 1 << 8);
        keys.context(Context::Menu);
        assert_eq!(keys.mask(), 0);
        assert!(!keys.press(Enter, Mods::None, false, false, DEFAULT));
        keys.context(Context::Game);
        keys.press(Enter, Mods::None, true, false, DEFAULT);
        keys.press(KeyX, Mods::None, true, false, DEFAULT);
        assert_eq!(keys.mask(), 0);
        keys.clear();
        keys.context(Context::Game);
        keys.press(KeyX, Mods::None, false, true, DEFAULT);
        assert_eq!(keys.mask(), 0);
        keys.release(KeyX);
        keys.press(KeyX, Mods::Other, false, false, DEFAULT);
        assert_eq!(keys.mask(), 0);
        keys.release(KeyX);
        keys.press(KeyX, Mods::None, false, false, DEFAULT);
        assert_eq!(keys.mask(), 1 << 8);
    }

    #[test]
    fn the_gameshark_button_is_held_only_in_the_game_and_never_toggles() {
        let mut keys = Keys::default();
        // A press in a menu belongs to the menu, even after play resumes.
        keys.context(Context::Menu);
        assert!(!keys.press(F7, Mods::None, false, false, DEFAULT));
        keys.context(Context::Game);
        assert!(!keys.gameshark());
        keys.release(F7);
        // A repeat of a press that this window never saw does nothing.
        assert!(keys.press(F7, Mods::None, true, false, DEFAULT));
        assert!(!keys.gameshark());
        keys.release(F7);
        for mods in [Mods::Shift, Mods::Other] {
            assert!(keys.press(F7, mods, false, false, DEFAULT));
            assert!(!keys.gameshark());
            keys.release(F7);
            assert!(!keys.gameshark());
        }
        // Game keys go on beside it, and it ends with its own release.
        assert!(keys.press(F7, Mods::None, false, false, DEFAULT));
        assert!(keys.press(KeyX, Mods::None, false, false, DEFAULT));
        assert!(keys.gameshark() && keys.mask() != 0);
        assert!(keys.release(KeyX));
        assert!(keys.gameshark());
        assert!(keys.release(F7));
        assert!(!keys.gameshark());
        // Pausing or losing the window lets go for good.
        keys.press(F7, Mods::None, false, false, DEFAULT);
        keys.context(Context::Menu);
        keys.context(Context::Game);
        assert!(!keys.gameshark());
        keys.release(F7);
        keys.press(F7, Mods::None, false, false, DEFAULT);
        keys.clear();
        assert!(!keys.gameshark());
        // It follows its binding.
        keys.context(Context::Game);
        let moved = SpeedSettings::default()
            .bind(Control::Hotkey(Hotkey::GameShark), 0xF5)
            .unwrap();
        for (key, held) in [(F7, false), (F5, true)] {
            keys.press_mapped(
                (key, &unremapped(key)),
                moved,
                Mods::None,
                false,
                false,
                DEFAULT,
            );
            assert_eq!(keys.gameshark(), held);
        }
    }

    #[test]
    fn fast_forward_lasts_only_while_its_key_stays_down_in_the_game() {
        assert_eq!(portable(FAST_FORWARD), None, "no game control can use it");
        let mut keys = Keys::default();
        // Menus and modified presses leave it to Slint or ignore it.
        keys.context(Context::Menu);
        assert!(!keys.press(FAST_FORWARD, Mods::None, false, false, DEFAULT));
        assert!(!keys.fast_forward());
        assert!(!keys.release(FAST_FORWARD));
        keys.context(Context::Game);
        // A repeat of a press made elsewhere never starts it.
        assert!(keys.press(FAST_FORWARD, Mods::None, true, false, DEFAULT));
        assert!(!keys.fast_forward());
        assert!(keys.release(FAST_FORWARD));
        assert!(keys.press(FAST_FORWARD, Mods::None, false, false, DEFAULT));
        assert!(keys.press(KeyX, Mods::None, false, false, DEFAULT));
        assert!(keys.fast_forward());
        assert_eq!(keys.mask(), 1 << 8, "game controls still work");
        assert!(keys.release(FAST_FORWARD));
        assert!(!keys.fast_forward());
        // Pausing ends it, and returning needs a fresh press.
        assert!(keys.press(FAST_FORWARD, Mods::None, false, false, DEFAULT));
        keys.context(Context::Menu);
        assert!(!keys.fast_forward());
        keys.context(Context::Game);
        assert!(keys.press(FAST_FORWARD, Mods::None, true, false, DEFAULT));
        assert!(!keys.fast_forward());
        assert!(keys.release(FAST_FORWARD));
        // So does losing window focus.
        assert!(keys.press(FAST_FORWARD, Mods::None, false, false, DEFAULT));
        keys.clear();
        assert!(!keys.fast_forward());
    }

    #[test]
    fn shift_toggles_each_speed_until_pressed_again_or_the_game_loses_its_keys() {
        let mut keys = Keys::default();
        keys.context(Context::Menu);
        // Menus leave both keys to Slint, so Tab still moves focus there.
        for key in [FAST_FORWARD, SLOW_MOTION] {
            assert!(!keys.press(key, Mods::Other, false, false, DEFAULT));
            assert!(!keys.release(key));
        }
        assert!(!keys.fast_forward() && !keys.slow_motion());
        keys.context(Context::Game);
        for (key, on) in [
            (FAST_FORWARD, Keys::fast_forward as fn(&Keys) -> bool),
            (SLOW_MOTION, Keys::slow_motion),
        ] {
            assert!(keys.press(key, Mods::Shift, false, false, DEFAULT));
            assert!(on(&keys));
            // Repeats never toggle again.
            assert!(keys.press(key, Mods::Shift, true, false, DEFAULT));
            assert!(keys.release(key));
            assert!(on(&keys), "stays on after release");
            assert!(keys.press(key, Mods::Shift, false, false, DEFAULT));
            assert!(keys.release(key));
            assert!(!on(&keys), "a second press turns it off");
            // Pausing or losing focus turns it off.
            assert!(keys.press(key, Mods::Shift, false, false, DEFAULT));
            assert!(keys.release(key));
            keys.context(Context::Menu);
            assert!(!on(&keys));
            keys.context(Context::Game);
            assert!(keys.press(key, Mods::Shift, false, false, DEFAULT));
            assert!(keys.release(key));
            keys.clear();
            assert!(!on(&keys));
            keys.context(Context::Game);
            // Other modifiers, such as Ctrl or Alt, toggle nothing.
            assert!(keys.press(key, Mods::Other, false, false, DEFAULT));
            assert!(keys.release(key));
            assert!(!on(&keys));
        }
    }

    #[test]
    fn rebound_speed_keys_replace_the_defaults_and_never_reach_the_game() {
        let mut keys = Keys::default();
        let settings = SpeedSettings::default()
            .bind(Control::Rewind, b'-')
            .unwrap()
            .bind(Control::FastForward, 0xFC)
            .unwrap()
            .bind(Control::SlowMotion, b'`')
            .unwrap();
        keys.context(Context::Game);
        // The old keys do nothing now, and Tab still stays in the game
        // instead of moving focus.
        for (key, kept) in [(FAST_FORWARD, true), (SLOW_MOTION, false)] {
            for mods in [Mods::None, Mods::Shift] {
                assert_eq!(
                    keys.press_mapped(
                        (key, &unremapped(key)),
                        settings,
                        mods,
                        false,
                        false,
                        DEFAULT
                    ),
                    kept
                );
                assert!(!keys.fast_forward() && !keys.slow_motion());
                assert_eq!(keys.mask(), 0);
                keys.release(key);
            }
        }
        assert!(keys.press_mapped(
            (F12, &unremapped(F12)),
            settings,
            Mods::None,
            false,
            false,
            DEFAULT
        ));
        assert!(keys.fast_forward());
        assert_eq!(keys.mask(), 0);
        assert!(keys.release(F12));
        assert!(keys.press_mapped(
            (Backquote, &unremapped(Backquote)),
            settings,
            Mods::Shift,
            false,
            false,
            DEFAULT
        ));
        assert!(keys.release(Backquote));
        assert!(keys.slow_motion(), "Shift toggles a rebound key too");
        keys.context(Context::Menu);
        keys.context(Context::Game);
        assert!(keys.press(FAST_FORWARD, Mods::None, false, false, DEFAULT));
        assert!(keys.fast_forward(), "the defaults return");
    }

    #[test]
    fn every_saved_speed_key_has_one_key_and_label() {
        let mut codes = Vec::new();
        for (i, (physical, name)) in FUNCTIONS.into_iter().enumerate() {
            let code = 0xF1 + i as u8;
            assert_eq!(player_code(physical, &name.into()), Some(code));
            assert_eq!(portable(physical), None);
            assert_eq!(speed_label(code), format!("F{}", i + 1));
            codes.push(code);
        }
        for key in [
            Tab,
            Backquote,
            Minus,
            Equal,
            BracketLeft,
            BracketRight,
            Backslash,
            Semicolon,
            Quote,
            Comma,
            Period,
            Slash,
        ] {
            assert_eq!(portable(key), None);
            codes.push(player_code(key, &unremapped(key)).unwrap());
        }
        codes.sort_unstable();
        let supported: Vec<_> = (0..=u8::MAX)
            .filter(|&code| pinch64_player::speed::key::supported(code))
            .collect();
        assert_eq!(codes, supported);
        assert_eq!(speed_label(b'\t'), "Tab");
        assert_eq!(speed_label(0xFC), "F12");
        assert_eq!(speed_label(b';'), ";");
    }

    #[test]
    fn rewind_lasts_only_while_its_key_stays_down_in_the_game() {
        use KeyCode::Backquote;
        let mut keys = Keys::default();
        keys.context(Context::Game);
        assert!(keys.press(Backquote, Mods::None, false, false, DEFAULT));
        assert!(keys.rewind() && !keys.slow_motion() && !keys.fast_forward());
        assert!(keys.release(Backquote) && !keys.rewind());
        // Shift does not keep it on, and a repeat is no press.
        for (mods, repeat) in [(Mods::Shift, false), (Mods::None, true)] {
            assert!(keys.press(Backquote, mods, repeat, false, DEFAULT));
            assert!(!keys.rewind());
            assert!(keys.release(Backquote) && !keys.rewind());
        }
        // The pause menu ends it, and the held key does not start it again.
        assert!(keys.press(Backquote, Mods::None, false, false, DEFAULT));
        keys.context(Context::Menu);
        keys.context(Context::Game);
        assert!(!keys.rewind());
        assert!(keys.release(Backquote));
        let moved = SpeedSettings::default()
            .bind(Control::Rewind, 0xFC)
            .unwrap();
        let f12 = (KeyCode::F12, &unremapped(KeyCode::F12));
        assert!(keys.press_mapped(f12, moved, Mods::None, false, false, DEFAULT));
        assert!(keys.rewind());
    }

    #[test]
    fn slow_motion_lasts_only_while_its_key_stays_down_in_the_game() {
        assert_eq!(portable(SLOW_MOTION), None, "no game control can use it");
        let mut keys = Keys::default();
        keys.context(Context::Game);
        assert!(keys.press(SLOW_MOTION, Mods::None, false, false, DEFAULT));
        assert!(keys.slow_motion() && !keys.fast_forward());
        assert!(keys.press(SLOW_MOTION, Mods::None, true, false, DEFAULT));
        assert!(keys.slow_motion(), "a repeat keeps the original press");
        assert!(keys.release(SLOW_MOTION));
        assert!(!keys.slow_motion());
        // A press held into the pause menu ends there and stays off after.
        assert!(keys.press(SLOW_MOTION, Mods::None, false, false, DEFAULT));
        keys.context(Context::Menu);
        assert!(!keys.slow_motion());
        keys.context(Context::Game);
        assert!(keys.press(SLOW_MOTION, Mods::None, true, false, DEFAULT));
        assert!(!keys.slow_motion());
        assert!(keys.release(SLOW_MOTION));
    }

    #[test]
    fn a_game_release_cannot_activate_a_button_that_appeared_while_held() {
        let mut keys = Keys::default();
        for key in [Enter, NumpadEnter, KeyX] {
            keys.context(Context::Game);
            assert!(keys.press(key, Mods::None, false, false, DEFAULT));
            keys.context(Context::Menu);
            assert!(keys.press(key, Mods::None, true, false, DEFAULT));
            assert!(keys.release(key));
            assert!(!keys.press(key, Mods::None, false, false, DEFAULT));
            assert!(!keys.release(key));
        }
        keys.clear();
        keys.context(Context::Menu);
        assert!(keys.release(Space));
        assert!(!keys.press(KeyO, Mods::Other, false, false, DEFAULT));
        assert!(!keys.release(KeyO));
    }
}
