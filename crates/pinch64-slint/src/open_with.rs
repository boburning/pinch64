// SPDX-License-Identifier: GPL-3.0-or-later

//! List this player for N64 files in the desktop's file manager, only when
//! the player asks for it, and take it back.

#[cfg(target_os = "linux")]
mod linux;

#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
pub use linux::Registration;
#[cfg(windows)]
pub use windows::Registration;

/// Which copy of Pinch64 the file manager has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(not(any(target_os = "linux", windows)), allow(dead_code))]
pub enum Listed {
    #[default]
    Nowhere,
    /// This one, with this profile.
    This,
    /// Another one, or this one with another profile.
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
// No system gives all of these.
#[allow(dead_code)]
pub enum Done {
    /// A double-click opens the player.
    Opens,
    /// Another application stays the default.
    Offered,
    /// Nothing opens them yet. Windows leaves that to whoever uses it.
    Unchosen,
    Removed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
// No system gives all of these.
#[allow(dead_code)]
pub enum Failure {
    /// The desktop's own tools are not installed.
    Tools,
    /// The present default could not be made to stay, so the player was not
    /// added.
    Default,
    /// The desktop leaves the entry out, for example because somebody
    /// removed the player from this type before.
    Refused,
    /// Another window changed it since this one looked, so nothing was done.
    Changed,
    Storage,
}

/// Nothing to offer on this system yet.
#[cfg(not(any(target_os = "linux", windows)))]
pub enum Registration {}

#[cfg(not(any(target_os = "linux", windows)))]
impl Registration {
    pub fn new(_: &std::path::Path, _: bool) -> Option<Self> {
        None
    }

    pub fn listed(&self) -> Listed {
        match *self {}
    }

    pub fn folder(&self) -> &std::path::Path {
        match *self {}
    }

    pub fn change(&self, _: Listed) -> (Result<Done, Failure>, Listed) {
        match *self {}
    }
}
