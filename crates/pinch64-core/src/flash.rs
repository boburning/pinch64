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
const MATSUSHITA_ID: [u8; 8] = [0x11, 0x11, 0x80, 1, 0, 0x32, 0, 0xf1];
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

// N64brew Flash rev. 5773 gives about 3.5 ms for program and 85 ms
// for either erase on MX29L1100. Same nominal CPU tick coordinate.
const MX_PROGRAM_TICKS: u64 = 328_125;
const MX_ERASE_TICKS: u64 = 7_968_750;
const MX_ID: [u8; 8] = [0x11, 0x11, 0x80, 1, 0, 0xc2, 0, 0x1e];

/// The FlashRAM model emulated at boot, including its silicon ID and addressing.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Model {
    Matsushita,
    Mx29l1100,
}

impl Model {
    fn id(self) -> &'static [u8; 8] {
        match self {
            Self::Matsushita => &MATSUSHITA_ID,
            Self::Mx29l1100 => &MX_ID,
        }
    }
}

#[derive(Clone, Copy)]
#[repr(u8)]
#[derive(serde::Serialize, serde::Deserialize)]
enum Mode {
    Array = 0,
    SiliconId = 1,
    Status = 2,
    Page = 3,
}

#[derive(Clone, Copy, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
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

#[derive(Clone, Copy, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
enum Operation {
    Erase(Erase),
    Program(u16),
}

#[derive(Clone, Copy, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
struct Pending {
    due: GuestTime,
    operation: Operation,
}

/// PI page strobes select the 32 KiB region. A buffer boundary alone
/// doesn't start a new burst, so the initial selection survives in the DMA.
#[derive(Clone, Copy, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) enum FlashRead {
    Linear,
    Wrapping { first_region: u8 },
    WordIndexed { start: u16 },
}

/// FlashRAM keeps bytes in cartridge order for both chips. Only array
/// reads interpret the strobed address in chip-specific units.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct Flash {
    model: Model,
    // MX29L1100 command and read history, including the stale first
    // halfword on entry to status mode (pinned ares flash.cpp).
    status_setup: bool,
    stale_status: bool,
    last_half: u16,
    #[serde(with = "crate::snapshot::bytes")]
    contents: Box<[u8; FLASH_BYTES]>,
    #[serde(with = "crate::snapshot::bytes")]
    page: [u8; PAGE_BYTES],
    mode: Mode,
    status: u8,
    erase_setup: Option<Erase>,
    pending: Option<Pending>,
}

impl Flash {
    pub(crate) fn model(&self) -> Model {
        self.model
    }

    pub(crate) fn new(model: Model, contents: Box<[u8; FLASH_BYTES]>) -> Self {
        Self {
            model,
            status_setup: false,
            stale_status: false,
            last_half: 0,
            contents,
            page: [0xff; PAGE_BYTES],
            mode: Mode::Array,
            status: match model {
                Model::Matsushita => READY,
                Model::Mx29l1100 => READY | ERASE_OK | PROGRAM_OK,
            },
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

    // The byte-indexed chip drives zero beyond its array in Read Array
    // mode (pinned ares flash.cpp:104-115). Other modes decode their
    // own addresses. Do not extend the DMA or command aperture.
    pub(crate) fn array_tail_word(&self, address: PhysicalAddress) -> bool {
        (BASE + FLASH_BYTES as u32..=crate::cartridge::CARTRIDGE_ROM_BASE - 4).contains(&address.0)
            && self.model == Model::Matsushita
            && matches!(self.mode, Mode::Array)
    }

    // A chip in Read Array or Silicon ID mode decodes only the command
    // register, so it ignores a word stored below it (pinned ares
    // flash.cpp piWriteHalf). Status and page modes use such a store.
    pub(crate) fn ignores_store(&self, address: PhysicalAddress) -> bool {
        self.array_tail_word(address)
            || matches!(self.mode, Mode::Array | Mode::SiliconId)
                && Self::offset(address.0).is_some_and(|offset| offset + 4 <= COMMAND)
    }

    pub(crate) fn read_word(&mut self, address: PhysicalAddress) -> Option<u32> {
        if self.array_tail_word(address) {
            return Some(0);
        }
        let mut offset = Self::offset(address.0)?;
        if matches!(self.mode, Mode::Array) && self.model == Model::Mx29l1100 {
            if offset >= COMMAND {
                return None;
            }
            offset *= 2;
        }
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
            Mode::SiliconId if offset + 4 <= COMMAND => &self.model.id()[..4],
            Mode::Status if offset + 4 <= COMMAND => {
                let status = u16::from(self.status);
                let upper = if std::mem::take(&mut self.stale_status) {
                    self.last_half
                } else {
                    status
                };
                if self.model == Model::Mx29l1100 {
                    self.last_half = status;
                }
                return Some(u32::from(upper) << 16 | u32::from(status));
            }
            Mode::Page => self.page.get(offset..offset + 4)?,
            _ => return None,
        };
        let word = u32::from_be_bytes(bytes.try_into().expect("flash word"));
        if self.model == Model::Mx29l1100 {
            self.last_half = word as u16;
        }
        Some(word)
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
            Mode::Status if offset < COMMAND => match self.model {
                Model::Matsushita => self.status &= !(ERASE_OK | PROGRAM_OK),
                Model::Mx29l1100 if offset == 0 && value == 0 => {
                    self.status |= ERASE_OK | PROGRAM_OK
                }
                Model::Mx29l1100 => {}
            },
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
                    self.status_setup = false;
                    return true;
                };
                let ticks = match (self.model, erase) {
                    (Model::Mx29l1100, _) => MX_ERASE_TICKS,
                    (Model::Matsushita, Erase::Chip) => CHIP_ERASE_TICKS,
                    (Model::Matsushita, Erase::Sector(_)) => SECTOR_ERASE_TICKS,
                };
                if !self.begin(time, ticks, Operation::Erase(erase), ERASE_BUSY) {
                    return false;
                }
                self.erase_setup = None;
            }
            0xa5 => {
                let ticks = match self.model {
                    Model::Mx29l1100 => MX_PROGRAM_TICKS,
                    Model::Matsushita => PROGRAM_TICKS,
                };
                return self.begin(time, ticks, Operation::Program(page), PROGRAM_BUSY);
            }
            0xb4 => self.mode = Mode::Page,
            // Follow ares 99a40a48: repeated D2, single E1.
            0xd2 if self.model == Model::Mx29l1100 && !self.status_setup => {
                self.status_setup = true;
                return true;
            }
            0xd2 => self.enter_status(),
            0xe1 => self.mode = Mode::SiliconId,
            0xf0 => self.mode = Mode::Array,
            _ => return false,
        }
        self.status_setup = false;
        true
    }

    fn enter_status(&mut self) {
        self.mode = Mode::Status;
        self.status_setup = false;
        self.stale_status = self.model == Model::Mx29l1100;
    }

    fn begin(&mut self, time: GuestTime, ticks: u64, operation: Operation, busy: u8) -> bool {
        let Some(due) = time.ticks().checked_add(ticks) else {
            return false;
        };
        self.pending = Some(Pending {
            due: GuestTime::from_ticks(due),
            operation,
        });
        self.enter_status();
        self.status = (self.status & !READY) | busy;
        true
    }

    pub(crate) fn same_progress(&self, other: &Self) -> bool {
        // The page buffer becomes progress only once a program command
        // has been accepted. An erase never consumes the buffer.
        self.model == other.model
            && self.contents == other.contents
            && self.pending == other.pending
            && (!matches!(
                self.pending.map(|p| p.operation),
                Some(Operation::Program(_))
            ) || self.page == other.page)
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
            Mode::Array if self.model == Model::Mx29l1100 => {
                // Each PI page strobes a new halfword index. The final burst
                // can extend beyond 64 KiB in the PI cursor, but no strobe can.
                let last_page = (start + length - 1) & !(page_bytes - 1);
                (start.max(last_page) < COMMAND).then_some(FlashRead::WordIndexed {
                    start: start as u16,
                })
            }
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
            Mode::SiliconId
                if start == 0 && length == self.model.id().len() && page_bytes >= length =>
            {
                Some(FlashRead::Linear)
            }
            _ => None,
        }
    }

    pub(crate) fn read_dma(
        &mut self,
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
                // Only the region of the initial byte address matters here.
                self.copy_burst(
                    offset,
                    usize::from(first_region) * WRAP_BYTES,
                    1,
                    page_bytes,
                    out,
                );
            }
            (Mode::Array, FlashRead::WordIndexed { start }) => {
                self.copy_burst(offset, usize::from(start), 2, page_bytes, out);
            }
            (Mode::SiliconId, FlashRead::Linear) => {
                out.copy_from_slice(&self.model.id()[offset..offset + out.len()]);
            }
            _ => unreachable!("preflighted FlashRAM DMA source mode"),
        }
        if self.model == Model::Mx29l1100 {
            self.last_half =
                u16::from_be_bytes(out[out.len() - 2..].try_into().expect("PI halfword"));
        }
    }

    // N64brew Flash rev. 5773, Read Array Mode and PI Configuration.
    // PI advances in bytes. Only address strobes use the chip's scale.
    // Within a burst, sequential halfwords wrap in the selected region.
    fn copy_burst(
        &self,
        mut cursor: usize,
        initial: usize,
        scale: usize,
        page_bytes: usize,
        mut out: &mut [u8],
    ) {
        while !out.is_empty() {
            let page = cursor & !(page_bytes - 1);
            let strobe = initial.max(page);
            let origin = scale * strobe;
            let within = (origin + cursor - strobe) % WRAP_BYTES;
            let source = origin - origin % WRAP_BYTES + within;
            let count = out
                .len()
                .min(page + page_bytes - cursor)
                .min(WRAP_BYTES - within);
            out[..count].copy_from_slice(&self.contents[source..source + count]);
            cursor += count;
            out = &mut out[count..];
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
        if self.model == Model::Mx29l1100 {
            self.page[offset..offset + bytes.len()].copy_from_slice(bytes);
            return;
        }
        for (byte, data) in self.page[offset..offset + bytes.len()]
            .iter_mut()
            .zip(bytes)
        {
            *byte &= data;
        }
    }

    pub(crate) fn hash_state(&self, hash: &mut Sha256) {
        match self.model {
            Model::Matsushita => hash.update([2]),
            Model::Mx29l1100 => {
                hash.update([5, u8::from(self.status_setup), u8::from(self.stale_status)]);
                hash.update(self.last_half.to_be_bytes());
            }
        }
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
    fn array_tail_is_limited_to_complete_matsushita_pio_words() {
        let mut flash = Flash::new(super::Model::Matsushita, Box::new([0x55; FLASH_BYTES]));
        assert_eq!(
            flash.read_word(PhysicalAddress(0x0801_fffc)),
            Some(0x5555_5555)
        );
        assert_eq!(flash.read_word(PhysicalAddress(0x0802_0000)), Some(0));
        assert_eq!(flash.read_word(PhysicalAddress(0x0fff_fffc)), Some(0));
        assert_eq!(flash.read_word(PhysicalAddress(0x0fff_fffe)), None);
        let mut mx = Flash::new(super::Model::Mx29l1100, Box::new([0x55; FLASH_BYTES]));
        assert_eq!(mx.read_word(PhysicalAddress(0x0804_002c)), None);
    }

    #[test]
    fn only_modes_without_a_store_effect_ignore_one() {
        let base = PhysicalAddress(0x0800_0000);
        for model in [super::Model::Matsushita, super::Model::Mx29l1100] {
            // Read Array, Silicon ID, Status and page modes. Macronix
            // enters Status on the second D2.
            for (command, ignored) in [
                (0xf000_0000, true),
                (0xe100_0000, true),
                (0xd200_0000, false),
                (0xb400_0000, false),
            ] {
                let mut flash = Flash::new(model, Box::new([0x55; FLASH_BYTES]));
                for _ in 0..2 {
                    let cir = PhysicalAddress(0x0801_0000);
                    assert!(flash.write_word(cir, command, GuestTime::from_ticks(0)));
                }
                assert_eq!(flash.ignores_store(base), ignored, "{command:08x}");
                assert_eq!(flash.ignores_store(PhysicalAddress(0x0800_fffc)), ignored);
                assert!(!flash.ignores_store(PhysicalAddress(0x0800_fffe)));
                assert!(!flash.ignores_store(PhysicalAddress(0x0801_0000)));
            }
        }
    }

    #[test]
    fn mx_strobes_halfword_indices_but_streams_contiguous_bytes() {
        let mut contents = Box::new([0; FLASH_BYTES]);
        contents[0x7ffc..0x8000].copy_from_slice(&[1, 2, 3, 4]);
        contents[..4].copy_from_slice(&[5, 6, 7, 8]);
        contents[0x8000..0x8006].copy_from_slice(&[9, 10, 11, 12, 13, 14]);
        let mut flash = Flash::new(super::Model::Mx29l1100, contents);
        let start = 0x0800_3ffe;
        assert_eq!(flash.read_word(PhysicalAddress(start)), Some(0x0102_0304));
        // The first 2 bytes end the 16 KiB PI page. The next strobe
        // selects byte offset $8000. A large page instead keeps the
        // original burst through the flash wrap, even across buffers.
        for (page, expected) in [
            (0x4000, [1, 2, 9, 10, 11, 12, 13, 14]),
            (0x20000, [1, 2, 3, 4, 5, 6, 7, 8]),
        ] {
            let read = flash.plan_read_dma(start, 8, page).unwrap();
            let mut actual = [0; 8];
            flash.read_dma(read, start, page, &mut actual);
            assert_eq!(actual, expected);
        }
        // The last addressed word is valid. Only a new strobe past it
        // would leave the chip's 16-bit index range.
        assert!(flash.plan_read_dma(0x0800_fffe, 8, 0x10000).is_none());
        assert!(flash.plan_read_dma(0x0800_fffe, 8, 0x20000).is_some());
        assert_eq!(flash.read_word(PhysicalAddress(0x0801_0000)), None);
    }

    #[test]
    fn mx_page_rewrites_and_status_history_survive_pending_erase() {
        let mut flash = Flash::new(super::Model::Mx29l1100, Box::new([0x36; FLASH_BYTES]));
        let base = PhysicalAddress(0x0800_0000);
        let cir = PhysicalAddress(0x0801_0000);
        let now = GuestTime::from_ticks(0);
        assert!(flash.write_word(cir, 0xb400_0000, now));
        assert!(flash.write_word(base, 0, now));
        flash.write_dma(base.0, &[1, 2, 3, 4]);
        assert!(flash.write_word(cir, 0xd200_0000, now));
        assert_eq!(flash.read_word(base), Some(0x0102_0304));
        let mut flash = flash.clone();
        assert!(flash.write_word(cir, 0xd200_0000, now));
        assert_eq!(flash.read_word(base), Some(0x0304_008c));
        assert!(flash.write_word(base, 0, now));
        assert_eq!(flash.read_word(base), Some(0x008c_008c));
        for setup in [0x4b00_0123, 0x3c00_0000] {
            let mut pending = flash.clone();
            assert!(pending.write_word(cir, setup, now));
            assert!(pending.write_word(cir, 0x7800_0000, now));
            pending.advance(GuestTime::from_ticks(7_968_749));
            assert_eq!(pending.contents()[0x9180], 0x36);
            assert_eq!(pending.read_word(base), Some(0x008c_000e));
            let mut restored = pending.clone();
            restored.advance(GuestTime::from_ticks(7_968_750));
            assert_eq!(restored.contents()[0x9180], 0xff);
            assert_eq!(
                restored.contents()[0],
                if setup == 0x3c00_0000 { 0xff } else { 0x36 }
            );
            assert_eq!(restored.read_word(base), Some(0x008c_008c));
        }
    }

    #[test]
    fn progress_includes_the_destination_and_data_of_an_accepted_program() {
        let cir = PhysicalAddress(0x0801_0000);
        let now = GuestTime::from_ticks(100);
        let mut idle = Flash::new(super::Model::Matsushita, Box::new([0xff; FLASH_BYTES]));
        assert!(idle.write_word(cir, 0xb400_0000, now));
        let mut staged = idle.clone();
        staged.write_dma(0x0800_0000, &[1, 2, 3, 4]);
        assert!(staged.same_progress(&idle));

        let mut programming = staged.clone();
        assert!(programming.write_word(cir, 0xa500_0002, now));
        assert!(programming.same_progress(&programming.clone()));
        assert!(!programming.same_progress(&staged));
        assert!(idle.write_word(cir, 0xa500_0002, now));
        assert!(!programming.same_progress(&idle));
        assert!(staged.write_word(cir, 0xa500_0003, now));
        assert!(!programming.same_progress(&staged));
        programming.advance(GuestTime::from_ticks(28_225));
        assert_eq!(&programming.contents()[256..260], &[1, 2, 3, 4]);
    }

    #[test]
    fn sector_and_chip_erase_commit_at_their_distinct_deadlines() {
        let cir = PhysicalAddress(0x0801_0000);
        let status = PhysicalAddress(0x0800_0000);
        // Page 0x17f belongs to sector 2 (byte offsets $8000 through $bfff).
        for (setup, duration, erased) in [
            (0x4b00_017f, 26_250_000, 0x8000..0xc000),
            (0x3c00_0000, 28_125_000, 0..FLASH_BYTES),
        ] {
            let mut flash = Flash::new(super::Model::Matsushita, Box::new([0x36; FLASH_BYTES]));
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
