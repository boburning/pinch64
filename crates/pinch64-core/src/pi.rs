// SPDX-License-Identifier: GPL-3.0-or-later

use crate::{CartridgeImage, GuestTime, PhysicalAddress};
use sha2::{Digest, Sha256};

const DOMAIN_FIELD_MASKS: [u8; 4] = [0xff, 0xff, 0xf, 0x3];
const BUFFER_BYTES: u32 = 128;
const RDRAM_ROW_BYTES: u32 = 0x800;

fn bytes_to_row_end(dram: u32) -> u32 {
    RDRAM_ROW_BYTES - (dram & (RDRAM_ROW_BYTES - 1))
}

#[derive(Clone, Copy)]
struct WriteDma {
    remaining: u32,
    block: u32,
    start: GuestTime,
    half_ticks: u64,
    mask_final_byte: bool,
}

impl WriteDma {
    fn schedule_block(&mut self, dram: u32, cart: u32, domain: &[u8; 8], first: bool) {
        self.block = self.remaining.min(BUFFER_BYTES).min(bytes_to_row_end(dram));

        let [lat, pwd, pgs, rls, ..] = *domain;
        let page_shift = u32::from(pgs) + 2;
        let page_start = cart.is_multiple_of(1 << page_shift);
        let end = cart + self.block - 2;
        let pages = (end >> page_shift) - (cart >> page_shift) + u32::from(first || page_start);
        // Two address strobes, domain latency, then one pulse/release pair
        // per halfword. RCP clocks are three half CPU ticks.
        let address_clocks = pages * (14 + u32::from(lat) + 1);
        let transfer_clocks = (u32::from(pwd) + u32::from(rls) + 2) * (self.block / 2);
        self.half_ticks += u64::from(address_clocks + transfer_clocks) * 3;
    }
}

/// Cartridge PI registers and pending ROM-to-RDRAM transfers.
#[derive(Clone, Copy, Default)]
pub(crate) struct Pi {
    domains: [u8; 8],
    dram: u32,
    cart: u32,
    interrupt: bool,
    error: bool,
    pending: Option<WriteDma>,
}

impl Pi {
    pub(crate) fn set_rom_timing(&mut self, word: u32) {
        let [latency, pulse, page_and_release, _] = word.to_le_bytes();
        for (index, value) in [latency, pulse, page_and_release, page_and_release >> 4]
            .into_iter()
            .enumerate()
        {
            self.write_domain_field(index, value);
        }
    }

    fn write_domain_field(&mut self, index: usize, value: u8) {
        self.domains[index] = value & DOMAIN_FIELD_MASKS[index % DOMAIN_FIELD_MASKS.len()];
    }

    pub(crate) fn interrupt_pending(&self) -> bool {
        self.interrupt
    }

    fn offset(physical: PhysicalAddress) -> Option<u32> {
        let address = physical.0;
        if !(0x0460_0000..=0x046f_ffff).contains(&address) || !address.is_multiple_of(4) {
            return None;
        }
        // N64brew Memory Map rev. 5763 mirrors the 64-byte register unit.
        Some(address & 0x3f)
    }

    pub(crate) fn read_word(&self, physical: PhysicalAddress) -> Option<u32> {
        match Self::offset(physical)? {
            0x00 if self.pending.is_none() => Some(self.dram),
            0x04 if self.pending.is_none() => Some(self.cart),
            0x0c if self.pending.is_none() => Some(0x7f),
            0x10 => Some(
                u32::from(self.pending.is_some())
                    | (u32::from(self.error) << 2)
                    | (u32::from(self.interrupt) << 3),
            ),
            offset @ 0x14..=0x30 => Some(u32::from(self.domains[((offset - 0x14) / 4) as usize])),
            _ => None,
        }
    }

    pub(crate) fn write_word(
        &mut self,
        physical: PhysicalAddress,
        word: u32,
        time: GuestTime,
        ram_bytes: usize,
        cartridge: &CartridgeImage,
    ) -> bool {
        let Some(offset @ (0x00 | 0x04 | 0x0c | 0x10 | 0x14..=0x30)) = Self::offset(physical)
        else {
            return false;
        };
        if self.pending.is_some() && offset != 0x10 {
            self.error = true;
            return true;
        }
        match offset {
            0x00 => self.dram = word & 0x00ff_fffe,
            0x04 => self.cart = word & !1,
            0x0c => {
                let length = (word & 0x00ff_ffff) + 1;
                let bus_bytes = length.next_multiple_of(2);
                let end = self.dram as usize + bus_bytes as usize;
                if !self.dram.is_multiple_of(8)
                    || end > ram_bytes
                    || cartridge
                        .read_bytes(PhysicalAddress(self.cart), bus_bytes as usize)
                        .is_none()
                {
                    return false;
                }
                let mut transfer = WriteDma {
                    remaining: bus_bytes,
                    block: 0,
                    start: time,
                    half_ticks: 0,
                    // A short first buffer masks the extra byte only if it
                    // contains the whole transfer. The PI still fetches the
                    // complete halfword and advances the cartridge cursor.
                    mask_final_byte: bus_bytes != length
                        && bus_bytes < BUFFER_BYTES
                        && bus_bytes <= bytes_to_row_end(self.dram),
                };
                transfer.schedule_block(self.dram, self.cart, &self.domains, true);
                self.pending = Some(transfer);
            }
            0x10 => {
                if word & 1 != 0 {
                    self.pending = None;
                    self.error = false;
                }
                if word & 2 != 0 {
                    self.interrupt = false;
                }
            }
            _ => {
                let index = ((offset - 0x14) / 4) as usize;
                self.write_domain_field(index, word as u8);
            }
        }
        true
    }

    pub(crate) fn advance(&mut self, time: GuestTime, ram: &mut [u8], cartridge: &CartridgeImage) {
        let Some(mut transfer) = self.pending else {
            return;
        };
        if time.retired() - transfer.start.retired() < transfer.half_ticks.div_ceil(2) {
            return;
        }

        let start = self.dram as usize;
        let length = transfer.block as usize;
        let bytes = cartridge
            .read_bytes(PhysicalAddress(self.cart), length)
            .expect("validated PI DMA source");
        let published = length - usize::from(transfer.mask_final_byte);
        ram[start..start + published].copy_from_slice(&bytes[..published]);
        self.dram += transfer.block;
        self.cart += transfer.block;
        transfer.remaining -= transfer.block;
        if transfer.remaining == 0 {
            self.dram = self.dram.next_multiple_of(8);
            self.interrupt = true;
            self.pending = None;
        } else {
            transfer.schedule_block(self.dram, self.cart, &self.domains, false);
            self.pending = Some(transfer);
        }
    }

    pub(crate) fn hash_state(&self, hash: &mut Sha256) {
        hash.update(self.domains);
        hash.update(self.dram.to_be_bytes());
        hash.update(self.cart.to_be_bytes());
        hash.update([u8::from(self.interrupt), u8::from(self.error)]);
        match self.pending {
            Some(transfer) => {
                hash.update([1]);
                hash.update(transfer.remaining.to_be_bytes());
                hash.update(transfer.block.to_be_bytes());
                hash.update(transfer.start.retired().to_be_bytes());
                hash.update(transfer.half_ticks.to_be_bytes());
                hash.update([u8::from(transfer.mask_final_byte)]);
            }
            None => hash.update([0]),
        }
    }
}
