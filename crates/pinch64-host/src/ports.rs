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
