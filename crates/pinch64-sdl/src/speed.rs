// SPDX-License-Identifier: GPL-3.0-or-later

use crate::bindings::SettingsFile;
use pinch64_host::WriteStateError;
use std::io::{self, Read};
use std::path::Path;

const SETTINGS: SettingsFile = SettingsFile {
    name: "speed.bin",
    kind: "speed",
    header: *b"P64SPD\x0b",
};
/// The versions that load, each with how many speed settings, hotkeys and
/// shortcuts it holds. Version 1 held only the limit and slow-motion speed.
/// Version 2 added fast-forward sound and the speed keys, version 3 the
/// hotkeys, version 4 the shortcuts, version 5 the GameShark button,
/// version 6 the next state slot, version 7 the volume keys, version 8
/// [`Settings::background`] at the end, version 9 the rewind controls and
/// version 10 the previous game. Version 11 adds optional frame advance.
const VERSIONS: [(u8, [usize; 4]); 11] = [
    (1, [3, 0, 0, 0]),
    (2, [SPEEDS, 0, 0, 0]),
    (3, [SPEEDS, 5, 0, 0]),
    (4, [SPEEDS, 5, 5, 0]),
    (5, [SPEEDS, 6, 6, 0]),
    (6, [SPEEDS, 7, 7, 0]),
    (7, [SPEEDS, HOTKEYS, 7, 0]),
    (8, [SPEEDS, HOTKEYS, 7, 1]),
    (9, [SPEEDS, HOTKEYS, 8, LENGTH - BACKGROUND]),
    (10, [SPEEDS, HOTKEYS, 9, LENGTH - BACKGROUND]),
    (11, [SPEEDS, HOTKEYS, SHORTCUTS, LENGTH - BACKGROUND]),
];
/// The controls added since version 4 and the version that added each, in
/// stored order.
const ADDED_HOTKEYS: [(u8, Hotkey); 5] = [
    (5, Hotkey::GameShark),
    (6, Hotkey::NextSlot),
    (7, Hotkey::Mute),
    (7, Hotkey::Quieter),
    (7, Hotkey::Louder),
];
const ADDED_SHORTCUTS: [(u8, Shortcut); 4] = [
    (5, Shortcut::GameShark),
    (6, Shortcut::NextSlot),
    (9, Shortcut::Rewind),
    (10, Shortcut::PreviousGame),
];
/// Bytes before the hotkeys.
const SPEEDS: usize = 6;
const BACKGROUND: usize = SPEEDS + HOTKEYS + SHORTCUTS;
const REWIND: usize = BACKGROUND + 1;
const REWIND_KEY: usize = REWIND + 1;
const LENGTH: usize = REWIND_KEY + 1;

/// Keys the player's own controls can use. None of them can drive a game
/// control, so they never collide with game keys. Escape always pauses and
/// Alt+Enter always switches fullscreen.
pub mod key {
    pub const TAB: u8 = b'\t';
    pub const BACKQUOTE: u8 = b'`';
    /// F1 to F12 are 0xF1 to 0xFC.
    pub const F1: u8 = 0xF1;
    pub const F2: u8 = 0xF2;
    pub const F3: u8 = 0xF3;
    pub const F4: u8 = 0xF4;
    pub const F5: u8 = 0xF5;
    pub const F6: u8 = 0xF6;
    pub const F7: u8 = 0xF7;
    pub const F8: u8 = 0xF8;
    pub const F9: u8 = 0xF9;
    pub const F10: u8 = 0xFA;
    pub const F11: u8 = 0xFB;
    pub const F12: u8 = 0xFC;
    pub const PUNCTUATION: &[u8] = b"-=[]\\;',./";

    /// A key fast-forward, slow motion or rewind can use.
    pub fn supported(key: u8) -> bool {
        matches!(key, TAB | BACKQUOTE) || function(key) || PUNCTUATION.contains(&key)
    }

    /// A function key, the only keys a hotkey can use. Tab and punctuation
    /// would take menu navigation or typing away on the pause menu.
    pub fn function(key: u8) -> bool {
        (F1..=F12).contains(&key)
    }
}

/// Player hotkeys besides the speed keys, in stored order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Hotkey {
    QuickSave,
    QuickLoad,
    FrameAdvance,
    Screenshot,
    Fullscreen,
    /// Held as the GameShark button, which some cheats wait for.
    GameShark,
    NextSlot,
    Mute,
    Quieter,
    Louder,
}

/// Number of [`Hotkey`]s.
pub const HOTKEYS: usize = 10;

impl Hotkey {
    pub const ALL: [Self; HOTKEYS] = [
        Self::QuickSave,
        Self::QuickLoad,
        Self::FrameAdvance,
        Self::Screenshot,
        Self::Fullscreen,
        Self::GameShark,
        Self::NextSlot,
        Self::Mute,
        Self::Quieter,
        Self::Louder,
    ];
    /// F2 and F1 as in DuckStation, F9 frame advance, F10 screenshot, F11
    /// fullscreen, F7 the GameShark button, F3 the next state slot, F4 mute,
    /// F5 quieter and F6 louder.
    pub const DEFAULTS: [u8; HOTKEYS] = [
        key::F2,
        key::F1,
        key::F9,
        key::F10,
        key::F11,
        key::F7,
        key::F3,
        key::F4,
        key::F5,
        key::F6,
    ];
}

/// The primary gamepad's shortcuts: Back held with another control, in
/// stored order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Shortcut {
    FastForward,
    SlowMotion,
    QuickSave,
    QuickLoad,
    Screenshot,
    /// As [`Hotkey::GameShark`].
    GameShark,
    NextSlot,
    Rewind,
    PreviousGame,
    FrameAdvance,
}

/// Number of [`Shortcut`]s.
pub const SHORTCUTS: usize = 10;

impl Shortcut {
    pub const ALL: [Self; SHORTCUTS] = [
        Self::FastForward,
        Self::SlowMotion,
        Self::QuickSave,
        Self::QuickLoad,
        Self::Screenshot,
        Self::GameShark,
        Self::NextSlot,
        Self::Rewind,
        Self::PreviousGame,
        Self::FrameAdvance,
    ];
    /// No button or trigger assigned. Never a physical gamepad source.
    pub const UNASSIGNED: u8 = u8::MAX;

    /// Gamepad sources, as in [`crate::pad_bindings`]: the right and left
    /// triggers, the right and left bumpers and the top, right and left face
    /// buttons, and left and up on the D-pad. Frame advance starts unassigned.
    pub const DEFAULTS: [u8; SHORTCUTS] = [16, 2, 9, 8, 15, 14, 1, 6, 4, Self::UNASSIGNED];

    /// Whether a gamepad source can complete a shortcut: a button or a
    /// trigger, but not a right-stick direction.
    pub fn accepts(source: u8) -> bool {
        matches!(source, 0..=9 | 14..=16)
    }
}

/// A player control with a rebindable key.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Control {
    FastForward,
    SlowMotion,
    Rewind,
    Hotkey(Hotkey),
}

impl Control {
    /// Whether this control can use a key.
    pub fn accepts(self, key: u8) -> bool {
        match self {
            Self::FastForward | Self::SlowMotion | Self::Rewind => key::supported(key),
            Self::Hotkey(_) => key::function(key),
        }
    }
}

/// Fast-forward limits the player can choose, in percent of normal speed.
/// Zero is unlimited, the default, as in other emulators.
pub const FAST_LIMITS: [u16; 6] = [0, 150, 200, 300, 400, 500];
/// Slow-motion speeds the player can choose, in percent of normal speed.
pub const SLOW_SPEEDS: [u8; 3] = [25, 50, 75];

/// Speed controls and player hotkeys shared by every game in a profile.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Settings {
    /// Fast-forward limit in percent of normal speed. Zero is unlimited.
    pub fast_limit: u16,
    /// Slow-motion speed in percent of normal speed.
    pub slow_speed: u8,
    /// Play sound during fast-forward instead of muting it.
    pub fast_audio: bool,
    /// The keys that hold fast-forward and slow motion. With Shift they
    /// toggle. See [`key`].
    pub fast_key: u8,
    pub slow_key: u8,
    /// Hotkeys in [`Hotkey::ALL`] order.
    pub hotkeys: [u8; HOTKEYS],
    /// Gamepad sources completing the shortcuts, in [`Shortcut::ALL`]
    /// order.
    pub shortcuts: [u8; SHORTCUTS],
    /// Play on while another window has the focus, instead of pausing.
    pub background: bool,
    /// Keep the last seconds of play in memory, so that a held control can
    /// go back through them.
    pub rewind: bool,
    /// The key that goes back while held.
    pub rewind_key: u8,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            fast_limit: 0,
            slow_speed: 50,
            fast_audio: false,
            fast_key: key::TAB,
            slow_key: key::F8,
            hotkeys: Hotkey::DEFAULTS,
            shortcuts: Shortcut::DEFAULTS,
            background: false,
            rewind: false,
            rewind_key: key::BACKQUOTE,
        }
    }
}

impl Settings {
    pub fn load(profile: &Path) -> io::Result<Self> {
        let Some(file) = SETTINGS.open(profile)? else {
            return Ok(Self::default());
        };
        let mut bytes = Vec::new();
        // One byte past the longest record shows a longer file is invalid.
        file.take((SETTINGS.header.len() + LENGTH + 1) as u64)
            .read_to_end(&mut bytes)?;
        let (header, payload) = bytes
            .split_at_checked(SETTINGS.header.len())
            .ok_or_else(|| SETTINGS.invalid())?;
        let (version, lengths) = VERSIONS
            .into_iter()
            .find(|(version, lengths)| {
                header[..6] == SETTINGS.header[..6]
                    && header[6] == *version
                    && payload.len() == lengths.iter().sum()
            })
            .ok_or_else(|| SETTINGS.invalid())?;
        // Keep the defaults for what an older record lacks.
        let mut record = Self::default().bytes();
        let mut rest = payload;
        let starts = [0, SPEEDS, SPEEDS + HOTKEYS, BACKGROUND];
        for (start, length) in starts.into_iter().zip(lengths) {
            let (stored, after) = rest.split_at(length);
            // Earlier formats required a real source for every stored shortcut.
            if version < 11 && start == SPEEDS + HOTKEYS && stored.contains(&Shortcut::UNASSIGNED) {
                return Err(SETTINGS.invalid());
            }
            record[start..start + length].copy_from_slice(stored);
            rest = after;
        }
        let flag = |byte| match byte {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(SETTINGS.invalid()),
        };
        let settings = Self {
            fast_limit: u16::from_le_bytes([record[0], record[1]]),
            slow_speed: record[2],
            fast_audio: flag(record[3])?,
            fast_key: record[4],
            slow_key: record[5],
            hotkeys: record[SPEEDS..SPEEDS + HOTKEYS].try_into().unwrap(),
            shortcuts: record[SPEEDS + HOTKEYS..BACKGROUND].try_into().unwrap(),
            background: flag(record[BACKGROUND])?,
            rewind: flag(record[REWIND])?,
            rewind_key: record[REWIND_KEY],
        };
        let settings = match version {
            2 => settings.release_hotkeys(),
            _ => settings,
        }
        .place_added(version);
        settings
            .valid()
            .then_some(settings)
            .ok_or_else(|| SETTINGS.invalid())
    }

    /// Version 2 allowed F1, F2 and F10 as speed keys before they became
    /// default hotkeys. A record that binds one keeps its other settings,
    /// and that control takes its default key, or the other default if
    /// that one is taken.
    fn release_hotkeys(mut self) -> Self {
        const TAKEN: [u8; 3] = [key::F1, key::F2, key::F10];
        let defaults = Self::default();
        if TAKEN.contains(&self.fast_key) {
            self.fast_key = if self.slow_key == defaults.fast_key {
                defaults.slow_key
            } else {
                defaults.fast_key
            };
        }
        if TAKEN.contains(&self.slow_key) {
            self.slow_key = if self.fast_key == defaults.slow_key {
                defaults.fast_key
            } else {
                defaults.slow_key
            };
        }
        self
    }

    /// A record lacks the controls that later versions added. Those of each
    /// version in turn keep the defaults that are free. The rest take the
    /// first keys and gamepad sources that nothing uses. There are at least
    /// as many of both as there are controls.
    fn place_added(mut self, version: u8) -> Self {
        let lacking = |added: u8| added > version;
        let mut used: Vec<u8> = Self::controls()
            .filter(|&control| {
                if control == Control::Rewind {
                    return !lacking(9);
                }
                !ADDED_HOTKEYS
                    .iter()
                    .any(|&(added, new)| lacking(added) && control == Control::Hotkey(new))
            })
            .map(|control| self.key(control))
            .collect();
        for group in ADDED_HOTKEYS.chunk_by(|a, b| a.0 == b.0) {
            if !lacking(group[0].0) {
                continue;
            }
            let (free, taken): (Vec<_>, Vec<_>) = group
                .iter()
                .map(|&(_, hotkey)| hotkey as usize)
                .partition(|&hotkey| !used.contains(&self.hotkeys[hotkey]));
            used.extend(free.iter().map(|&hotkey| self.hotkeys[hotkey]));
            for hotkey in taken {
                let key = (key::F1..=key::F12)
                    .find(|key| !used.contains(key))
                    .expect("a function key is free");
                self.hotkeys[hotkey] = key;
                used.push(key);
            }
        }
        if lacking(9) {
            self.rewind_key = [self.rewind_key, key::TAB]
                .into_iter()
                .chain(key::F1..=key::F12)
                .find(|key| !used.contains(key))
                .expect("a key is free");
        }
        for (index, &(added, shortcut)) in ADDED_SHORTCUTS.iter().enumerate() {
            if !lacking(added) {
                continue;
            }
            // This one and those after it only have their defaults.
            let unplaced = &ADDED_SHORTCUTS[index..];
            let used = |source| {
                Shortcut::ALL.into_iter().any(|other| {
                    let placed = !unplaced.iter().any(|new| other == new.1);
                    placed && self.shortcuts[other as usize] == source
                })
            };
            let source = std::iter::once(self.shortcuts[shortcut as usize])
                .chain(0..=16)
                .find(|&source| Shortcut::accepts(source) && !used(source));
            self.shortcuts[shortcut as usize] = source.expect("a source is free");
        }
        self
    }

    /// Replace the settings if they still match the editor's prior settings.
    /// A directory-sync error reports that replacement already took place.
    pub fn save(self, profile: &Path, previous: Self) -> Result<(), WriteStateError> {
        if !self.valid() {
            return Err(SETTINGS.invalid().into());
        }
        SETTINGS.save(profile, &self.bytes(), || {
            Ok(Self::load(profile)? == previous)
        })
    }

    /// The settings with the next fast-forward limit in [`FAST_LIMITS`].
    pub fn next_fast_limit(self) -> Self {
        Self {
            fast_limit: next(&FAST_LIMITS, self.fast_limit),
            ..self
        }
    }

    /// The settings with the next slow-motion speed in [`SLOW_SPEEDS`].
    pub fn next_slow_speed(self) -> Self {
        Self {
            slow_speed: next(&SLOW_SPEEDS, self.slow_speed),
            ..self
        }
    }

    /// The settings with fast-forward sound switched.
    pub fn toggle_fast_audio(self) -> Self {
        Self {
            fast_audio: !self.fast_audio,
            ..self
        }
    }

    /// The settings with the choice for other windows switched.
    pub fn toggle_background(self) -> Self {
        Self {
            background: !self.background,
            ..self
        }
    }

    /// The settings with rewind switched.
    pub fn toggle_rewind(self) -> Self {
        Self {
            rewind: !self.rewind,
            ..self
        }
    }

    /// The key of a control.
    pub fn key(self, control: Control) -> u8 {
        match control {
            Control::FastForward => self.fast_key,
            Control::SlowMotion => self.slow_key,
            Control::Rewind => self.rewind_key,
            Control::Hotkey(hotkey) => self.hotkeys[hotkey as usize],
        }
    }

    fn key_mut(&mut self, control: Control) -> &mut u8 {
        match control {
            Control::FastForward => &mut self.fast_key,
            Control::SlowMotion => &mut self.slow_key,
            Control::Rewind => &mut self.rewind_key,
            Control::Hotkey(hotkey) => &mut self.hotkeys[hotkey as usize],
        }
    }

    /// Every control, speed keys first and rewind last.
    pub fn controls() -> impl Iterator<Item = Control> {
        [Control::FastForward, Control::SlowMotion]
            .into_iter()
            .chain(Hotkey::ALL.map(Control::Hotkey))
            .chain([Control::Rewind])
    }

    /// Assign a key to a control. Choosing another control's key swaps
    /// them. None if the control can't use the key, or the control that
    /// has it can't take this control's key, such as a hotkey offered Tab.
    pub fn bind(mut self, control: Control, key: u8) -> Option<Self> {
        if !control.accepts(key) {
            return None;
        }
        let previous = self.key(control);
        if let Some(other) =
            Self::controls().find(|&other| other != control && self.key(other) == key)
        {
            if !other.accepts(previous) {
                return None;
            }
            *self.key_mut(other) = previous;
        }
        *self.key_mut(control) = key;
        Some(self)
    }

    /// Assign a gamepad source to a shortcut. Choosing another shortcut's
    /// source swaps them. Frame advance can also be cleared explicitly.
    pub fn bind_shortcut(mut self, shortcut: Shortcut, source: u8) -> Option<Self> {
        if shortcut == Shortcut::FrameAdvance && source == Shortcut::UNASSIGNED {
            self.shortcuts[shortcut as usize] = source;
            return Some(self);
        }
        if !Shortcut::accepts(source) {
            return None;
        }
        let index = shortcut as usize;
        if let Some(other) = self.shortcuts.iter().position(|&used| used == source) {
            self.shortcuts[other] = self.shortcuts[index];
        }
        self.shortcuts[index] = source;
        Some(self)
    }

    /// Default keys, keeping the other settings and the gamepad shortcuts.
    pub fn default_keys(self) -> Self {
        let defaults = Self::default();
        Self {
            fast_key: defaults.fast_key,
            slow_key: defaults.slow_key,
            rewind_key: defaults.rewind_key,
            hotkeys: defaults.hotkeys,
            ..self
        }
    }

    fn bytes(self) -> [u8; LENGTH] {
        let [low, high] = self.fast_limit.to_le_bytes();
        let mut record = [0; LENGTH];
        record[..SPEEDS].copy_from_slice(&[
            low,
            high,
            self.slow_speed,
            u8::from(self.fast_audio),
            self.fast_key,
            self.slow_key,
        ]);
        record[SPEEDS..SPEEDS + HOTKEYS].copy_from_slice(&self.hotkeys);
        record[SPEEDS + HOTKEYS..BACKGROUND].copy_from_slice(&self.shortcuts);
        record[BACKGROUND] = u8::from(self.background);
        record[REWIND] = u8::from(self.rewind);
        record[REWIND_KEY] = self.rewind_key;
        record
    }

    fn valid(self) -> bool {
        FAST_LIMITS.contains(&self.fast_limit)
            && SLOW_SPEEDS.contains(&self.slow_speed)
            && Self::controls().all(|control| control.accepts(self.key(control)))
            && Self::controls().enumerate().all(|(index, control)| {
                Self::controls()
                    .skip(index + 1)
                    .all(|other| self.key(other) != self.key(control))
            })
            && self.shortcuts.iter().enumerate().all(|(index, &source)| {
                source == Shortcut::UNASSIGNED
                    || (Shortcut::accepts(source) && !self.shortcuts[index + 1..].contains(&source))
            })
    }
}

fn next<T: Copy + PartialEq>(choices: &[T], current: T) -> T {
    let index = choices.iter().position(|&choice| choice == current);
    choices[index.map_or(0, |index| (index + 1) % choices.len())]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bindings::TestProfile;
    use std::fs;

    #[test]
    fn choices_cycle_and_round_trip_and_stale_updates_are_refused() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("speed.bin");
        let defaults = Settings::load(profile).unwrap();
        assert_eq!(defaults, Settings::default());
        assert_eq!((defaults.fast_limit, defaults.slow_speed), (0, 50));
        assert!(!path.exists());

        let limits: Vec<u16> = std::iter::successors(Some(defaults), |s| Some(s.next_fast_limit()))
            .skip(1)
            .take(FAST_LIMITS.len())
            .map(|s| s.fast_limit)
            .collect();
        assert_eq!(limits, [150, 200, 300, 400, 500, 0]);
        assert_eq!(defaults.next_slow_speed().slow_speed, 75);
        assert_eq!(defaults.next_slow_speed().next_slow_speed().slow_speed, 25);

        let changed = defaults
            .next_fast_limit()
            .next_fast_limit()
            .next_slow_speed();
        changed.save(profile, defaults).unwrap();
        assert_eq!(
            fs::read(&path).unwrap(),
            b"P64SPD\x0b\xc8\x00\x4b\x00\x09\xf8\xf2\xf1\xf9\xfa\xfb\xf7\xf3\xf4\xf5\xf6\x10\x02\x09\x08\x0f\x0e\x01\x06\x04\xff\x00\x00\x60"
                .to_vec()
        );
        assert_eq!(Settings::load(profile).unwrap(), changed);

        let stale = defaults.next_slow_speed();
        assert!(matches!(
            stale.save(profile, defaults),
            Err(WriteStateError::BeforeReplacement(error))
                if error.kind() == io::ErrorKind::AlreadyExists
        ));
        assert_eq!(Settings::load(profile).unwrap(), changed);
    }

    #[test]
    fn settings_reject_invalid_records_without_replacing_them() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("speed.bin");
        let defaults = Settings::default();
        defaults.save(profile, defaults).unwrap();
        let bytes = fs::read(&path).unwrap();

        let mut limit = bytes.clone();
        limit[7] = 1;
        let mut slow = bytes.clone();
        slow[9] = 100;
        let mut audio = bytes.clone();
        audio[10] = 2;
        let mut game_key = bytes.clone();
        game_key[11] = b'A';
        let mut shared = bytes.clone();
        shared[12] = key::F9;
        let mut same = bytes.clone();
        same[12] = same[11];
        let mut hotkey_tab = bytes.clone();
        hotkey_tab[13] = key::TAB;
        let mut hotkeys_same = bytes.clone();
        hotkeys_same[17] = hotkeys_same[13];
        let mut stick = bytes.clone();
        stick[23] = 10;
        let mut shortcuts_same = bytes.clone();
        shortcuts_same[29] = shortcuts_same[23];
        let mut version = bytes.clone();
        version[6] = 12;
        let mut background = bytes.clone();
        background[33] = 2;
        let mut rewind = bytes.clone();
        rewind[34] = 2;
        let mut rewind_key = bytes.clone();
        rewind_key[35] = key::F9;
        let mut trailing = bytes.clone();
        trailing.push(0);
        for invalid in [
            limit,
            slow,
            audio,
            game_key,
            shared,
            same,
            background,
            rewind,
            rewind_key,
            hotkey_tab,
            hotkeys_same,
            stick,
            shortcuts_same,
            b"P64SPD\x01\x96\x00\x32\x00".to_vec(),
            version,
            trailing,
            bytes[..bytes.len() - 1].to_vec(),
        ] {
            fs::write(&path, &invalid).unwrap();
            assert!(Settings::load(profile).is_err());
            assert!(defaults.save(profile, defaults).is_err());
            assert_eq!(fs::read(&path).unwrap(), invalid);
        }
    }

    #[test]
    fn version_1_records_load_with_default_sound_and_keys() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("speed.bin");
        fs::create_dir_all(profile).unwrap();
        fs::write(&path, b"P64SPD\x01\x96\x00\x19").unwrap();
        let loaded = Settings::load(profile).unwrap();
        assert_eq!(
            loaded,
            Settings {
                fast_limit: 150,
                slow_speed: 25,
                ..Settings::default()
            }
        );
        // The next save writes the current version.
        let next = loaded.toggle_fast_audio();
        next.save(profile, loaded).unwrap();
        assert_eq!(
            fs::read(&path).unwrap(),
            b"P64SPD\x0b\x96\x00\x19\x01\x09\xf8\xf2\xf1\xf9\xfa\xfb\xf7\xf3\xf4\xf5\xf6\x10\x02\x09\x08\x0f\x0e\x01\x06\x04\xff\x00\x00\x60"
                .to_vec()
        );
        // Version 3 records load with the default gamepad shortcuts.
        let hotkeys = Settings::default()
            .bind(Control::Hotkey(Hotkey::QuickSave), 0xF3)
            .unwrap();
        fs::write(
            &path,
            b"P64SPD\x03\x96\x00\x19\x01\x09\xf8\xf3\xf1\xf9\xfa\xfb",
        )
        .unwrap();
        assert_eq!(
            Settings::load(profile).unwrap(),
            Settings {
                fast_limit: 150,
                slow_speed: 25,
                fast_audio: true,
                ..hotkeys
            }
        );
        // Version 4 records keep every key and source they have. The
        // GameShark button moves off those that are taken.
        for (record, hotkey, source) in [
            (
                b"\x09\xf8\xf2\xf1\xf9\xfa\xfb\x10\x02\x09\x08\x0f",
                0xF7,
                14,
            ),
            (b"\x09\xf7\xf2\xf1\xf9\xfa\xfb\x10\x02\x09\x08\x0e", 0xF3, 0),
            (b"\xf7\xf3\xf2\xf1\xf9\xf4\xfb\x0e\x00\x09\x08\x01", 0xF5, 2),
        ] {
            let file = [b"P64SPD\x04\x96\x00\x19\x01", &record[..]].concat();
            fs::write(&path, &file).unwrap();
            let loaded = Settings::load(profile).unwrap();
            assert_eq!([loaded.fast_key, loaded.slow_key], record[..2]);
            assert_eq!(loaded.hotkeys[..5], record[2..7]);
            assert_eq!(loaded.shortcuts[..5], record[7..]);
            assert_eq!(loaded.rewind_key, b'`');
            assert_eq!((loaded.hotkeys[5], loaded.shortcuts[5]), (hotkey, source));
        }
        // Version 5 records lack only the next state slot, which moves the
        // same way, and never moves the GameShark button.
        for (record, hotkey, source) in [
            (
                b"\x09\xf8\xf2\xf1\xf9\xfa\xfb\xf7\x10\x02\x09\x08\x0f\x0e",
                0xF3,
                1,
            ),
            (
                b"\x09\xf8\xf2\xf1\xf9\xfa\xfb\xf3\x10\x02\x09\x08\x0f\x01",
                0xF4,
                0,
            ),
            (
                b"\xf3\xf4\xf2\xf1\xf9\xfa\xfb\xf5\x00\x01\x02\x03\x04\x05",
                0xF6,
                6,
            ),
        ] {
            let file = [b"P64SPD\x05\x96\x00\x19\x01", &record[..]].concat();
            fs::write(&path, &file).unwrap();
            let loaded = Settings::load(profile).unwrap();
            assert_eq!([loaded.fast_key, loaded.slow_key], record[..2]);
            assert_eq!(loaded.hotkeys[..6], record[2..8]);
            assert_eq!(loaded.shortcuts[..6], record[8..]);
            assert_eq!((loaded.hotkeys[6], loaded.shortcuts[6]), (hotkey, source));
        }
        // Version 6 records lack only the volume keys. One moves only if its
        // default is taken. In the last record the other controls leave
        // exactly three function keys.
        for (record, volume) in [
            (b"\xf4\xf8\xf2\xf1\xf9\xfa\xfb\xf7\xf3", [0xFC, 0xF5, 0xF6]),
            (b"\x09\xf8\xf2\xf1\xf9\xfa\xfb\xf7\xf3", [0xF4, 0xF5, 0xF6]),
            (b"\x09\xf8\xf4\xf1\xf9\xfa\xfb\xf7\xf6", [0xF2, 0xF5, 0xF3]),
            (b"\xf4\xf5\xf6\xf1\xf2\xf3\xf8\xf9\xfa", [0xF7, 0xFB, 0xFC]),
        ] {
            let pads = &Shortcut::DEFAULTS[..7];
            let file = [b"P64SPD\x06\x96\x00\x19\x01", &record[..], pads].concat();
            fs::write(&path, &file).unwrap();
            let loaded = Settings::load(profile).unwrap();
            assert_eq!([loaded.fast_key, loaded.slow_key], record[..2]);
            assert_eq!(loaded.hotkeys[..7], record[2..]);
            assert_eq!(loaded.hotkeys[7..], volume);
            assert_eq!(loaded.shortcuts, Shortcut::DEFAULTS);
        }
        // Version 7 records lack only the choice for other windows, which
        // the next save keeps.
        let keys = b"\x09\xf8\xf2\xf1\xf9\xfa\xfb\xf7\xf3\xf4\xf5\xf6\x10\x02\x09\x08\x0f\x0e\x01";
        let file = [&b"P64SPD\x07\x96\x00\x19\x01"[..], keys].concat();
        fs::write(&path, &file).unwrap();
        let loaded = Settings::load(profile).unwrap();
        assert!(!loaded.background);
        let next = loaded.toggle_background();
        next.save(profile, loaded).unwrap();
        let stored = [
            &b"P64SPD\x0b\x96\x00\x19\x01"[..],
            keys,
            b"\x06\x04\xff\x01\x00\x60",
        ]
        .concat();
        assert_eq!(fs::read(&path).unwrap(), stored);
        assert_eq!(Settings::load(profile).unwrap(), next);
        assert!(next.default_keys().background);
        // Version 8 records lack only the rewind controls. They take their
        // defaults, or a key and a source that nothing uses.
        for (keys, pads, key, source) in [
            (b"\x09\xf8", b"\x10\x02\x09\x08\x0f\x0e\x01", b'`', 6),
            (b"`\xf8", b"\x10\x02\x09\x08\x0f\x0e\x06", key::TAB, 0),
            (b"`\x09", b"\x00\x01\x02\x03\x04\x05\x06", key::F8, 7),
        ] {
            let hotkeys = &Hotkey::DEFAULTS;
            let file = [
                &b"P64SPD\x08\x96\x00\x19\x01"[..],
                keys,
                hotkeys,
                pads,
                b"\x01",
            ];
            fs::write(&path, file.concat()).unwrap();
            let loaded = Settings::load(profile).unwrap();
            assert_eq!([loaded.fast_key, loaded.slow_key], *keys);
            assert_eq!(loaded.hotkeys, *hotkeys);
            assert_eq!(loaded.shortcuts[..7], pads[..]);
            assert_eq!((loaded.rewind_key, loaded.shortcuts[7]), (key, source));
            assert!(loaded.background && !loaded.rewind);
            let next = loaded.toggle_rewind();
            next.save(profile, loaded).unwrap();
            assert_eq!(Settings::load(profile).unwrap(), next);
            assert!(next.rewind && next.default_keys().rewind);
        }
        // Version 9 records lack only the previous game, which takes a
        // button that nothing uses.
        for (pads, source) in [
            (b"\x10\x02\x09\x08\x0f\x0e\x01\x06", 4),
            (b"\x10\x04\x09\x08\x0f\x0e\x01\x06", 0),
            (b"\x00\x01\x02\x03\x04\x05\x06\x07", 8),
        ] {
            let file = [
                &b"P64SPD\x09\x96\x00\x19\x01\x09\xf8"[..],
                &Hotkey::DEFAULTS,
                pads,
                b"\x01\x01\x60",
            ];
            fs::write(&path, file.concat()).unwrap();
            let loaded = Settings::load(profile).unwrap();
            assert_eq!(loaded.shortcuts[..8], pads[..]);
            assert_eq!(loaded.shortcuts[8], source);
            assert!(loaded.background && loaded.rewind);
            assert_eq!(loaded.rewind_key, key::BACKQUOTE);
        }
        // Version 10 keeps even a fully customized set and its trailing flags.
        let mut old = b"P64SPD\x0a\x96\x00\x19\x01\x09\xf8\xf2\xf1\xf9\xfa\xfb\xf7\xf3\xf4\xf5\xf6\x00\x01\x02\x03\x04\x05\x06\x07\x08\x01\x01\x60".to_vec();
        fs::write(&path, &old).unwrap();
        let loaded = Settings::load(profile).unwrap();
        assert_eq!(loaded.shortcuts, [0, 1, 2, 3, 4, 5, 6, 7, 8, 255]);
        assert!(loaded.background && loaded.rewind);
        assert_eq!(loaded.rewind_key, key::BACKQUOTE);
        let bound = loaded.bind_shortcut(Shortcut::FrameAdvance, 0).unwrap();
        assert_eq!(bound.shortcuts, [255, 1, 2, 3, 4, 5, 6, 7, 8, 0]);
        bound.save(profile, loaded).unwrap();
        assert_eq!(Settings::load(profile).unwrap(), bound);
        let cleared = bound
            .bind_shortcut(Shortcut::FrameAdvance, Shortcut::UNASSIGNED)
            .unwrap();
        assert_eq!(cleared.shortcuts, [255, 1, 2, 3, 4, 5, 6, 7, 8, 255]);
        cleared.save(profile, bound).unwrap();
        assert_eq!(Settings::load(profile).unwrap(), cleared);
        old[23] = 255;
        fs::write(&path, old).unwrap();
        assert!(Settings::load(profile).is_err());
        // One with equal keys, or as long as another version, stays invalid.
        for record in [
            &b"P64SPD\x04\x96\x00\x19\x01\x09\xf8\xf2\xf2\xf9\xfa\xfb\x10\x02\x09\x08\x0f"[..],
            b"P64SPD\x04\x96\x00\x19\x01\x09\xf8\xf2\xf1\xf9\xfa\xfb\xf7\x10\x02\x09\x08\x0f\x0e",
        ] {
            fs::write(&path, record).unwrap();
            assert!(Settings::load(profile).is_err());
        }
        // Version 2 records load with the default hotkeys, except one that
        // a speed key has.
        fs::write(&path, b"P64SPD\x02\x96\x00\x19\x01\x60\xf3").unwrap();
        let loaded = Settings::load(profile).unwrap();
        assert_eq!((loaded.fast_key, loaded.slow_key), (b'`', 0xF3));
        assert_eq!(loaded.hotkeys[..6], Hotkey::DEFAULTS[..6]);
        assert_eq!(loaded.hotkeys[6], 0xF4);
        // The GameShark button leaves F7 to a speed key, whichever key F1
        // gave way to.
        fs::write(&path, b"P64SPD\x02\x96\x00\x19\x01\xf1\xf7").unwrap();
        let loaded = Settings::load(profile).unwrap();
        assert_eq!((loaded.fast_key, loaded.slow_key), (key::TAB, key::F7));
        assert_eq!(loaded.hotkeys[5], 0xF3);
        // A version 2 record that bound F9 or F11 was invalid then and stays so.
        fs::write(&path, b"P64SPD\x02\x96\x00\x19\x01\xf9\xf3").unwrap();
        assert!(Settings::load(profile).is_err());
    }

    #[test]
    fn records_with_keys_now_reserved_load_with_default_keys() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join("speed.bin");
        fs::create_dir_all(profile).unwrap();
        let kept = Settings {
            fast_limit: 300,
            slow_speed: 75,
            fast_audio: true,
            ..Settings::default()
        };
        for ((fast, slow), expected) in [
            ((key::F2, b'`'), (key::TAB, b'`')),
            ((key::F1, key::TAB), (key::F8, key::TAB)),
            ((b'`', key::F10), (b'`', key::F8)),
            ((key::F8, key::F1), (key::F8, key::TAB)),
            ((key::F1, key::F2), (key::TAB, key::F8)),
        ] {
            let mut record = b"P64SPD\x02\x2c\x01\x4b\x01".to_vec();
            record.extend([fast, slow]);
            fs::write(&path, &record).unwrap();
            let loaded = Settings::load(profile).unwrap();
            assert_eq!(
                loaded,
                Settings {
                    fast_key: expected.0,
                    slow_key: expected.1,
                    // It moves off a speed key.
                    rewind_key: loaded.rewind_key,
                    ..kept
                }
            );
            // The next save writes the replacement keys.
            loaded.save(profile, loaded).unwrap();
            assert_eq!(fs::read(&path).unwrap()[11..13], [expected.0, expected.1]);
        }
        // Version 3 records keep speed keys on F1, F2 or F10, because the
        // hotkeys moved out of their way.
        let mut moved = Settings::default();
        for (control, key) in [
            (Control::Hotkey(Hotkey::QuickSave), key::F12),
            (Control::Hotkey(Hotkey::QuickLoad), key::F2),
            (Control::FastForward, key::F1),
            (Control::SlowMotion, key::F10),
        ] {
            moved = moved.bind(control, key).unwrap();
        }
        assert_eq!((moved.fast_key, moved.slow_key), (key::F1, key::F10));
        moved
            .save(profile, Settings::load(profile).unwrap())
            .unwrap();
        let written = fs::read(&path).unwrap();
        assert_eq!(Settings::load(profile).unwrap(), moved);
        assert_eq!(fs::read(&path).unwrap(), written);
    }

    #[test]
    fn keys_swap_between_controls_that_can_use_them() {
        use Control::{FastForward, Hotkey as H, SlowMotion};
        let defaults = Settings::default();
        let swapped = defaults.bind(FastForward, key::F8).unwrap();
        assert_eq!((swapped.fast_key, swapped.slow_key), (key::F8, key::TAB));
        let moved = defaults.bind(SlowMotion, b'`').unwrap();
        assert_eq!((moved.fast_key, moved.slow_key), (key::TAB, b'`'));
        assert_eq!(moved.rewind_key, key::F8);
        // Hotkeys swap with each other and with a speed key on an F key.
        let save = H(Hotkey::QuickSave);
        let hotkeys = defaults.bind(save, key::F1).unwrap();
        assert_eq!(hotkeys.hotkeys[..2], [key::F1, key::F2]);
        let taken = defaults.bind(save, key::F8).unwrap();
        assert_eq!((taken.key(save), taken.slow_key), (key::F8, key::F2));
        let speed = defaults.bind(SlowMotion, key::F11).unwrap();
        assert_eq!(
            (speed.slow_key, speed.key(H(Hotkey::Fullscreen))),
            (key::F11, key::F8)
        );
        // A hotkey can't take Tab, so neither can Tab move to one.
        assert_eq!(defaults.bind(save, key::TAB), None);
        assert_eq!(defaults.bind(FastForward, key::F2), None);
        for control in Settings::controls() {
            for refused in [b'A', b'5', b' ', b'\r', b'<', 0x1b, 0xFD, 0xF0] {
                assert_eq!(defaults.bind(control, refused), None, "{refused:#x}");
            }
        }
        for punctuation in key::PUNCTUATION {
            assert_eq!(defaults.bind(save, *punctuation), None);
        }
        let changed = hotkeys.bind(FastForward, b'`').unwrap();
        assert_eq!((changed.fast_key, changed.rewind_key), (b'`', key::TAB));
        // Gamepad shortcuts swap among themselves and keep off the right
        // stick. Resetting the keys leaves them alone.
        let shortcuts = defaults.bind_shortcut(Shortcut::QuickSave, 15).unwrap();
        assert_eq!(shortcuts.shortcuts, [16, 2, 15, 8, 9, 14, 1, 6, 4, 255]);
        let face = shortcuts.bind_shortcut(Shortcut::FastForward, 0).unwrap();
        assert_eq!(face.shortcuts, [0, 2, 15, 8, 9, 14, 1, 6, 4, 255]);
        assert_eq!(face.bind_shortcut(Shortcut::FastForward, 0), Some(face));
        for refused in [10, 11, 12, 13, 17, 0xFF] {
            assert_eq!(defaults.bind_shortcut(Shortcut::Screenshot, refused), None);
        }
        assert_eq!(face.default_keys().shortcuts, face.shortcuts);
        assert!(changed.toggle_fast_audio().default_keys().fast_audio);
        assert_eq!(changed.default_keys(), defaults);
    }
}
