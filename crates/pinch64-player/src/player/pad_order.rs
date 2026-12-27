// SPDX-License-Identifier: GPL-3.0-or-later

//! Keeping which gamepad comes first.

use super::*;
use pinch64_sdl::pad_order::Guid;

impl DesktopIo {
    fn pad_kinds(&self) -> [Option<Guid>; gamepad::PORTS] {
        std::array::from_fn(|port| {
            let id = self.gamepads.as_ref()?.pad(port)?.id().ok()?;
            Some(self.sdl.gamepad().ok()?.guid_for_id(id).raw().data)
        })
    }

    /// Put the gamepads into the order that the player gave them.
    pub(super) fn arrange_pads(&mut self) {
        // Each swap puts a pair right, so this is more than enough.
        for _ in 0..gamepad::PORTS * gamepad::PORTS {
            let Some((first, second)) = self.pad_order.misplaced(self.pad_kinds()) else {
                return;
            };
            if !self.move_pad(first, second, false) {
                return;
            }
        }
    }
}

impl Player {
    /// Use the order of gamepads that the profile keeps.
    pub(crate) fn set_pad_order(&mut self, next: Order) {
        if let Some(io) = &mut self.sdl {
            io.pad_order = next.clone();
        }
        self.pad_order = next;
    }

    /// Use the gamepads in the order they have now from here on, and save
    /// it. True if it has to be saved: wait for [`Observation::edit_result`]
    /// before another edit.
    pub fn keep_pad_order(&mut self, profile: &Path) -> bool {
        let Some(io) = &mut self.sdl else {
            return false;
        };
        io.pad_order = io.pad_order.with(io.pad_kinds());
        let change = crate::settings::Change::PadOrder {
            old: self.pad_order.clone(),
            next: io.pad_order.clone(),
        };
        io.pad_order != self.pad_order && self.queue_settings(profile, change)
    }
}
