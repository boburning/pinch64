// SPDX-License-Identifier: GPL-3.0-or-later

impl SpLocalMemory {
    // The C interpreter fetches from IMEM and writes only to DMEM.
    // External writes, including IMEM DMA, stay with the machine.
    pub(crate) fn interpreter_memory(&mut self) -> &mut [u8; 2 * BANK_BYTES] {
        &mut self.banks
    }
}
