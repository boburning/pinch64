// SPDX-License-Identifier: GPL-3.0-or-later

//! Cold-boot overrides. Auto keeps the cartridge rules and old records.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct ConsoleChoices {
    pub save: SaveChip,
    pub tv: TvChoice,
}

// The order is part of the snapshot format and the strings are script tokens.
macro_rules! options {
    ($name:ident, $($variant:ident => $token:literal),+) => {
        #[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
        #[repr(u8)]
        pub enum $name {
            #[default]
            Auto,
            $($variant),+
        }

        impl $name {
            pub const ALL: &'static [Self] = &[Self::Auto, $(Self::$variant),+];

            pub fn as_str(self) -> &'static str {
                match self {
                    Self::Auto => "auto",
                    $(Self::$variant => $token),+
                }
            }
        }

        impl std::str::FromStr for $name {
            type Err = &'static str;
            fn from_str(value: &str) -> Result<Self, Self::Err> {
                Self::ALL.iter().copied().find(|item| item.as_str() == value)
                    .ok_or(concat!("unknown ",stringify!($name)))
            }
        }
    }
}

options!(SaveChip, Eeprom4k => "eeprom4k", Eeprom16k => "eeprom16k",
    Sram => "sram", BankedSram => "banked-sram", LinearSram => "linear-sram",
    FlashRam => "flashram", FlashMx => "flash-mx");
options!(TvChoice, Ntsc => "ntsc", Pal => "pal", Mpal => "mpal");
