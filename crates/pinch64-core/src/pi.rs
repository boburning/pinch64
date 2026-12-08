// SPDX-License-Identifier: GPL-3.0-or-later

use crate::{CartridgeImage, GuestTime, PhysicalAddress};
use sha2::{Digest, Sha256};

const DOMAIN_FIELD_MASKS: [u8; 4] = [0xff, 0xff, 0xf, 0x3];
const BUFFER_BYTES: u32 = 128;
const RDRAM_ROW_BYTES: u32 = 0x800;

fn bytes_to_row_end(dram: u32) -> u32 {
    RDRAM_ROW_BYTES - (dram & (RDRAM_ROW_BYTES - 1))
}

fn next_buffer_capacity(dram: u32) -> u32 {
    if bytes_to_row_end(dram) < 8 {
        BUFFER_BYTES - (dram & 7)
    } else {
        BUFFER_BYTES
    }
}

#[derive(Clone, Copy)]
struct DmaBuffer {
    fetched: u32,
    published: u32,
}

impl DmaBuffer {
    fn plan(remaining: u32, dram: u32, capacity: u32, first: bool) -> Self {
        let misalignment = dram & 7;
        let requested = remaining
            .min(capacity - misalignment)
            .min(bytes_to_row_end(dram));
        let payload = requested.saturating_sub(misalignment);
        let published = if first && requested < BUFFER_BYTES - 1 - misalignment {
            payload
        } else {
            payload.next_multiple_of(2)
        };
        Self {
            fetched: requested.next_multiple_of(2),
            published,
        }
    }

    fn next_dram(self, dram: u32) -> u32 {
        (dram + self.published).next_multiple_of(8)
    }

    fn destination_end(self, dram: u32, length: u32) -> u32 {
        let capacity = next_buffer_capacity(dram);
        let mut cursor = self.next_dram(dram);
        let mut remaining = length.saturating_sub(self.fetched);
        // A shortened row can reduce the following buffer's capacity.
        // After those first two buffers, aligned full buffers and row
        // boundaries introduce no further gaps.
        if remaining != 0 && capacity < BUFFER_BYTES {
            let second = Self::plan(remaining, cursor, capacity, false);
            cursor = second.next_dram(cursor);
            remaining = remaining.saturating_sub(second.fetched);
        }
        cursor + remaining.next_multiple_of(2)
    }
}

#[derive(Clone, Copy)]
struct WriteDma {
    remaining: u32,
    buffer: DmaBuffer,
    start: GuestTime,
    half_ticks: u64,
}

impl WriteDma {
    fn schedule_buffer(&mut self, cart: u32, domain: &[u8; 8], first: bool) {
        let [lat, pwd, pgs, rls, ..] = *domain;
        let page_shift = u32::from(pgs) + 2;
        let page_start = cart.is_multiple_of(1 << page_shift);
        let end = cart + self.buffer.fetched - 2;
        let pages = (end >> page_shift) - (cart >> page_shift) + u32::from(first || page_start);
        // Two address strobes, domain latency, then one pulse/release pair
        // per halfword. RCP clocks are three half CPU ticks.
        let address_clocks = pages * (14 + u32::from(lat) + 1);
        let transfer_clocks = (u32::from(pwd) + u32::from(rls) + 2) * (self.buffer.fetched / 2);
        self.half_ticks += u64::from(address_clocks + transfer_clocks) * 3;
    }
}

/// Cartridge PI registers and pending ROM-to-RDRAM transfers.
#[derive(Clone, Copy)]
pub(crate) struct Pi {
    domains: [u8; 8],
    dram: u32,
    cart: u32,
    write_length: u8,
    interrupt: bool,
    error: bool,
    pending: Option<WriteDma>,
}

impl Default for Pi {
    fn default() -> Self {
        Self {
            domains: [0; 8],
            dram: 0,
            cart: 0,
            write_length: 0x7f,
            interrupt: false,
            error: false,
            pending: None,
        }
    }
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
            0x0c if self.pending.is_none() => Some(u32::from(self.write_length)),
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
                let buffer = DmaBuffer::plan(length, self.dram, BUFFER_BYTES, true);
                if self.dram as usize >= ram_bytes
                    || buffer.destination_end(self.dram, length) as usize > ram_bytes
                    || cartridge
                        .read_bytes(
                            PhysicalAddress(self.cart),
                            length.next_multiple_of(2) as usize,
                        )
                        .is_none()
                {
                    return false;
                }
                let mut transfer = WriteDma {
                    remaining: length,
                    buffer,
                    start: time,
                    half_ticks: 0,
                };
                transfer.schedule_buffer(self.cart, &self.domains, true);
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
        let length = transfer.buffer.published as usize;
        let bytes = cartridge
            .read_bytes(PhysicalAddress(self.cart), transfer.buffer.fetched as usize)
            .expect("validated PI DMA source");
        ram[start..start + length].copy_from_slice(&bytes[..length]);
        let capacity = next_buffer_capacity(self.dram);
        let misalignment = self.dram & 7;
        self.dram = transfer.buffer.next_dram(self.dram);
        self.cart += transfer.buffer.fetched;
        transfer.remaining = transfer.remaining.saturating_sub(transfer.buffer.fetched);
        if transfer.remaining == 0 {
            self.write_length = if transfer.buffer.fetched <= 8 {
                0x7f - misalignment as u8
            } else {
                0x7f
            };
            self.interrupt = true;
            self.pending = None;
        } else {
            transfer.buffer = DmaBuffer::plan(transfer.remaining, self.dram, capacity, false);
            transfer.schedule_buffer(self.cart, &self.domains, false);
            self.pending = Some(transfer);
        }
    }

    pub(crate) fn hash_state(&self, hash: &mut Sha256) {
        hash.update(self.domains);
        hash.update(self.dram.to_be_bytes());
        hash.update(self.cart.to_be_bytes());
        hash.update([
            self.write_length,
            u8::from(self.interrupt),
            u8::from(self.error),
        ]);
        match self.pending {
            Some(transfer) => {
                hash.update([1]);
                hash.update(transfer.remaining.to_be_bytes());
                hash.update(transfer.buffer.fetched.to_be_bytes());
                hash.update(transfer.buffer.published.to_be_bytes());
                hash.update(transfer.start.retired().to_be_bytes());
                hash.update(transfer.half_ticks.to_be_bytes());
            }
            None => hash.update([0]),
        }
    }
}
