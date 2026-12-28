// SPDX-License-Identifier: GPL-3.0-or-later

impl Divider {
    pub(crate) fn interpreter_latches(&mut self) -> (&mut Option<u16>, &mut u16) {
        (&mut self.pending_high, &mut self.output_high)
    }
}
