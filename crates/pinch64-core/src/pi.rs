// SPDX-License-Identifier: GPL-3.0-or-later

use crate::{
    CartridgeImage, GuestTime, PhysicalAddress,
    cartridge::{
        CARTRIDGE_ROM_BASE, CARTRIDGE_ROM_END, LINEAR_SRAM_BYTES, ParallelSave, SRAM_BYTES,
    },
    disk_drive::{self, DiskDrive},
    dp::DmaSpan,
    flash::{Flash, FlashRead},
    is_viewer::{BASE as IS_VIEWER_BASE, IsViewer},
    machine::RDRAM_ROW_BYTES,
    rdp_footprint::Access,
    ri::RdramMap,
    sc64::Sc64,
};
use sha2::{Digest, Sha256};
use std::ops::Range;

const DOMAIN_FIELD_MASKS: [u8; 4] = [0xff, 0xff, 0xf, 0x3];
const BUFFER_BYTES: u32 = 128;
const SRAM_BASE: u32 = 0x0800_0000;
const SAVE_WINDOW_END: u32 = 0x1000_0000;
const UPPER_PI_START: u32 = 0x1fd0_0000;
const UPPER_PI_END: u32 = 0x8000_0000;
const SRAM_BANK_STRIDE: usize = 0x40000;

/// Where the SRAM bytes of a PI request at `cart` fall in committed storage:
/// request byte `i` is `base + (start + i) % size`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SramSpan {
    base: usize,
    start: usize,
    size: usize,
    length: usize,
}

impl SramSpan {
    /// The storage ranges of the request in order: one, or more where a
    /// single 32 KiB chip's address wraps to its start.
    fn segments(self) -> impl Iterator<Item = Range<usize>> {
        let mut done = 0;
        std::iter::from_fn(move || {
            (done < self.length).then(|| {
                let at = (self.start + done) % self.size;
                let take = (self.size - at).min(self.length - done);
                done += take;
                self.base + at..self.base + at + take
            })
        })
    }

    fn read(self, sram: &[u8], out: &mut [u8]) {
        let mut done = 0;
        for range in self.segments() {
            out[done..done + range.len()].copy_from_slice(&sram[range.clone()]);
            done += range.len();
        }
    }

    fn write(self, sram: &mut [u8], bytes: &[u8]) {
        let mut done = 0;
        for range in self.segments() {
            sram[range.clone()].copy_from_slice(&bytes[done..done + range.len()]);
            done += range.len();
        }
    }
}

/// The SRAM bytes `length` bytes at `cart` reach, or `None` when the
/// selected board does not decode all of them.
///
/// Following the pinned ares RAM device, the single 32 KiB board answers
/// throughout Domain 2 Address 2 and an address beyond it selects the aliased
/// byte. A request whose bytes cross the end of the chip continues at its
/// start only when `page_shift` (the domain's PGS + 2) is at most 15, so
/// every crossing is a PI page boundary where ares strobes the aliased
/// address; longer pages are refused conservatively. Other emulators and
/// SummerCart64 decode this board differently, and no probe of an original
/// board is available (see docs/ARCHITECTURE.md). The banked and 128 KiB
/// boards keep their exact windows. See the pinned ares
/// [cartridge RAM device](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cartridge/cartridge.hpp#L20-L40)
/// and [PI DMA page addressing](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/pi/dma.cpp).
fn sram_span(cart: u32, length: usize, capacity: usize, page_shift: u32) -> Option<SramSpan> {
    let offset = usize::try_from(cart.checked_sub(SRAM_BASE)?).ok()?;
    let end = offset.checked_add(length)?;
    if capacity == SRAM_BYTES {
        let start = offset % SRAM_BYTES;
        let wraps = start + length > SRAM_BYTES;
        if end > (SAVE_WINDOW_END - SRAM_BASE) as usize || wraps && page_shift > 15 {
            return None;
        }
        return Some(SramSpan {
            base: 0,
            start,
            size: SRAM_BYTES,
            length,
        });
    }
    if capacity == LINEAR_SRAM_BYTES {
        return (end <= capacity).then_some(SramSpan {
            base: 0,
            start: offset,
            size: capacity,
            length,
        });
    }
    let bank_start = (offset / SRAM_BANK_STRIDE) * SRAM_BYTES;
    let start_in_bank = offset % SRAM_BANK_STRIDE;
    let end_in_bank = start_in_bank.checked_add(length)?;
    if end_in_bank > SRAM_BYTES || bank_start + end_in_bank > capacity {
        return None;
    }
    Some(SramSpan {
        base: bank_start,
        start: start_in_bank,
        size: SRAM_BYTES,
        length,
    })
}

/// A PIO word's SRAM bytes. The PI strobes one address for both of the
/// word's halfwords, so a word cannot wrap past the chip's end.
fn sram_word(address: PhysicalAddress, capacity: usize) -> Option<SramSpan> {
    sram_span(address.0, 4, capacity, u32::MAX)
}

/// The physical address just past an even-sized image, where a ROM DMA can
/// run on into unpopulated Domain 1 space. An odd-sized image has no such
/// end: its last halfword is partly undecoded.
fn rom_end(cartridge: &CartridgeImage) -> Option<u32> {
    let size = cartridge.rom().len();
    size.is_multiple_of(2)
        .then(|| CARTRIDGE_ROM_BASE + size as u32)
}

/// The `length` bytes a ROM DMA fetches from `cart` when they run past the
/// image end, applying the pinned ares PI bus at the image's exact end: the
/// ROM selected by the most recent strobe (the transfer start or a page
/// start, PGS `pgs`) answers nothing past its end, so the bus keeps its
/// last halfword; a strobe past the end selects no device and latches the
/// strobed address. ares itself truncates its ROM to a multiple of eight
/// bytes; Pinch64 keeps the exact size (#410). The transfer must have
/// started in the image (checked when it was issued); `None` for an
/// odd-sized image. Hardware is unprobed (see docs/ARCHITECTURE.md).
fn rom_straddle(cartridge: &CartridgeImage, cart: u32, length: usize, pgs: u8) -> Option<Vec<u8>> {
    let rom_end = rom_end(cartridge)?;
    let image = cartridge.rom();
    let last = image.get(image.len().checked_sub(2)?..)?;
    let page_mask = (1u32 << (pgs + 2)) - 1;
    let mut bytes = Vec::with_capacity(length);
    for offset in (0..length as u32).step_by(2) {
        let address = cart + offset;
        let page_start = address & !page_mask;
        if address < rom_end {
            bytes.extend_from_slice(cartridge.read_bytes(PhysicalAddress(address), 2)?);
        } else if page_start < rom_end {
            bytes.extend_from_slice(last);
        } else {
            bytes.extend_from_slice(&(page_start as u16).to_be_bytes());
        }
    }
    Some(bytes)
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

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
struct DmaBuffer {
    fetched: u32,
    published: u32,
}

impl DmaBuffer {
    fn requested(remaining: u32, dram: u32, capacity: u32) -> u32 {
        remaining
            .min(capacity - (dram & 7))
            .min(bytes_to_row_end(dram))
    }

    fn plan(remaining: u32, dram: u32, capacity: u32, first: bool) -> Self {
        let misalignment = dram & 7;
        let requested = Self::requested(remaining, dram, capacity);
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

    /// A buffer that reads RDRAM for the cartridge. Following the pinned
    /// ares `PI::dmaRead`, every halfword comes from the next RDRAM address,
    /// so an unaligned start drops nothing. Pinch64 still splits the
    /// transfer at eight-byte and row boundaries, which decide when each
    /// part reaches the device (and what a cancel keeps) but not the total
    /// duration; the next buffer continues where this one stops.
    fn plan_from_rdram(remaining: u32, dram: u32) -> Self {
        let requested = Self::requested(remaining, dram, BUFFER_BYTES);
        Self {
            fetched: requested,
            published: requested,
        }
    }

    fn next_dram(self, dram: u32) -> u32 {
        (dram + self.published).next_multiple_of(8)
    }

    fn rom_writeback_half_ticks(self, dram: u32, first: bool) -> u64 {
        // The PI fills a buffer from the cartridge, then writes it to RDRAM.
        // Use ares #2139's setup and burst estimate at each buffer boundary.
        // Masked-write timing and contention remain provisional.
        const HALF_CPU_TICKS_PER_SECOND: u64 = 187_500_000;
        const WRITEBACK_BYTES_PER_SECOND: u64 = 350 * 1024 * 1024;
        let initial_setup = 4 * u64::from(first);
        if self.published == 0 {
            return initial_setup * 3;
        }
        let row_open = 6 * u64::from(!first && dram.is_multiple_of(RDRAM_ROW_BYTES));
        let burst_setup = 6;
        (initial_setup + row_open + burst_setup) * 3
            + u64::from(self.published) * HALF_CPU_TICKS_PER_SECOND / WRITEBACK_BYTES_PER_SECOND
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

#[derive(Clone, Copy, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
enum DmaKind {
    RomToRdram,
    SramToRdram,
    RdramToSram,
    FlashToRdram(FlashRead),
    RdramToFlash,
    OpenBusToRdram,
    RdramToOpenBus,
    /// The SummerCart64 data buffer.
    Sc64ToRdram,
    RdramToSc64,
    /// SummerCart64 SDRAM past the cartridge image, with ROM writes enabled.
    RdramToSc64Sdram,
    /// The 64DD IPL ROM or a drive buffer.
    DiskDriveToRdram,
    RdramToDiskDrive,
}

impl DmaKind {
    /// Whether the transfer reads RDRAM and writes the cartridge bus.
    fn reads_rdram(self) -> bool {
        matches!(
            self,
            Self::RdramToSram
                | Self::RdramToFlash
                | Self::RdramToOpenBus
                | Self::RdramToSc64
                | Self::RdramToSc64Sdram
                | Self::RdramToDiskDrive
        )
    }

    fn plan(self, remaining: u32, dram: u32, capacity: u32, first: bool) -> DmaBuffer {
        if self.reads_rdram() {
            DmaBuffer::plan_from_rdram(remaining, dram)
        } else {
            DmaBuffer::plan(remaining, dram, capacity, first)
        }
    }

    fn tag(self) -> u8 {
        match self {
            Self::RomToRdram => 0,
            Self::SramToRdram => 1,
            Self::RdramToSram => 2,
            Self::FlashToRdram(FlashRead::Linear) => 3,
            Self::RdramToFlash => 4,
            Self::OpenBusToRdram => 5,
            Self::RdramToOpenBus => 6,
            Self::FlashToRdram(FlashRead::Wrapping { .. }) => 7,
            Self::FlashToRdram(FlashRead::WordIndexed { .. }) => 8,
            Self::Sc64ToRdram => 9,
            Self::RdramToSc64 => 10,
            Self::DiskDriveToRdram => 11,
            Self::RdramToDiskDrive => 12,
            Self::RdramToSc64Sdram => 13,
        }
    }
}

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
struct Dma {
    kind: DmaKind,
    remaining: u32,
    buffer: DmaBuffer,
    start: GuestTime,
    half_ticks: u64,
    open_bus_latch: u16,
}

impl Dma {
    fn schedule_buffer(&mut self, dram: u32, cart: u32, domain: &[u8; 8], first: bool) {
        self.half_ticks += Pi::transfer_half_ticks(domain, cart, self.buffer.fetched, first);
        if matches!(self.kind, DmaKind::RomToRdram | DmaKind::DiskDriveToRdram) {
            self.half_ticks += self.buffer.rom_writeback_half_ticks(dram, first);
        }
    }
}

/// The device that receives a pending PI bus word store.
#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
enum PioTarget {
    /// Read-only ROM, or an unpopulated part of its aperture.
    Rom,
    /// No storage effect. A read here can still consume this write.
    IgnoredSave,
    Sram(PhysicalAddress),
    IsViewer(PhysicalAddress),
    Sc64(PhysicalAddress),
    DiskDrive(PhysicalAddress),
}

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
struct PioWrite {
    target: PioTarget,
    word: u32,
    start: GuestTime,
    half_ticks: u64,
}

impl PioWrite {
    /// When the bus write reaches the device.
    fn end(self) -> GuestTime {
        GuestTime::from_ticks(self.start.ticks() + self.half_ticks.div_ceil(2))
    }
}

/// The cartridge-side devices that a CPU store through the PI can select.
#[derive(Clone, Copy)]
pub(crate) struct CartridgeBus<'a> {
    /// `None` when the cartridge slot is empty.
    pub(crate) rom: Option<&'a CartridgeImage>,
    pub(crate) save: Option<&'a ParallelSave>,
    pub(crate) has_is_viewer: bool,
    pub(crate) sc64: Option<&'a Sc64>,
    pub(crate) disk_drive: Option<&'a DiskDrive>,
}

/// The development boards a completing PI transfer can change.
#[derive(Default)]
pub(crate) struct DevelopmentBoards<'a> {
    pub(crate) is_viewer: Option<&'a mut IsViewer>,
    pub(crate) sc64: Option<&'a mut Sc64>,
    pub(crate) disk_drive: Option<&'a mut DiskDrive>,
}

/// Cartridge PI registers and pending transfers.
#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
pub(crate) struct Pi {
    domains: [u8; 8],
    dram: u32,
    cart: u32,
    write_length: u8,
    interrupt: bool,
    error: bool,
    pending: Option<Dma>,
    pio_write: Option<PioWrite>,
    /// Last external PI data, independent of the address and IO_BUSY.
    bus_latch: u32,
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
            pio_write: None,
            bus_latch: 0,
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

    /// RDRAM the pending transfer may still access, from its next buffer.
    pub(crate) fn rdram_span(&self) -> Option<DmaSpan> {
        let transfer = self.pending?;
        Some(Self::span(
            self.dram,
            transfer.remaining,
            !transfer.kind.reads_rdram(),
        ))
    }

    /// RDRAM a CPU write of `word` to `physical` would start a transfer over.
    pub(crate) fn requested_span(&self, physical: PhysicalAddress, word: u32) -> Option<DmaSpan> {
        let offset @ (0x08 | 0x0c) = Self::offset(physical)? else {
            return None;
        };
        Some(Self::span(
            self.dram,
            (word & 0x00ff_ffff) + 1,
            offset == 0x0c,
        ))
    }

    /// A transfer's buffers start at `dram` rounded down to a doubleword and
    /// never pass its remaining bytes by more than one buffer.
    fn span(dram: u32, remaining: u32, to_rdram: bool) -> DmaSpan {
        let access = if to_rdram {
            Access::Write
        } else {
            Access::Read
        };
        (
            dram & !7,
            u64::from(remaining) + u64::from(BUFFER_BYTES) + 8,
            access,
        )
    }

    pub(crate) fn interrupt_pending(&self) -> bool {
        self.interrupt
    }

    fn domain_start(address: u32) -> usize {
        if matches!(address >> 24, 0x05 | 0x08..=0x0f) {
            4
        } else {
            0
        }
    }

    fn transfer_half_ticks(domain: &[u8; 8], cart: u32, bytes: u32, first: bool) -> u64 {
        let domain_start = Self::domain_start(cart);
        let [lat, pwd, pgs, rls]: [u8; 4] = domain[domain_start..domain_start + 4]
            .try_into()
            .expect("four PI timing registers per domain");
        let page_shift = u32::from(pgs) + 2;
        let page_start = cart.is_multiple_of(1 << page_shift);
        let end = cart + bytes - 2;
        let pages = (end >> page_shift) - (cart >> page_shift) + u32::from(first || page_start);
        // Two address strobes, domain latency, then one pulse/release pair
        // per halfword. RCP clocks are three half CPU ticks.
        let address_clocks = pages * (14 + u32::from(lat) + 1);
        let transfer_clocks = (u32::from(pwd) + u32::from(rls) + 2) * (bytes / 2);
        u64::from(address_clocks + transfer_clocks) * 3
    }

    /// The end of the open-bus window at `address`. An attached 64DD
    /// decodes the start of each of its two windows.
    pub(crate) fn open_bus_window_end(
        address: u32,
        has_parallel_save: bool,
        has_disk_drive: bool,
    ) -> Option<u32> {
        match address {
            disk_drive::REGISTER_BASE..disk_drive::REGISTER_END
            | disk_drive::IPL_BASE..disk_drive::IPL_END
                if has_disk_drive =>
            {
                None
            }
            0x0500_0000..=0x05ff_ffff => Some(0x0600_0000), // Past the 64DD registers.
            0x0600_0000..=0x07ff_ffff => Some(SRAM_BASE),   // Past the 64DD IPL ROM.
            SRAM_BASE..SAVE_WINDOW_END if !has_parallel_save => Some(SAVE_WINDOW_END),
            _ => None,
        }
    }

    /// The end of the unpopulated Domain 1 span at `address`, past the
    /// mounted image. Without an attached IS-Viewer board its window is
    /// unpopulated too, as on a retail cartridge.
    pub(crate) fn unpopulated_rom_window_end(
        address: PhysicalAddress,
        cartridge: Option<&CartridgeImage>,
        has_is_viewer: bool,
    ) -> Option<u32> {
        if !CartridgeImage::in_rom_aperture(address)
            || has_is_viewer && IsViewer::contains(address)
            || cartridge.is_some_and(|rom| rom.read_bytes(address, 1).is_some())
        {
            return None;
        }
        Some(if has_is_viewer && address.0 < IS_VIEWER_BASE {
            IS_VIEWER_BASE
        } else {
            CARTRIDGE_ROM_END
        })
    }

    /// The cartridge-to-RDRAM request a `PI_WR_LEN` write would make
    /// while the PI is idle, for an observer. It does not start one.
    pub(crate) fn requested_cartridge_load(
        &self,
        physical: PhysicalAddress,
        word: u32,
        at: GuestTime,
    ) -> Option<crate::CartridgeLoad> {
        (Self::offset(physical) == Some(0x0c) && self.dma_idle()).then_some(crate::CartridgeLoad {
            at,
            cartridge: self.cart,
            dram: self.dram,
            length: (word & 0x00ff_ffff) + 1,
        })
    }

    pub(crate) fn dma_idle(&self) -> bool {
        self.pending.is_none()
    }

    pub(crate) fn sram_write_pending(&self) -> bool {
        self.pending
            .is_some_and(|dma| dma.kind == DmaKind::RdramToSram)
            || self
                .pio_write
                .is_some_and(|store| matches!(store.target, PioTarget::Sram(_)))
    }

    pub(crate) fn upper_cartridge_pio_word(address: PhysicalAddress) -> bool {
        // Domain 1 resumes above the PIF/reserved window. Both halfwords
        // of this PIO word must stay on the external bus.
        (UPPER_PI_START..=UPPER_PI_END - 4).contains(&address.0)
    }

    pub(crate) fn cartridge_pio_word(address: PhysicalAddress) -> bool {
        CartridgeImage::in_rom_aperture(address) || Self::upper_cartridge_pio_word(address)
    }

    pub(crate) fn rom_fetch_blocked(&self, address: PhysicalAddress) -> bool {
        self.pio_write.is_some() && CartridgeImage::in_rom_aperture(address)
    }

    pub(crate) fn ignored_save_pio_word(
        address: PhysicalAddress,
        save: Option<&ParallelSave>,
    ) -> bool {
        match save {
            None => Self::save_window_word(address),
            Some(ParallelSave::Flash(flash)) => flash.ignores_store(address),
            Some(ParallelSave::Sram(sram)) => Self::linear_sram_open_word(address, sram.len()),
        }
    }

    fn linear_sram_open_word(address: PhysicalAddress, capacity: usize) -> bool {
        capacity == LINEAR_SRAM_BYTES
            && (SRAM_BASE + LINEAR_SRAM_BYTES as u32..=SAVE_WINDOW_END - 4).contains(&address.0)
    }

    fn save_window_word(address: PhysicalAddress) -> bool {
        // Narrow PIO starts on a halfword boundary. Both halfwords
        // must be in the save window, never straddling into ROM.
        (SRAM_BASE..=SAVE_WINDOW_END - 4).contains(&address.0)
    }

    pub(crate) fn sram_pio_word(address: PhysicalAddress, save: Option<&ParallelSave>) -> bool {
        matches!(save, Some(ParallelSave::Sram(sram)) if sram_word(address, sram.len()).is_some())
    }

    pub(crate) fn read_busy_latch(
        &mut self,
        address: PhysicalAddress,
        save: Option<&mut ParallelSave>,
        boards: DevelopmentBoards<'_>,
    ) -> Option<u32> {
        // Accu64 PBA1: a ROM load during ROM DMA sees the previous
        // bus word. It cannot advance the cursor or complete the DMA.
        let rom = CartridgeImage::in_rom_aperture(address);
        if rom
            && self
                .pending
                .is_some_and(|dma| dma.kind == DmaKind::RomToRdram)
        {
            self.error = true;
            return Some(self.bus_latch);
        }
        let transfer = self.pio_write?;
        // A read beyond a mounted chip still reaches the busy PI.
        // A word straddling the linear SRAM boundary remains unsupported
        // even while busy. Flash array reads wrap inside their burst.
        let consumes_save_latch = match save.as_deref() {
            None => {
                matches!(transfer.target, PioTarget::IgnoredSave) && Self::save_window_word(address)
            }
            Some(ParallelSave::Sram(sram)) => {
                Self::linear_sram_open_word(address, sram.len())
                    || matches!(transfer.target, PioTarget::Sram(_) | PioTarget::IgnoredSave)
                        && sram_word(address, sram.len()).is_some()
            }
            Some(ParallelSave::Flash(flash)) => {
                flash.array_tail_word(address)
                    || matches!(transfer.target, PioTarget::IgnoredSave)
                        && Self::save_window_word(address)
            }
        };
        let consumes_drive_latch = boards.disk_drive.is_some() && DiskDrive::decodes(address);
        if Self::cartridge_pio_word(address) || consumes_save_latch || consumes_drive_latch {
            // PBA1 also sees ERROR when a ROM load drains a posted ROM write.
            if rom && matches!(transfer.target, PioTarget::Rom) {
                self.error = true;
            }
            self.finish_pio_write(transfer, save, boards);
            return Some(transfer.word);
        }
        None
    }

    fn finish_pio_write(
        &mut self,
        transfer: PioWrite,
        save: Option<&mut ParallelSave>,
        boards: DevelopmentBoards<'_>,
    ) {
        match transfer.target {
            PioTarget::Rom | PioTarget::IgnoredSave => {}
            PioTarget::Sram(address) => {
                let Some(ParallelSave::Sram(sram)) = save else {
                    unreachable!("accepted SRAM PIO must have a save board");
                };
                sram_word(address, sram.len())
                    .expect("validated SRAM PIO word")
                    .write(sram, &transfer.word.to_be_bytes());
            }
            PioTarget::IsViewer(address) => boards
                .is_viewer
                .expect("accepted IS-Viewer PIO must have the board")
                .write_word(address, transfer.word),
            PioTarget::Sc64(address) => boards
                .sc64
                .expect("accepted SummerCart64 PIO must have the board")
                .write_word(address, transfer.word),
            PioTarget::DiskDrive(address) => boards
                .disk_drive
                .expect("accepted 64DD PIO must have the drive")
                .write_word(address, transfer.word, transfer.end()),
        }
        self.pio_write = None;
    }

    /// Only an idle bus accepts a new PIO word.
    pub(crate) fn latch_pio(&mut self, address: PhysicalAddress, word: u32) -> bool {
        if !self.dma_idle() || self.pio_write.is_some() {
            return false;
        }
        self.cart = (address.0 + 4) & !1;
        self.bus_latch = word;
        true
    }

    /// Two halfwords starting at the bus address, even for a subword load.
    /// Round the whole transfer up to PClocks, as for a programmed write.
    pub(crate) fn rom_read_ticks(&self, address: PhysicalAddress) -> u32 {
        Self::transfer_half_ticks(&self.domains, address.0, 4, true).div_ceil(2) as u32
    }

    pub(crate) fn read_open_word(&mut self, address: PhysicalAddress) -> u32 {
        // With no selected device the address latch supplies both halfwords.
        let latched = u32::from(address.0 as u16);
        let word = (latched << 16) | latched;
        self.latch_pio(address, word);
        word
    }

    pub(crate) fn read_sram_word(&mut self, address: PhysicalAddress, sram: &[u8]) -> Option<u32> {
        if !self.dma_idle() || self.pio_write.is_some() {
            return None;
        }
        if Self::linear_sram_open_word(address, sram.len()) {
            return Some(self.read_open_word(address));
        }
        let span = sram_word(address, sram.len())?;
        let mut word = [0; 4];
        span.read(sram, &mut word);
        let word = u32::from_be_bytes(word);
        self.latch_pio(address, word);
        Some(word)
    }

    fn offset(physical: PhysicalAddress) -> Option<u32> {
        let address = physical.0;
        if !(0x0460_0000..=0x046f_ffff).contains(&address) || !address.is_multiple_of(4) {
            return None;
        }
        // N64brew Memory Map rev. 5763 mirrors the 64-byte register unit.
        Some(address & 0x3f)
    }

    /// The measured nominal read-service class: address, status and timing
    /// registers. Keep length, latch and unavailable words at the old cost.
    pub(crate) fn has_nominal_read_service(&self, physical: PhysicalAddress) -> bool {
        matches!(
            Self::offset(physical),
            Some(0x00 | 0x04 | 0x10 | 0x14..=0x30)
        ) && self.read_word(physical).is_some()
    }

    pub(crate) fn read_word(&self, physical: PhysicalAddress) -> Option<u32> {
        match Self::offset(physical)? {
            0x00 if self
                .pending
                .is_none_or(|transfer| transfer.kind == DmaKind::RomToRdram) =>
            {
                Some(self.dram)
            }
            0x04 if self.pending.is_none() => Some(self.cart),
            0x08 if self.pending.is_none() => Some(0x7f),
            0x0c if self.pending.is_none() => Some(u32::from(self.write_length)),
            0x10 => Some(
                u32::from(self.pending.is_some())
                    | (u32::from(self.pio_write.is_some()) << 1)
                    | (u32::from(self.error) << 2)
                    | (u32::from(self.interrupt) << 3),
            ),
            0x34 | 0x38 => Some(self.bus_latch),
            offset @ 0x14..=0x30 => Some(u32::from(self.domains[((offset - 0x14) / 4) as usize])),
            _ => None,
        }
    }

    pub(crate) fn write_word(
        &mut self,
        physical: PhysicalAddress,
        word: u32,
        time: GuestTime,
        layout: RdramMap,
        bus: CartridgeBus<'_>,
    ) -> bool {
        let CartridgeBus {
            rom: cartridge,
            save,
            has_is_viewer,
            sc64,
            disk_drive,
        } = bus;
        // While this latch owns the bus even a write inside the chip
        // (including the command port) cannot reach the device.
        if self
            .pio_write
            .is_some_and(|w| matches!(w.target, PioTarget::IgnoredSave))
            && Self::save_window_word(physical)
        {
            return true;
        }
        let target = if Self::sram_pio_word(physical, save) {
            Some(PioTarget::Sram(physical))
        } else if Self::ignored_save_pio_word(physical, save) {
            Some(PioTarget::IgnoredSave)
        } else if has_is_viewer && IsViewer::contains(physical) {
            Some(PioTarget::IsViewer(physical))
        } else if sc64.is_some_and(|board| board.decodes_write(physical)) {
            Some(PioTarget::Sc64(physical))
        } else if disk_drive.is_some() && DiskDrive::decodes(physical) {
            Some(PioTarget::DiskDrive(physical))
        } else {
            Self::cartridge_pio_word(physical).then_some(PioTarget::Rom)
        };
        if let Some(target) = target {
            if self.pending.is_some() {
                return false;
            }
            if self.pio_write.is_none() {
                // The board's ROM is modeled read-only: a store it would
                // write to SDRAM, or one outside its modeled registers,
                // stops before any effect.
                let modeled = match (target, sc64) {
                    (PioTarget::Sc64(address), Some(board)) => board.accepts_write(address, word),
                    (PioTarget::Rom, Some(board)) => {
                        !board.rom_writable()
                            || !(CARTRIDGE_ROM_BASE..crate::sc64::SDRAM_END).contains(&physical.0)
                    }
                    _ => true,
                };
                if !modeled {
                    return false;
                }
                self.latch_pio(physical, word);
                self.pio_write = Some(PioWrite {
                    target,
                    word,
                    start: time,
                    half_ticks: Self::transfer_half_ticks(&self.domains, physical.0, 4, true),
                });
            }
            return true;
        }
        let Some(offset @ (0x00 | 0x04 | 0x08 | 0x0c | 0x10 | 0x14..=0x30)) =
            Self::offset(physical)
        else {
            return false;
        };
        let sc64_buffer = sc64.is_some_and(|board| board.decodes_read(PhysicalAddress(self.cart)));
        let sc64_sdram = offset == 0x08
            && sc64.is_some_and(|board| {
                let image_end = cartridge.map_or(CARTRIDGE_ROM_BASE, |rom| {
                    CARTRIDGE_ROM_BASE + rom.rom().len() as u32
                });
                let limit = if has_is_viewer {
                    IS_VIEWER_BASE
                } else {
                    crate::sc64::SDRAM_END
                };
                board.sdram_dma_span(self.cart, (word & 0x00ff_ffff) + 1, image_end, limit)
            });
        let drive_window = disk_drive.is_some() && DiskDrive::decodes_span(self.cart, 2);
        let open_bus_end =
            Self::open_bus_window_end(self.cart, save.is_some(), disk_drive.is_some())
                .or_else(|| {
                    // A DMA requests halfwords, including the last halfword where a
                    // complete PIO word would extend past the modeled PI aperture.
                    if !(UPPER_PI_START..UPPER_PI_END).contains(&self.cart) {
                        return None;
                    }
                    // An attached SummerCart64 decodes part of this space, where
                    // open-bus transfers would diverge.
                    match sc64
                        .and_then(|board| board.decoded_window_start(self.cart, offset == 0x08))
                    {
                        Some(start) if self.cart >= start => None,
                        Some(start) => Some(start),
                        None => Some(UPPER_PI_END),
                    }
                })
                .or_else(|| {
                    // No device takes RDRAM data past the image either. A SummerCart64
                    // could, so its guests' writes there stay unanswered.
                    (offset == 0x0c || offset == 0x08 && sc64.is_none())
                        .then(|| {
                            Self::unpopulated_rom_window_end(
                                PhysicalAddress(self.cart),
                                cartridge,
                                has_is_viewer,
                            )
                        })
                        .flatten()
                });
        if offset == 0x08
            && save.is_none()
            && open_bus_end.is_none()
            && !sc64_buffer
            && !sc64_sdram
            && !drive_window
            && self.pio_write.is_none()
        {
            return false;
        }
        if (self.pending.is_some() || self.pio_write.is_some()) && offset != 0x10 {
            self.error = true;
            return true;
        }
        match offset {
            0x00 => self.dram = word & 0x00ff_fffe,
            0x04 => self.cart = word & !1,
            0x08 | 0x0c => {
                let length = (word & 0x00ff_ffff) + 1;
                let kind = match (offset, save) {
                    (0x08, _) if drive_window => DmaKind::RdramToDiskDrive,
                    (_, _) if drive_window => DmaKind::DiskDriveToRdram,
                    (0x08, _) if sc64_buffer => DmaKind::RdramToSc64,
                    (_, _) if sc64_buffer => DmaKind::Sc64ToRdram,
                    (0x08, _) if sc64_sdram => DmaKind::RdramToSc64Sdram,
                    (0x08, _) if open_bus_end.is_some() => DmaKind::RdramToOpenBus,
                    (0x08, Some(ParallelSave::Sram(_))) => DmaKind::RdramToSram,
                    (0x08, Some(ParallelSave::Flash(_))) => DmaKind::RdramToFlash,
                    (_, Some(ParallelSave::Sram(sram)))
                        if sram_span(self.cart, 2, sram.len(), 0).is_some() =>
                    {
                        DmaKind::SramToRdram
                    }
                    (_, Some(ParallelSave::Flash(flash))) if Flash::offset(self.cart).is_some() => {
                        let page_bytes = 1 << (self.domains[6] + 2);
                        let Some(read) =
                            flash.plan_read_dma(self.cart, length as usize, page_bytes)
                        else {
                            return false;
                        };
                        DmaKind::FlashToRdram(read)
                    }
                    (0x0c, _) if open_bus_end.is_some() => DmaKind::OpenBusToRdram,
                    _ => DmaKind::RomToRdram,
                };
                let valid_cartridge_range = match (kind, save) {
                    (DmaKind::RomToRdram, _) => cartridge.is_some_and(|cartridge| {
                        let span = length.next_multiple_of(2);
                        cartridge
                            .read_bytes(PhysicalAddress(self.cart), span as usize)
                            .is_some()
                            || rom_end(cartridge).is_some_and(|rom_end| {
                                let end = self.cart.checked_add(span);
                                // Starting in the image and running past it
                                // into one unpopulated region.
                                cartridge
                                    .read_bytes(PhysicalAddress(self.cart), 2)
                                    .is_some()
                                    && Self::unpopulated_rom_window_end(
                                        PhysicalAddress(rom_end),
                                        Some(cartridge),
                                        has_is_viewer,
                                    )
                                    .is_some_and(
                                        |window_end| end.is_some_and(|end| end <= window_end),
                                    )
                            })
                    }),
                    (
                        DmaKind::SramToRdram | DmaKind::RdramToSram,
                        Some(ParallelSave::Sram(sram)),
                    ) => sram_span(
                        self.cart,
                        length as usize,
                        sram.len(),
                        u32::from(self.domains[6]) + 2,
                    )
                    .is_some(),
                    (DmaKind::FlashToRdram(_), _) => true, // planned above
                    (DmaKind::RdramToFlash, Some(ParallelSave::Flash(flash))) => {
                        flash.can_write_dma(self.cart, length as usize)
                    }
                    (DmaKind::Sc64ToRdram | DmaKind::RdramToSc64, _) => {
                        Sc64::buffer_span(self.cart, length)
                    }
                    // Checked with the board above.
                    (DmaKind::RdramToSc64Sdram, _) => true,
                    (DmaKind::DiskDriveToRdram | DmaKind::RdramToDiskDrive, _) => {
                        DiskDrive::dma_span(
                            self.cart,
                            length.next_multiple_of(2),
                            kind == DmaKind::RdramToDiskDrive,
                        )
                    }
                    (DmaKind::OpenBusToRdram | DmaKind::RdramToOpenBus, _) => open_bus_end
                        .is_some_and(|end| self.cart + length.next_multiple_of(2) <= end),
                    _ => unreachable!("PI transfer retains its selected save device"),
                };
                // The PI's RDRAM buffer handling does not depend on the
                // domain (pinned ares `PI::dmaWrite`), so an SRAM or FlashRAM
                // read to unaligned RDRAM drops the same trailing bytes as a
                // ROM read. No hardware capture covers this for either save.
                // RDRAM-to-SRAM and RDRAM-to-FlashRAM transfers read each
                // halfword from the next RDRAM address, as the pinned ares
                // and Mupen64Plus do, so they accept halfword-aligned RDRAM;
                // a retail game sends a FlashRAM page from RDRAM low bits
                // 0b100. RDRAM-to-open-bus, RDRAM-to-SC64 and RDRAM-to-64DD
                // transfers stay limited to eight-byte-aligned RDRAM.
                // Every save and RDRAM-to-cartridge transfer needs an even
                // length.
                let qualified_shape = match kind {
                    DmaKind::RomToRdram
                    | DmaKind::OpenBusToRdram
                    | DmaKind::Sc64ToRdram
                    | DmaKind::DiskDriveToRdram => true,
                    DmaKind::SramToRdram
                    | DmaKind::RdramToSram
                    | DmaKind::FlashToRdram(_)
                    | DmaKind::RdramToFlash => length.is_multiple_of(2),
                    _ => self.dram.is_multiple_of(8) && length.is_multiple_of(2),
                };
                let buffer = kind.plan(length, self.dram, BUFFER_BYTES, true);
                let rdram_end = if kind.reads_rdram() {
                    self.dram + length
                } else {
                    buffer.destination_end(self.dram, length)
                };
                // The model does not serve SummerCart64 SDRAM the guest wrote.
                let reads_written_sdram =
                    matches!(kind, DmaKind::RomToRdram | DmaKind::OpenBusToRdram)
                        && sc64.is_some_and(|board| {
                            board
                                .reads_written_sdram(self.cart, length.next_multiple_of(2) as usize)
                        });
                if !qualified_shape
                    || !layout.serves_pi_dma(self.dram, rdram_end)
                    || !valid_cartridge_range
                    || reads_written_sdram
                {
                    return false;
                }
                let mut transfer = Dma {
                    kind,
                    remaining: length,
                    buffer,
                    start: time,
                    half_ticks: 0,
                    open_bus_latch: self.cart as u16,
                };
                transfer.schedule_buffer(self.dram, self.cart, &self.domains, true);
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

    /// Whether `advance` at `time` would change any state. Skipping it
    /// otherwise is exact.
    pub(crate) fn due(&self, time: GuestTime, save: Option<&ParallelSave>) -> bool {
        let elapsed = |start: GuestTime, half_ticks: u64| {
            time.ticks() - start.ticks() >= half_ticks.div_ceil(2)
        };
        matches!(save, Some(ParallelSave::Flash(flash)) if flash.due(time))
            || self
                .pio_write
                .is_some_and(|write| elapsed(write.start, write.half_ticks))
            || self
                .pending
                .is_some_and(|dma| elapsed(dma.start, dma.half_ticks))
    }

    /// The earliest tick at which [`Self::due`] becomes true while no
    /// register access intervenes, if any.
    pub(crate) fn next_due(&self, save: Option<&ParallelSave>) -> Option<u64> {
        let finish = |start: GuestTime, half_ticks: u64| {
            start.ticks().saturating_add(half_ticks.div_ceil(2))
        };
        [
            match save {
                Some(ParallelSave::Flash(flash)) => flash.next_due(),
                _ => None,
            },
            self.pio_write
                .map(|write| finish(write.start, write.half_ticks)),
            self.pending.map(|dma| finish(dma.start, dma.half_ticks)),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// Returns the RDRAM bytes a ROM transfer buffer wrote and the
    /// cartridge address of the first, for the code record.
    pub(crate) fn advance(
        &mut self,
        time: GuestTime,
        ram: crate::hidden_rdram::Rdram<'_>,
        cartridge: Option<&CartridgeImage>,
        mut save: Option<&mut ParallelSave>,
        boards: DevelopmentBoards<'_>,
        layout: RdramMap,
    ) -> Option<(Range<usize>, u32)> {
        // Advancing is a no-op unless due. `advance_tick` also checks `due` first
        // to avoid the RDRAM decode, so this is the one guard for both.
        if !self.due(time, save.as_deref()) {
            return None;
        }
        if let Some(ParallelSave::Flash(flash)) = save.as_deref_mut() {
            flash.advance(time);
        }
        let DevelopmentBoards {
            is_viewer,
            mut sc64,
            mut disk_drive,
        } = boards;
        if let Some(transfer) = self.pio_write
            && time.ticks() - transfer.start.ticks() >= transfer.half_ticks.div_ceil(2)
        {
            self.finish_pio_write(
                transfer,
                save.as_deref_mut(),
                DevelopmentBoards {
                    is_viewer,
                    sc64: sc64.as_deref_mut(),
                    disk_drive: disk_drive.as_deref_mut(),
                },
            );
        }
        let mut transfer = self.pending?;
        if time.ticks() - transfer.start.ticks() < transfer.half_ticks.div_ceil(2) {
            return None;
        }

        let crate::hidden_rdram::Rdram {
            data: ram, hidden, ..
        } = ram;
        let length = transfer.buffer.published as usize;
        let mut buffer = [0; BUFFER_BYTES as usize];
        let range = layout.range(PhysicalAddress(self.dram), length);
        let to_rdram = !transfer.kind.reads_rdram();
        let written = range.clone().filter(|_| to_rdram);
        let ram_bytes = if !to_rdram {
            let bytes = &mut buffer[..length];
            if let Some(range) = range {
                layout.copy_read(ram, range, bytes);
            }
            bytes
        } else {
            range.map_or(&mut buffer[..length], |range| &mut ram[range])
        };
        // DMA strobes halfwords. The last strobe can be past the bytes
        // published to RDRAM, even for a buffer that publishes nothing.
        let last_half = |bytes: &[u8]| {
            let end = bytes.len();
            u16::from_be_bytes([bytes[end - 2], bytes[end - 1]])
        };
        let last = match (transfer.kind, save) {
            (DmaKind::RomToRdram, _) => {
                let cartridge = cartridge.expect("a pending ROM transfer has the cartridge");
                let fetched = transfer.buffer.fetched as usize;
                if let Some(bytes) = cartridge.read_bytes(PhysicalAddress(self.cart), fetched) {
                    ram_bytes.copy_from_slice(&bytes[..length]);
                    last_half(bytes)
                } else {
                    let pgs = self.domains[Self::domain_start(self.cart) + 2];
                    let bytes = rom_straddle(cartridge, self.cart, fetched, pgs)
                        .expect("validated PI ROM source");
                    ram_bytes.copy_from_slice(&bytes[..length]);
                    last_half(&bytes)
                }
            }
            (DmaKind::SramToRdram | DmaKind::RdramToSram, Some(ParallelSave::Sram(sram))) => {
                // Validated for the whole request when it was issued.
                let span =
                    sram_span(self.cart, length, sram.len(), 0).expect("validated PI SRAM range");
                if transfer.kind == DmaKind::SramToRdram {
                    span.read(sram, ram_bytes);
                    let mut half = [0; 2];
                    sram_span(self.cart + transfer.buffer.fetched - 2, 2, sram.len(), 0)
                        .expect("validated PI SRAM tail")
                        .read(sram, &mut half);
                    u16::from_be_bytes(half)
                } else {
                    span.write(sram, ram_bytes);
                    last_half(ram_bytes)
                }
            }
            (DmaKind::FlashToRdram(read), Some(ParallelSave::Flash(flash))) => {
                let mut fetched = [0; BUFFER_BYTES as usize];
                let bytes = &mut fetched[..transfer.buffer.fetched as usize];
                flash.read_dma(read, self.cart, 1 << (self.domains[6] + 2), bytes);
                ram_bytes.copy_from_slice(&bytes[..length]);
                last_half(bytes)
            }
            (DmaKind::RdramToFlash, Some(ParallelSave::Flash(flash))) => {
                flash.write_dma(self.cart, ram_bytes);
                last_half(ram_bytes)
            }
            (DmaKind::OpenBusToRdram, _) => {
                let pgs = self.domains[Self::domain_start(self.cart) + 2];
                let page_mask = (1 << (pgs + 2)) - 1;
                let latched_address = |address: u32| {
                    let page_start = address & !page_mask;
                    if page_start >= self.cart {
                        page_start as u16
                    } else {
                        transfer.open_bus_latch
                    }
                };
                for (index, halfword) in ram_bytes.chunks_mut(2).enumerate() {
                    let address = self.cart + index as u32 * 2;
                    let bytes = latched_address(address).to_be_bytes();
                    halfword.copy_from_slice(&bytes[..halfword.len()]);
                }
                // The PI can fetch halfwords that its RDRAM buffer discards.
                let last_fetched = self.cart + transfer.buffer.fetched - 2;
                transfer.open_bus_latch = latched_address(last_fetched);
                transfer.open_bus_latch
            }
            (DmaKind::RdramToOpenBus, _) => last_half(ram_bytes),
            (DmaKind::Sc64ToRdram, _) => {
                let bytes = sc64
                    .as_deref()
                    .expect("a pending buffer transfer has the board")
                    .buffer_bytes(self.cart, transfer.buffer.fetched as usize);
                ram_bytes.copy_from_slice(&bytes[..length]);
                last_half(bytes)
            }
            (DmaKind::RdramToSc64, _) => {
                sc64.expect("a pending buffer transfer has the board")
                    .write_buffer(self.cart, ram_bytes);
                last_half(ram_bytes)
            }
            (DmaKind::RdramToSc64Sdram, _) => {
                sc64.expect("a pending SDRAM transfer has the board")
                    .write_sdram(self.cart, ram_bytes);
                last_half(ram_bytes)
            }
            (DmaKind::DiskDriveToRdram, _) => {
                let bytes = disk_drive
                    .as_deref()
                    .expect("a pending 64DD transfer has the drive")
                    .dma_bytes(self.cart, transfer.buffer.fetched as usize);
                ram_bytes.copy_from_slice(&bytes[..length]);
                last_half(bytes)
            }
            (DmaKind::RdramToDiskDrive, _) => {
                disk_drive
                    .expect("a pending 64DD transfer has the drive")
                    .write_dma(self.cart, ram_bytes);
                last_half(ram_bytes)
            }
            _ => unreachable!("pending PI transfer retains its selected cartridge device"),
        };
        self.bus_latch = u32::from(last) * 0x0001_0001;
        let from_rom = written
            .clone()
            .filter(|_| transfer.kind == DmaKind::RomToRdram)
            .map(|range| (range, self.cart));
        if let Some(range) = written {
            crate::hidden_rdram::bytewise(hidden, ram, range);
        }
        let capacity = next_buffer_capacity(self.dram);
        let misalignment = self.dram & 7;
        self.dram = transfer.buffer.next_dram(self.dram);
        self.cart += transfer.buffer.fetched;
        transfer.remaining = transfer.remaining.saturating_sub(transfer.buffer.fetched);
        if transfer.remaining == 0 {
            if to_rdram {
                self.write_length = if transfer.buffer.fetched <= 8 {
                    0x7f - misalignment as u8
                } else {
                    0x7f
                };
            }
            self.interrupt = true;
            self.pending = None;
        } else {
            transfer.buffer = transfer
                .kind
                .plan(transfer.remaining, self.dram, capacity, false);
            transfer.schedule_buffer(self.dram, self.cart, &self.domains, false);
            self.pending = Some(transfer);
        }
        from_rom
    }

    pub(crate) fn hash_state(&self, hash: &mut Sha256) {
        if self.bus_latch != 0 {
            hash.update(b"PIBL");
            hash.update(self.bus_latch.to_be_bytes());
        }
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
                hash.update([1, transfer.kind.tag()]);
                hash.update(transfer.remaining.to_be_bytes());
                hash.update(transfer.buffer.fetched.to_be_bytes());
                hash.update(transfer.buffer.published.to_be_bytes());
                hash.update(transfer.start.ticks().to_be_bytes());
                hash.update(transfer.half_ticks.to_be_bytes());
                if transfer.kind == DmaKind::OpenBusToRdram {
                    hash.update(transfer.open_bus_latch.to_be_bytes());
                }
                if let DmaKind::FlashToRdram(FlashRead::Wrapping { first_region }) = transfer.kind {
                    hash.update([first_region]);
                }
                if let DmaKind::FlashToRdram(FlashRead::WordIndexed { start }) = transfer.kind {
                    hash.update(start.to_be_bytes());
                }
            }
            None => hash.update([0]),
        }
        if let Some(transfer) = self.pio_write {
            match transfer.target {
                PioTarget::Rom => hash.update(b"PIPW\0"),
                PioTarget::IgnoredSave => hash.update(b"PIEW\0"),
                PioTarget::Sram(address) => {
                    hash.update(b"PISW\0");
                    hash.update(address.0.to_be_bytes());
                }
                PioTarget::IsViewer(address) => {
                    hash.update(b"PIIW\0");
                    hash.update(address.0.to_be_bytes());
                }
                PioTarget::Sc64(address) => {
                    hash.update(b"PI6W\0");
                    hash.update(address.0.to_be_bytes());
                }
                PioTarget::DiskDrive(address) => {
                    hash.update(b"PIDW\0");
                    hash.update(address.0.to_be_bytes());
                }
            }
            hash.update(transfer.word.to_be_bytes());
            hash.update(transfer.start.ticks().to_be_bytes());
            hash.update(transfer.half_ticks.to_be_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pi_fingerprint_distinguishes_data_at_the_same_cursor() {
        let digest = |word| {
            let mut pi = Pi::default();
            pi.latch_pio(PhysicalAddress(0x1000_0000), word);
            let mut hash = Sha256::new();
            pi.hash_state(&mut hash);
            hash.finalize()
        };
        assert_ne!(digest(0x1234_5678), digest(0x1234_5679));
    }

    #[test]
    fn pending_flash_selection_is_part_of_the_pi_fingerprint() {
        let digest = |first_region| {
            let mut pi = Pi::default();
            pi.write_domain_field(6, 15);
            pi.cart = 0x0801_0080;
            pi.pending = Some(Dma {
                kind: DmaKind::FlashToRdram(FlashRead::Wrapping { first_region }),
                remaining: 8,
                buffer: DmaBuffer::plan(8, 0, BUFFER_BYTES, false),
                start: GuestTime::from_ticks(10),
                half_ticks: 150,
                open_bus_latch: 0,
            });
            let mut hash = Sha256::new();
            pi.hash_state(&mut hash);
            hash.finalize()
        };
        assert_ne!(digest(0), digest(1));
    }

    #[test]
    fn pending_open_bus_latch_is_part_of_the_pi_fingerprint() {
        let transfer = Dma {
            kind: DmaKind::OpenBusToRdram,
            remaining: 10,
            buffer: DmaBuffer::plan(10, 0x800, BUFFER_BYTES, false),
            start: GuestTime::from_ticks(10),
            half_ticks: 150,
            open_bus_latch: 0x1300,
        };
        let original = Pi {
            pending: Some(transfer),
            dram: 0x800,
            cart: 0x0800_1302,
            ..Pi::default()
        };
        let changed = Pi {
            pending: Some(Dma {
                open_bus_latch: 0x12fe,
                ..transfer
            }),
            ..original
        };

        let mut original_hash = Sha256::new();
        let mut changed_hash = Sha256::new();
        original.hash_state(&mut original_hash);
        changed.hash_state(&mut changed_hash);
        assert_ne!(original_hash.finalize(), changed_hash.finalize());
    }
}
