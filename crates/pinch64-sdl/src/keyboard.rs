// SPDX-License-Identifier: GPL-3.0-or-later

use crate::bindings::{SettingsFile, assign, valid_row};
use pinch64_host::WriteStateError;
use std::io;
use std::path::Path;

const HEADER: [u8; 7] = *b"P64KEY\x01";
const KEY_COUNT: usize = 18;
const SETTINGS: SettingsFile = SettingsFile {
    name: "keyboard.bin",
    kind: "keyboard",
    header: HEADER,
};

/// Keyboard controls in bridge bit order. Arrows use `<`, `>`, `v` and `^`,
/// and both Enter keys use carriage return.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Bindings(pub [u8; KEY_COUNT]);

impl Default for Bindings {
    fn default() -> Self {
        Self::layout(Layout::Default)
    }
}

/// Complete keyboard layouts the player can choose before remapping keys.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Layout {
    /// The arrow keys drive the stick, with buttons on the letters.
    Default,
    /// Every control within reach of the left hand: the stick on W A S D,
    /// A on Space, the C buttons on T F G H, the D-pad on 1 to 4 and Start
    /// on R.
    LeftHand,
    /// Every control within reach of the right hand: the stick on I J K L,
    /// A on Space, the C buttons on Y G H B, the D-pad on 7 to 0 and Start
    /// on Enter.
    RightHand,
}

impl Bindings {
    pub const fn layout(layout: Layout) -> Self {
        Self(*match layout {
            Layout::Default => b"<>v^TGFHXCASZIKJL\r",
            Layout::LeftHand => b"ADSW1234 EZXQTGFHR",
            Layout::RightHand => b"JLKI7890 UNMOYBGH\r",
        })
    }

    pub fn load(profile: &Path) -> io::Result<Self> {
        let mut bindings = Self::default();
        SETTINGS.load(profile, &mut bindings.0)?;
        if !bindings.valid() {
            return Err(SETTINGS.invalid());
        }
        Ok(bindings)
    }

    pub fn bind(mut self, index: usize, key: u8) -> Option<Self> {
        if index >= KEY_COUNT || !supported(key) || !self.valid() {
            return None;
        }
        assign(&mut self.0, index, key);
        Some(self)
    }

    /// Replace the settings only if they still match the editor's prior map.
    /// A directory-sync error reports that replacement already took place.
    pub fn save(self, profile: &Path, previous: Self) -> Result<(), WriteStateError> {
        if !self.valid() {
            return Err(SETTINGS.invalid().into());
        }
        SETTINGS.save(profile, &self.0, || Ok(Self::load(profile)? == previous))
    }

    fn valid(self) -> bool {
        valid_row(&self.0, supported)
    }
}

fn supported(key: u8) -> bool {
    matches!(key, b'A'..=b'Z' | b'0'..=b'9' | b' ' | b'\r' | b'<' | b'>' | b'v' | b'^')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bindings::TestProfile;
    use std::fs;

    #[test]
    fn one_handed_layouts_bind_every_control_to_a_distinct_supported_key() {
        for layout in [Layout::Default, Layout::LeftHand, Layout::RightHand] {
            let bindings = Bindings::layout(layout);
            assert!(bindings.valid(), "{layout:?}");
            // Each layout stays editable key by key.
            assert!(bindings.bind(8, b'5').is_some(), "{layout:?}");
        }
        // The stick (left, right, down, up), A, B and Start of each hand.
        let left = Bindings::layout(Layout::LeftHand).0;
        assert_eq!([left[0], left[1], left[2], left[3]], *b"ADSW");
        assert_eq!([left[8], left[9], left[17]], *b" ER");
        let right = Bindings::layout(Layout::RightHand).0;
        assert_eq!([right[0], right[1], right[2], right[3]], *b"JLKI");
        assert_eq!([right[8], right[9], right[17]], *b" U\r");
    }

    #[test]
    fn bind_swaps_and_rejects_unrecognized_keys() {
        let defaults = Bindings::default();
        let swapped = defaults.bind(8, b'\r').unwrap();
        assert_eq!(swapped.0[8], b'\r');
        assert_eq!(swapped.0[17], b'X');
        assert_eq!(swapped.bind(8, b'5').unwrap().0[8], b'5');
        assert_eq!(swapped.bind(18, b'A'), None);
        assert_eq!(swapped.bind(8, b'\x1b'), None);
    }

    #[test]
    fn settings_reject_invalid_records_and_stale_updates() {
        let TestProfile(profile) = &TestProfile::new();
        let settings = profile.join("keyboard.bin");
        let defaults = Bindings::load(profile).unwrap();
        assert_eq!(defaults, Bindings::default());
        assert!(!settings.exists());

        let changed = defaults.bind(8, b'B').unwrap();
        changed.save(profile, defaults).unwrap();
        assert_eq!(Bindings::load(profile).unwrap(), changed);
        let stale = defaults.bind(8, b'Y').unwrap();
        assert!(
            matches!(stale.save(profile, defaults), Err(WriteStateError::BeforeReplacement(error))
            if error.kind() == io::ErrorKind::AlreadyExists)
        );
        assert_eq!(Bindings::load(profile).unwrap(), changed);

        let bytes = fs::read(&settings).unwrap();
        let mut future = bytes.clone();
        future[HEADER.len() - 1] = 2;
        let mut duplicate = bytes.clone();
        duplicate[HEADER.len()] = duplicate[HEADER.len() + 1];
        let mut oversized = bytes;
        oversized.push(0);
        for invalid in [future, duplicate, oversized] {
            fs::write(&settings, &invalid).unwrap();
            assert!(Bindings::load(profile).is_err());
            assert!(defaults.save(profile, defaults).is_err());
            assert_eq!(fs::read(&settings).unwrap(), invalid);
        }
    }

    #[cfg(unix)]
    #[test]
    fn settings_refuse_a_symlink_to_another_file() {
        let TestProfile(profile) = &TestProfile::new();
        let unrelated = profile.join("unrelated");
        let settings = profile.join("keyboard.bin");
        fs::write(&unrelated, b"keep").unwrap();
        std::os::unix::fs::symlink(&unrelated, &settings).unwrap();

        assert!(Bindings::load(profile).is_err());
        let defaults = Bindings::default();
        assert!(defaults.save(profile, defaults).is_err());
        assert!(fs::symlink_metadata(&settings).unwrap().is_symlink());
        assert_eq!(fs::read(unrelated).unwrap(), b"keep");
    }
}
