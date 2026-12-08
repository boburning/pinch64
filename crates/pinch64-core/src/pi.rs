// SPDX-License-Identifier: GPL-3.0-or-later

use crate::{
    CartridgeImage, GuestTime, PhysicalAddress, cartridge::SRAM_BYTES, machine::RDRAM_ROW_BYTES,
};
use sha2::{Digest, Sha256};
use std::ops::Range;

const DOMAIN_FIELD_MASKS: [u8; 4] = [0xff, 0xff, 0xf, 0x3];
const BUFFER_BYTES: u32 = 128;
const SRAM_BASE: u32 = 0x0800_0000;

fn sram_range(cart: u32, length: usize) -> Option<Range<usize>> {
    let start = usize::try_from(cart.checked_sub(SRAM_BASE)?).ok()?;
    let end = start.checked_add(length)?;
    (end <= SRAM_BYTES).then_some(start..end)
}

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

#[derive(Clone, Copy, Eq, PartialEq)]
#[repr(u8)]
enum DmaKind {
    RomToRdram = 0,
    SramToRdram = 1,
    RdramToSram = 2,
}

#[derive(Clone, Copy)]
struct Dma {
    kind: DmaKind,
    remaining: u32,
    buffer: DmaBuffer,
    start: GuestTime,
    half_ticks: u64,
}

impl Dma {
    fn schedule_buffer(&mut self, cart: u32, domain: &[u8; 8], first: bool) {
        let domain_start = if self.kind == DmaKind::RomToRdram {
            0
        } else {
            4
        };
        let [lat, pwd, pgs, rls]: [u8; 4] = domain[domain_start..domain_start + 4]
            .try_into()
            .expect("four PI timing registers per domain");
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

/// Cartridge PI registers and pending transfers.
#[derive(Clone, Copy)]
pub(crate) struct Pi {
    domains: [u8; 8],
    dram: u32,
    cart: u32,
    write_length: u8,
    interrupt: bool,
    error: bool,
    pending: Option<Dma>,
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
            0x08 if self.pending.is_none() => Some(0x7f),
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
        has_sram: bool,
    ) -> bool {
        let Some(offset @ (0x00 | 0x04 | 0x08 | 0x0c | 0x10 | 0x14..=0x30)) =
            Self::offset(physical)
        else {
            return false;
        };
        if offset == 0x08 && !has_sram {
            return false;
        }
        if self.pending.is_some() && offset != 0x10 {
            self.error = true;
            return true;
        }
        match offset {
            0x00 => self.dram = word & 0x00ff_fffe,
            0x04 => self.cart = word & !1,
            0x08 | 0x0c => {
                let length = (word & 0x00ff_ffff) + 1;
                let buffer = DmaBuffer::plan(length, self.dram, BUFFER_BYTES, true);
                let kind = if offset == 0x08 {
                    DmaKind::RdramToSram
                } else if has_sram && sram_range(self.cart, 2).is_some() {
                    DmaKind::SramToRdram
                } else {
                    DmaKind::RomToRdram
                };
                let valid_cartridge_range = if kind == DmaKind::RomToRdram {
                    cartridge
                        .read_bytes(
                            PhysicalAddress(self.cart),
                            length.next_multiple_of(2) as usize,
                        )
                        .is_some()
                } else {
                    self.dram.is_multiple_of(8)
                        && length.is_multiple_of(2)
                        && sram_range(self.cart, length as usize).is_some()
                };
                if self.dram as usize >= ram_bytes
                    || buffer.destination_end(self.dram, length) as usize > ram_bytes
                    || !valid_cartridge_range
                {
                    return false;
                }
                let mut transfer = Dma {
                    kind,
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

    pub(crate) fn advance(
        &mut self,
        time: GuestTime,
        ram: &mut [u8],
        cartridge: &CartridgeImage,
        sram: Option<&mut [u8; SRAM_BYTES]>,
    ) {
        let Some(mut transfer) = self.pending else {
            return;
        };
        if time.retired() - transfer.start.retired() < transfer.half_ticks.div_ceil(2) {
            return;
        }

        let start = self.dram as usize;
        let length = transfer.buffer.published as usize;
        let ram_bytes = &mut ram[start..start + length];
        match transfer.kind {
            DmaKind::RomToRdram => {
                let bytes = cartridge
                    .read_bytes(PhysicalAddress(self.cart), transfer.buffer.fetched as usize)
                    .expect("validated PI ROM source");
                ram_bytes.copy_from_slice(&bytes[..length]);
            }
            DmaKind::SramToRdram | DmaKind::RdramToSram => {
                let sram = sram.expect("validated PI SRAM device");
                let window = sram_range(self.cart, length).expect("validated PI SRAM range");
                if transfer.kind == DmaKind::SramToRdram {
                    ram_bytes.copy_from_slice(&sram[window]);
                } else {
                    sram[window].copy_from_slice(ram_bytes);
                }
            }
        }
        let capacity = next_buffer_capacity(self.dram);
        let misalignment = self.dram & 7;
        self.dram = transfer.buffer.next_dram(self.dram);
        self.cart += transfer.buffer.fetched;
        transfer.remaining = transfer.remaining.saturating_sub(transfer.buffer.fetched);
        if transfer.remaining == 0 {
            if transfer.kind != DmaKind::RdramToSram {
                self.write_length = if transfer.buffer.fetched <= 8 {
                    0x7f - misalignment as u8
                } else {
                    0x7f
                };
            }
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
                hash.update([1, transfer.kind as u8]);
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
