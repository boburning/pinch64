// SPDX-License-Identifier: GPL-3.0-or-later

//! Keeping which gamepad comes first.

use super::*;

impl DesktopIo {
    fn pad_kind(&self, port: usize) -> Option<Guid> {
        let id = self.gamepads.as_ref()?.pad(port)?.id().ok()?;
        Some(self.sdl.gamepad().ok()?.guid_for_id(id).raw().data)
    }

    fn pad_kinds(&self) -> [Option<Guid>; gamepad::PORTS] {
        std::array::from_fn(|port| self.pad_kind(port))
    }

    fn remember_primary(&mut self) {
        if self.missing & 1 == 0 {
            self.primary_kind = self.pad_kind(0);
        }
    }

    pub(super) fn remember_pad_order(&mut self) {
        self.ordered_revision = Some(self.gamepad_revision);
        self.remember_primary();
    }

    /// Use the saved order at startup and on Home, even if the last
    /// change happened during a game. True if controller 1 changed hands.
    pub(super) fn update_pad_order(&mut self, in_session: bool) -> bool {
        if self.ordered_revision == Some(self.gamepad_revision) {
            return false;
        }
        if in_session && self.ordered_revision.is_some() {
            self.remember_primary();
            return false;
        }
        let before = self.pad_kind(0);
        self.arrange_pads();
        self.remember_pad_order();
        before != self.primary_kind
    }

    /// Put the gamepads into the order that the player gave them.
    fn arrange_pads(&mut self) {
        // Once the gamepad that comes first is gone, the next one is
        // controller 1, as if it had been connected alone. The first one
        // gets its place back when it returns. One of the same kind wouldn't
        // give it back, so it stays where it is.
        let first = self.primary_kind;
        let now = self.pad_kinds();
        let placed = |kind: Option<Guid>| kind.is_some_and(|kind| self.pad_order.contains(kind));
        if placed(first)
            && now[0].is_none()
            && let Some(next) = (1..gamepad::PORTS).find(|&port| placed(now[port]))
            && now[next] != first
        {
            self.move_pad(next, 0, false);
        }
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
