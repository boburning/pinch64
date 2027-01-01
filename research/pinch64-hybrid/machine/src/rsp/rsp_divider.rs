// SPDX-License-Identifier: GPL-3.0-or-later

impl Divider {
    pub(crate) fn interpreter_latches(&self) -> (Option<u16>, u16) {
        (self.pending_high(), self.output_high())
    }

    pub(crate) fn set_interpreter_latches(&mut self, pending_high: Option<u16>, output_high: u16) {
        let pending = pending_high.map_or(0, |high| PENDING | u32::from(high));
        self.latches = [pending, output_high.into()];
    }
}
