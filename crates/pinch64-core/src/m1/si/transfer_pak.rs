// SPDX-License-Identifier: GPL-3.0-or-later

//! The Transfer Pak (NUS-019): a Pak-slot bridge to a Game Boy cartridge.
//!
//! Its registers sit in the controller's 32-byte Pak blocks. libdragon's
//! `tpak.c` and `tpak.h` (trunk, 2026) name them: power at 0x8000 (0x84 on,
//! 0xFE off), bank at 0xA000, status and access mode at 0xB000, and a
//! 16 KiB window into the cartridge at 0xC000–0xFFFF. The status bits are
//! libdragon's `TPAK_STATUS_*`: bit 0 access mode, bit 2 and 3 the reset
//! state, bit 6 no cartridge, bit 7 power.
//!
//! The finer behavior has no hardware capture here and follows ares
//! (`n64/controller/gamepad/transfer-pak.cpp`, 2026):
//!
//! - Address bit 15 is not decoded, so 0x0000–0x7FFF repeat 0x8000–0xFFFF,
//!   and 0x8000–0x9FFF all reach the power register.
//! - While unpowered every read returns 0 and only the power register
//!   takes writes. Powering on selects bank 3, leaves access mode off and
//!   clears the reset state.
//! - A bank above 3 selects bank 0.
//! - Turning access mode on resets the cartridge and sets reset state 3.
//!   Each status read then steps it: 3 → 2 while access mode is on, and
//!   2 → 1 → 0 once it is off.
//! - Cartridge reads return 0 and writes do nothing while access mode is off.
//!
//! Mupen64Plus (`device/controllers/paks/transferpak.c`, 2026) agrees that
//! powering on selects bank 3 and clears access mode and the reset state,
//! that an unpowered Pak ignores bank writes and reads 0 at 0x8000, that a
//! bank above 3 selects 0 and that a status read steps reset state 3 to 2.
//! It differs elsewhere: it decodes address bit 15, has no bank-register
//! read, reads the reset state at 0xB000 while unpowered, leaves the buffer
//! unchanged for unpowered cartridge reads, gates cartridge access on power
//! alone, never turns access mode off or resets the cartridge on entry,
//! never sets status bit 6, and sets bit 0 only with a cartridge. Powering
//! the Pak down when its controller is plugged in or out follows
//! Mupen64Plus's `plug_transferpak`; ares keeps its state then. Mupen64Plus
//! also powers the cartridge on there, which resets its mapper (invisible:
//! entering access mode resets it anyway) and zeroes an MBC3 clock, which
//! Pinch64 keeps counting.
//!
//! Pinch64 makes two choices of its own. A register write applies its last
//! byte, as Mupen64Plus does. A status read steps the reset state once per
//! read packet and fills every byte with the same status, where ares steps
//! it once per byte; libdragon reads only the first status byte. Cartridge
//! blocks read and write their 32 bytes in address order.

use super::game_boy::GameBoyCartridge;
use crate::GuestTime;

const POWER_ON: u8 = 0x84;
const POWER_OFF: u8 = 0xfe;
const BANK_BYTES: u16 = 0x4000;

#[derive(Clone, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct TransferPak {
    #[serde(with = "super::game_boy::persisted")]
    cartridge: Option<GameBoyCartridge>,
    powered: bool,
    access: bool,
    bank: u8,
    reset_state: u8,
}

impl TransferPak {
    /// An unpowered Transfer Pak inserted at guest `time`. An inserted
    /// cartridge's mapper starts from its power-on registers; its RAM keeps
    /// its contents and its timer counts on from `time`.
    pub(super) fn new(mut cartridge: Option<GameBoyCartridge>, time: GuestTime) -> Self {
        if let Some(cartridge) = &mut cartridge {
            cartridge.insert(time);
        }
        Self {
            cartridge,
            ..Self::default()
        }
    }

    pub(super) fn cartridge(&self) -> Option<&GameBoyCartridge> {
        self.cartridge.as_ref()
    }

    /// Supply decoded state's Game Boy ROM from `live`, the restoring
    /// machine's Pak (see [`GameBoyCartridge::adopt_rom`]).
    pub(super) fn adopt_rom(&mut self, live: Option<&Self>) -> bool {
        match (&mut self.cartridge, live.and_then(Self::cartridge)) {
            (None, _) => true,
            (Some(saved), Some(live)) => saved.adopt_rom(live),
            (Some(_), None) => false,
        }
    }

    /// The controller lost or gained power, and with it the Pak.
    pub(super) fn power_cycle(&mut self) {
        let cartridge = self.cartridge.take();
        *self = Self {
            cartridge,
            ..Self::default()
        };
    }

    fn status(&mut self) -> u8 {
        let status = u8::from(self.access)
            | self.reset_state << 2
            | u8::from(self.cartridge.is_none()) << 6
            | u8::from(self.powered) << 7;
        self.reset_state = match (self.access, self.reset_state) {
            (true, 3) => 2,
            (false, 2) => 1,
            (false, 1) => 0,
            (_, state) => state,
        };
        status
    }

    fn cartridge_address(&self, offset: u16) -> u16 {
        u16::from(self.bank) * BANK_BYTES + (offset - 0x4000)
    }

    /// Answer a read of the 32-byte block at `address`.
    pub(super) fn read(&mut self, address: u16, data: &mut [u8]) {
        let offset = address & 0x7fff;
        if !self.powered || data.is_empty() {
            data.fill(0);
            return;
        }
        match offset {
            0x0000..0x2000 => data.fill(POWER_ON),
            0x2000..0x3000 => data.fill(self.bank),
            0x3000..0x4000 => data.fill(self.status()),
            _ => {
                let start = self.cartridge_address(offset);
                match self.cartridge.as_ref().filter(|_| self.access) {
                    Some(cartridge) => {
                        for (byte, address) in data.iter_mut().zip(addresses(start)) {
                            *byte = cartridge.read(address);
                        }
                    }
                    None => data.fill(0),
                }
            }
        }
    }

    /// Apply a write of the 32-byte block at `address`.
    pub(super) fn write(&mut self, address: u16, data: &[u8], time: GuestTime) {
        let offset = address & 0x7fff;
        let Some(&value) = data.last() else {
            return;
        };
        if offset < 0x2000 {
            let was_powered = self.powered;
            match value {
                POWER_ON => self.powered = true,
                POWER_OFF => self.powered = false,
                _ => {}
            }
            if self.powered && !was_powered {
                self.bank = 3;
                self.access = false;
                self.reset_state = 0;
            }
            return;
        }
        if !self.powered {
            return;
        }
        match offset {
            0x2000..0x3000 => self.bank = if value > 3 { 0 } else { value },
            0x3000..0x4000 => {
                let was_enabled = self.access;
                self.access = value & 1 != 0;
                if self.access && !was_enabled {
                    self.reset_state = 3;
                    if let Some(cartridge) = &mut self.cartridge {
                        cartridge.reset();
                    }
                }
            }
            _ => {
                let start = self.cartridge_address(offset);
                if let Some(cartridge) = self.cartridge.as_mut().filter(|_| self.access) {
                    for (&byte, address) in data.iter().zip(addresses(start)) {
                        cartridge.write(address, byte, time);
                    }
                }
            }
        }
    }

    pub(super) fn encode(&self, output: &mut Vec<u8>) {
        output.extend([
            u8::from(self.powered),
            u8::from(self.access),
            self.bank,
            self.reset_state,
            u8::from(self.cartridge.is_some()),
        ]);
        if let Some(cartridge) = &self.cartridge {
            cartridge.encode(output);
        }
    }
}

/// Successive cartridge addresses from `start`. Blocks are 32-byte aligned,
/// so a block that starts at 0xFFE0 ends at 0xFFFF; a `u16` range would
/// step past it after yielding its last address.
fn addresses(start: u16) -> impl Iterator<Item = u16> {
    (0..).map(move |index| start.wrapping_add(index))
}
