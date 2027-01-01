// SPDX-License-Identifier: GPL-3.0-or-later

/// Guest device policy for one standard controller port, independent of
/// its assigned input source and accessory.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(u32)]
pub enum PortPresence {
    #[default]
    Auto,
    Connected,
    Empty,
}

impl PortPresence {
    /// The adapter supplies a title choice only for the exact normalized
    /// cartridge. An explicit Auto at either layer supersedes lower choices.
    pub fn resolve(session: Option<Self>, title: Option<Self>, profile: Self) -> Self {
        session.or(title).unwrap_or(profile)
    }

    /// A source may be a keyboard, a pad or a reserved seat during reconnect.
    pub fn present(self, has_source: bool) -> bool {
        match self {
            Self::Auto => has_source,
            Self::Connected => true,
            Self::Empty => false,
        }
    }
}

/// Hardware used by Auto, including previously recorded layouts.
/// A mouse or voice unit replaces the pad, while the empty Transfer Pak
/// leaves its controller connected.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SpecialDevice {
    RequiredVoice,
    OptionalMouse,
    EmptyTransfer,
}

const IMAGES: [(&str, [u8; 32]); 4] = include!(concat!(env!("OUT_DIR"), "/special.rs"));

impl crate::AutoPak {
    /// Match only a complete normalized cartridge. The caller reserves ports
    /// already owned by settings, input, media or a recording.
    pub fn special_device(
        game: crate::AutoPakGame,
        available: [bool; 4],
    ) -> Option<(usize, SpecialDevice)> {
        Self::recorded_device(game, available)
            .filter(|&(_, device)| device != SpecialDevice::EmptyTransfer)
    }

    /// A recorded Auto start can still use the previously selected empty
    /// Transfer Pak. It has no cartridge to offer on a fresh launch.
    pub fn recorded_device(
        game: crate::AutoPakGame,
        available: [bool; 4],
    ) -> Option<(usize, SpecialDevice)> {
        use SpecialDevice::*;
        let (id, _) = IMAGES
            .into_iter()
            .find(|&(_, digest)| digest == game.sha256)?;
        let (port, device) = match id {
            "0283" => (3, RequiredVoice),
            "0165" => (1, OptionalMouse),
            "0576" => (0, EmptyTransfer),
            // An empty Pak can trigger a connector warning in game 4.
            "0583" => return None,
            _ => unreachable!(),
        };
        // A device in ports 2–4 comes before the Rumble Pak there. In port 1
        // the Pak the game needs or uses comes first.
        let free = port != 0 || Self::at_launch(game)[0] == Self::Empty;
        (available[port] && free).then_some((port, device))
    }
}

#[test]
fn specials_never_move_to_another_port_or_follow_modified_bytes() {
    use SpecialDevice::*;
    for ((id, image), expected) in IMAGES.into_iter().zip([
        Some((3, RequiredVoice)),
        Some((1, OptionalMouse)),
        Some((0, EmptyTransfer)),
        None,
    ]) {
        let resolve = |sha256, free| {
            crate::AutoPak::recorded_device(
                crate::AutoPakGame {
                    sha256,
                    has_save: true,
                    uses_rumble: false,
                    pak_extras: false,
                },
                free,
            )
        };
        // A game can use a Rumble Pak in the other ports as well.
        let rumbles = crate::AutoPakGame {
            sha256: image,
            has_save: true,
            uses_rumble: true,
            pak_extras: false,
        };
        assert_eq!(
            crate::AutoPak::recorded_device(rumbles, [true; 4]),
            expected.filter(|&(port, _)| port != 0)
        );
        let fresh = crate::AutoPak::special_device(
            crate::AutoPakGame {
                sha256: image,
                has_save: true,
                uses_rumble: false,
                pak_extras: false,
            },
            [true; 4],
        );
        assert_eq!(
            fresh,
            match id {
                "0283" => Some((3, RequiredVoice)),
                "0165" => Some((1, OptionalMouse)),
                _ => None,
            }
        );
        let Some(expected) = expected else {
            assert_eq!(resolve(image, [true; 4]), None);
            continue;
        };
        if expected.0 == 0 {
            let needs_card = crate::AutoPakGame {
                sha256: image,
                ..Default::default()
            };
            assert_eq!(crate::AutoPak::recorded_device(needs_card, [true; 4]), None);
        }
        let mut free = [true; 4];
        assert_eq!(resolve(image, free), Some(expected));
        free[expected.0] = false;
        assert_eq!(resolve(image, free), None);
        let mut changed = image;
        changed[31] ^= 1;
        assert_eq!(resolve(changed, [true; 4]), None);
    }
}

#[cfg(test)]
mod tests {
    use super::PortPresence::{self, *};

    #[test]
    fn explicit_auto_differs_from_inheriting_a_lower_choice() {
        let resolve = PortPresence::resolve;
        assert!(!resolve(None, None, Empty).present(true));
        assert!(resolve(None, Some(Auto), Empty).present(true));
        assert!(!resolve(Some(Auto), Some(Connected), Connected).present(false));
        assert!(resolve(Some(Connected), Some(Empty), Auto).present(false));
        assert!(!resolve(Some(Empty), Some(Auto), Connected).present(true));
    }
}
