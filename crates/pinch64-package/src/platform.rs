// SPDX-License-Identifier: GPL-3.0-or-later
//! The names shared by the producing host and the cross-platform release job.

use crate::{LINUX, WINDOWS};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Platform {
    Linux,
    Windows,
}

pub(crate) const PLAYER: &str = "pinch64-player-candidate/v1";
pub(crate) const CORE: &str = "pinch64-libretro-package/v1";
pub(crate) const SYMBOLS: &str = "pinch64-libretro-symbols/v1";

impl Platform {
    pub(crate) fn target(self) -> &'static str {
        match self {
            Self::Linux => LINUX,
            Self::Windows => WINDOWS,
        }
    }
    pub(crate) fn os(self) -> &'static str {
        match self {
            Self::Linux => "linux",
            Self::Windows => "windows",
        }
    }
    pub(crate) fn player_name(self, short: &str) -> String {
        let ext = match self {
            Self::Linux => "tar.gz",
            Self::Windows => "zip",
        };
        format!("pinch64-player-{short}-{}.{ext}", self.target())
    }
    pub(crate) fn core_base(self, short: &str) -> String {
        format!("pinch64_libretro-{short}-{}-x86_64", self.os())
    }
}

impl Platform {
    pub(crate) fn host() -> anyhow::Result<Self> {
        if cfg!(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_env = "gnu"
        )) {
            Ok(Self::Linux)
        } else if cfg!(all(windows, target_arch = "x86_64", target_env = "msvc")) {
            Ok(Self::Windows)
        } else {
            anyhow::bail!("use a native Linux GNU or Windows MSVC x64 host")
        }
    }

    pub(crate) fn core_file(self) -> &'static str {
        match self {
            Self::Linux => "pinch64_libretro.so",
            Self::Windows => "pinch64_libretro.dll",
        }
    }
    pub(crate) fn player_file(self) -> &'static str {
        match self {
            Self::Linux => "bin/pinch64",
            Self::Windows => "pinch64.exe",
        }
    }
}
