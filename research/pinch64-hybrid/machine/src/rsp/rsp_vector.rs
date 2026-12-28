// SPDX-License-Identifier: GPL-3.0-or-later

impl VectorUnit {
    // The C context uses the same lane order and high/middle/low slices.
    pub(crate) fn interpreter_banks(
        &mut self,
    ) -> (&mut [Lanes; 32], &mut [Lanes; 3], &mut Divider) {
        (
            &mut self.registers,
            &mut self.accumulator,
            &mut self.divider,
        )
    }
}
