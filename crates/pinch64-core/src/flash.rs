// SPDX-License-Identifier: GPL-3.0-or-later

use crate::{GuestTime, PhysicalAddress};
use sha2::{Digest, Sha256};
use std::ops::Range;

pub(crate) const FLASH_BYTES: usize = 128 * 1024;
const BASE: u32 = 0x0800_0000;
const COMMAND: usize = 0x10000;
const PAGE_BYTES: usize = 128;
const SECTOR_BYTES: usize = 128 * PAGE_BYTES;
const WRAP_BYTES: usize = 2 * SECTOR_BYTES;
const SILICON_ID: [u8; 8] = [0x11, 0x11, 0x80, 1, 0, 0x32, 0, 0xf1];
const READY: u8 = 0x80;
const ERASE_OK: u8 = 8;
const PROGRAM_OK: u8 = 4;
const ERASE_BUSY: u8 = 2;
const PROGRAM_BUSY: u8 = 1;
// N64brew Flash rev. 5773. Approximate upper bounds for Matsushita
// at the profile's nominal 93.75 MHz retirement coordinate.
const SECTOR_ERASE_TICKS: u64 = 26_250_000;
const CHIP_ERASE_TICKS: u64 = 28_125_000;
const PROGRAM_TICKS: u64 = 28_125;

#[derive(Clone, Copy)]
#[repr(u8)]
enum Mode {
    Array = 0,
    SiliconId = 1,
    Status = 2,
    Page = 3,
}

#[derive(Clone, Copy)]
enum Erase {
    Chip,
    Sector(u8),
}

impl Erase {
    fn range(self) -> Range<usize> {
        match self {
            Self::Chip => 0..FLASH_BYTES,
            Self::Sector(sector) => {
                let start = usize::from(sector) * SECTOR_BYTES;
                start..start + SECTOR_BYTES
            }
        }
    }

    fn encoded(self) -> u8 {
        match self {
            Self::Chip => 1,
            Self::Sector(sector) => 2 + sector,
        }
    }
}

#[derive(Clone, Copy)]
enum Operation {
    Erase(Erase),
    Program(u16),
}

#[derive(Clone, Copy)]
struct Pending {
    due: GuestTime,
    operation: Operation,
}

/// PI page strobes select the 32 KiB region. A buffer boundary alone
/// doesn't start a new burst, so the initial selection survives in the DMA.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum FlashRead {
    Linear,
    Wrapping { first_region: u8 },
}

/// Byte-addressed Matsushita FlashRAM (silicon ID 0032:00F1).
#[derive(Clone)]
pub(crate) struct Flash {
    contents: Box<[u8; FLASH_BYTES]>,
    page: [u8; PAGE_BYTES],
    mode: Mode,
    status: u8,
    erase_setup: Option<Erase>,
    pending: Option<Pending>,
}

impl Flash {
    pub(crate) fn new(contents: Box<[u8; FLASH_BYTES]>) -> Self {
        Self {
            contents,
            page: [0xff; PAGE_BYTES],
            mode: Mode::Array,
            status: READY,
            erase_setup: None,
            pending: None,
        }
    }

    pub(crate) fn contents(&self) -> &[u8; FLASH_BYTES] {
        &self.contents
    }

    pub(crate) fn offset(address: u32) -> Option<usize> {
        let offset = address.checked_sub(BASE)? as usize;
        (offset < FLASH_BYTES).then_some(offset)
    }

    pub(crate) fn read_word(&self, address: PhysicalAddress) -> Option<u32> {
        let offset = Self::offset(address.0)?;
        let bytes = match self.mode {
            Mode::Array if offset % WRAP_BYTES == WRAP_BYTES - 2 => {
                // A programmed word holds the same flash burst open for both
                // halfwords. Only the device offset wraps, not the PI cursor.
                let wrapped = offset + 2 - WRAP_BYTES;
                return Some(u32::from_be_bytes([
                    self.contents[offset],
                    self.contents[offset + 1],
                    self.contents[wrapped],
                    self.contents[wrapped + 1],
                ]));
            }
            Mode::Array => self.contents.get(offset..offset + 4)?,
            Mode::SiliconId if offset + 4 <= COMMAND => &SILICON_ID[..4],
            Mode::Status if offset + 4 <= COMMAND => {
                return Some(u32::from_be_bytes([0, self.status, 0, self.status]));
            }
            Mode::Page => self.page.get(offset..offset + 4)?,
            _ => return None,
        };
        Some(u32::from_be_bytes(bytes.try_into().expect("flash word")))
    }

    pub(crate) fn write_word(
        &mut self,
        address: PhysicalAddress,
        value: u32,
        time: GuestTime,
    ) -> bool {
        let Some(offset) = Self::offset(address.0) else {
            return false;
        };
        if offset == COMMAND {
            return self.command(value, time);
        }
        match self.mode {
            Mode::Status if offset < COMMAND => self.status &= !(ERASE_OK | PROGRAM_OK),
            Mode::Page if offset + 4 <= PAGE_BYTES => {
                self.write_page(offset, &value.to_be_bytes());
            }
            _ => return false,
        }
        true
    }

    fn command(&mut self, value: u32, time: GuestTime) -> bool {
        if self.pending.is_some() {
            return true;
        }
        let page = (value & 0x3ff) as u16;
        match value >> 24 {
            0x3c => self.erase_setup = Some(Erase::Chip),
            0x4b => self.erase_setup = Some(Erase::Sector((page >> 7) as u8)),
            0x78 => {
                let Some(erase) = self.erase_setup else {
                    return true;
                };
                let ticks = match erase {
                    Erase::Chip => CHIP_ERASE_TICKS,
                    Erase::Sector(_) => SECTOR_ERASE_TICKS,
                };
                if !self.begin(time, ticks, Operation::Erase(erase), ERASE_BUSY) {
                    return false;
                }
                self.erase_setup = None;
            }
            0xa5 => return self.begin(time, PROGRAM_TICKS, Operation::Program(page), PROGRAM_BUSY),
            0xb4 => self.mode = Mode::Page,
            0xd2 => self.mode = Mode::Status,
            0xe1 => self.mode = Mode::SiliconId,
            0xf0 => self.mode = Mode::Array,
            _ => return false,
        }
        true
    }

    fn begin(&mut self, time: GuestTime, ticks: u64, operation: Operation, busy: u8) -> bool {
        let Some(due) = time.ticks().checked_add(ticks) else {
            return false;
        };
        self.pending = Some(Pending {
            due: GuestTime::from_ticks(due),
            operation,
        });
        self.mode = Mode::Status;
        self.status = (self.status & !READY) | busy;
        true
    }

    /// Whether `advance` at `time` would complete the pending operation.
    pub(crate) fn due(&self, time: GuestTime) -> bool {
        self.pending.is_some_and(|pending| pending.due <= time)
    }

    /// The earliest tick at which [`Self::due`] becomes true, if any.
    pub(crate) fn next_due(&self) -> Option<u64> {
        self.pending.map(|pending| pending.due.ticks())
    }

    pub(crate) fn advance(&mut self, time: GuestTime) {
        let Some(pending) = self.pending.filter(|pending| pending.due <= time) else {
            return;
        };
        let ok = match pending.operation {
            Operation::Erase(erase) => {
                self.contents[erase.range()].fill(0xff);
                ERASE_OK
            }
            Operation::Program(page) => {
                let start = usize::from(page) * PAGE_BYTES;
                for (byte, data) in self.contents[start..start + PAGE_BYTES]
                    .iter_mut()
                    .zip(self.page)
                {
                    *byte &= data;
                }
                self.page.fill(0xff);
                PROGRAM_OK
            }
        };
        self.status = (self.status & !(ERASE_BUSY | PROGRAM_BUSY)) | READY | ok;
        self.pending = None;
    }

    pub(crate) fn plan_read_dma(
        &self,
        address: u32,
        length: usize,
        page_bytes: usize,
    ) -> Option<FlashRead> {
        let start = Self::offset(address)?;
        match self.mode {
            Mode::Array if start + length <= FLASH_BYTES => {
                let region = start / WRAP_BYTES;
                if page_bytes > WRAP_BYTES && (start + length - 1) / WRAP_BYTES != region {
                    Some(FlashRead::Wrapping {
                        first_region: region as u8,
                    })
                } else {
                    Some(FlashRead::Linear)
                }
            }
            Mode::SiliconId if start == 0 && length == SILICON_ID.len() && page_bytes >= length => {
                Some(FlashRead::Linear)
            }
            _ => None,
        }
    }

    pub(crate) fn read_dma(
        &self,
        read: FlashRead,
        address: u32,
        page_bytes: usize,
        out: &mut [u8],
    ) {
        let offset = Self::offset(address).expect("preflighted FlashRAM address");
        match (self.mode, read) {
            (Mode::Array, FlashRead::Linear) => {
                out.copy_from_slice(&self.contents[offset..offset + out.len()]);
            }
            (Mode::Array, FlashRead::Wrapping { first_region }) => {
                // N64brew Flash rev. 5773, Read Array Mode and PI Configuration.
                // With large PI pages each device wrap is also a possible page
                // boundary. Re-select only on an actual PI page crossing.
                let initial = usize::from(first_region) * WRAP_BYTES;
                let mut cursor = offset;
                let mut rest = out;
                while !rest.is_empty() {
                    let region = initial.max(cursor & !(page_bytes - 1));
                    let within = cursor % WRAP_BYTES;
                    let count = rest.len().min(WRAP_BYTES - within);
                    let source = region + within;
                    rest[..count].copy_from_slice(&self.contents[source..source + count]);
                    cursor += count;
                    rest = &mut rest[count..];
                }
            }
            (Mode::SiliconId, FlashRead::Linear) => out.copy_from_slice(&SILICON_ID),
            _ => unreachable!("preflighted FlashRAM DMA source mode"),
        }
    }

    pub(crate) fn can_write_dma(&self, address: u32, length: usize) -> bool {
        matches!(self.mode, Mode::Page)
            && Self::offset(address).is_some_and(|offset| offset + length <= PAGE_BYTES)
    }

    pub(crate) fn write_dma(&mut self, address: u32, bytes: &[u8]) {
        let offset = Self::offset(address).expect("preflighted FlashRAM page address");
        self.write_page(offset, bytes);
    }

    fn write_page(&mut self, offset: usize, bytes: &[u8]) {
        for (byte, data) in self.page[offset..offset + bytes.len()]
            .iter_mut()
            .zip(bytes)
        {
            *byte &= data;
        }
    }

    pub(crate) fn hash_state(&self, hash: &mut Sha256) {
        hash.update(self.contents.as_slice());
        hash.update(self.page);
        hash.update([
            self.mode as u8,
            self.status,
            self.erase_setup.map_or(0, Erase::encoded),
        ]);
        match self.pending {
            None => hash.update([0]),
            Some(Pending { due, operation }) => {
                hash.update([1]);
                hash.update(due.ticks().to_be_bytes());
                match operation {
                    Operation::Erase(erase) => hash.update([0, erase.encoded()]),
                    Operation::Program(page) => {
                        hash.update([1]);
                        hash.update(page.to_be_bytes());
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{FLASH_BYTES, Flash, GuestTime, PhysicalAddress};

    #[test]
    fn sector_and_chip_erase_commit_at_their_distinct_deadlines() {
        let cir = PhysicalAddress(0x0801_0000);
        let status = PhysicalAddress(0x0800_0000);
        // Page 0x17f belongs to sector 2 (byte offsets $8000 through $bfff).
        for (setup, duration, erased) in [
            (0x4b00_017f, 26_250_000, 0x8000..0xc000),
            (0x3c00_0000, 28_125_000, 0..FLASH_BYTES),
        ] {
            let mut flash = Flash::new(Box::new([0x36; FLASH_BYTES]));
            assert!(flash.write_word(cir, 0x7800_0000, GuestTime::from_ticks(0)));
            assert_eq!(flash.read_word(status), Some(0x3636_3636)); // erase without setup ignored
            assert!(flash.write_word(cir, setup, GuestTime::from_ticks(1)));
            assert!(flash.write_word(cir, 0x7800_0000, GuestTime::from_ticks(2)));
            assert_eq!(flash.read_word(status), Some(0x0002_0002));
            assert!(flash.write_word(cir, 0xf000_0000, GuestTime::from_ticks(3)));
            assert_eq!(flash.read_word(status), Some(0x0002_0002)); // command while busy ignored

            flash.advance(GuestTime::from_ticks(duration + 1));
            assert!(flash.contents().iter().all(|&byte| byte == 0x36));
            let mut replay = flash.clone();
            for copy in [&mut flash, &mut replay] {
                copy.advance(GuestTime::from_ticks(duration + 2));
                assert_eq!(copy.read_word(status), Some(0x0088_0088));
                let bytes = copy.contents();
                assert!(bytes[..erased.start].iter().all(|&byte| byte == 0x36));
                assert!(bytes[erased.clone()].iter().all(|&byte| byte == 0xff));
                assert!(bytes[erased.end..].iter().all(|&byte| byte == 0x36));
            }
            assert_eq!(flash.contents(), replay.contents());
        }
    }
}
