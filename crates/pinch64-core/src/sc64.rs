// SPDX-License-Identifier: GPL-3.0-or-later

//! Optional SummerCart64 guest interface with a virtual SD card.
//!
//! The model follows the pinned SummerCart64 firmware 2.20.2 sources: the
//! register file in `fw/rtl/n64/n64_cfg.sv`, the PI decoder in
//! `fw/rtl/n64/n64_pi.sv` and the command handlers in
//! `sw/controller/src/cfg.c` and `sd.c`. At power-on the board decodes no
//! guest window except its register file, which accepts only the KEY
//! sequence. Unlocking maps the 8 KiB data buffer at `0x1FFE0000` and the
//! register file at `0x1FFF0000`. A command runs when the guest writes the
//! command halfword. The firmware's microcontroller finishes it after a delay
//! that depends on the command and the card; this model finishes it at that
//! halfword write, so `CMD_BUSY` never reads as set. That is a comparator
//! choice, not a timing claim.
//!
//! The SD card is a read-only host image plus a machine-owned record of
//! written sectors. Commands and windows outside the modeled subset are
//! refused before any effect, so the CPU stops at the store or load.
//!
//! The USB port has a virtual host attached that takes each packet the
//! moment the firmware sends it and never sends anything back, so
//! USB_WRITE_STATUS always reads idle and USB_READ_STATUS reads no data.
//! USB_WRITE sends from the data buffer or from SDRAM the guest wrote by PI
//! DMA with ROM writes enabled. SDRAM is modeled only past the cartridge
//! image: writes over the image, and guest reads of written SDRAM, stop.
//! The sent packets are a host stream, like IS-Viewer text: snapshots,
//! restores and the state digest leave them out.

use crate::PhysicalAddress;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fmt, sync::Arc};

pub(crate) const SHADOW_BASE: u32 = 0x1ffc_0000;
pub(crate) const BUFFER_BASE: u32 = 0x1ffe_0000;
const REGISTER_BASE: u32 = 0x1fff_0000;
const WINDOW_END: u32 = 0x2000_0000;
/// The data buffer's address inside the board's memory map.
const BUFFER_INTERNAL_BASE: u32 = 0x0500_0000;
pub(crate) const BUFFER_BYTES: usize = 0x2000;
/// Past the data buffer the window holds the board's EEPROM, 64DD and
/// FlashRAM buffers up to this offset, then reads zero.
const RESERVED_END: usize = 0x2c80;
pub(crate) const SECTOR_BYTES: usize = 512;
const IDENTIFIER: u32 = u32::from_be_bytes(*b"SCv2");
/// Firmware 2.20.2: major and minor, then the revision.
const VERSION: [u32; 2] = [(2 << 16) | 20, 2];
const UNLOCK_SEQUENCE: [u16; 4] = [0x5f55, 0x4e4c, 0x4f43, 0x4b5f];
/// `CFG_SCR_ROM_WRITE_ENABLED`, which CONFIG_GET returns unshifted.
const ROM_WRITE_BIT: u32 = 1 << 2;
/// The largest sector count SD_READ and SD_WRITE accept, exclusive.
const SECTOR_COUNT_LIMIT: u32 = 0x80_0000;
/// The 64 MiB of SDRAM the board serves as cartridge ROM.
pub(crate) const SDRAM_BASE: u32 = 0x1000_0000;
pub(crate) const SDRAM_END: u32 = 0x1400_0000;
const SDRAM_PAGE_BYTES: usize = 0x1000;
/// Undrained USB packet bytes kept before later packets are dropped.
const PENDING_USB_MAX_BYTES: usize = 1 << 20;
/// What each kept packet counts beyond its bytes, so that many tiny
/// packets stay bounded too.
const PACKET_OVERHEAD_BYTES: usize = 64;

/// Register halfwords, in `n64_cfg.sv` order.
const STATUS: usize = 0;
const COMMAND: usize = 1;
const DATA0_HIGH: usize = 2;
const DATA1_LOW: usize = 5;
const IDENTIFIER_HIGH: usize = 6;
const IDENTIFIER_LOW: usize = 7;
const KEY_HIGH: usize = 8;
const KEY_LOW: usize = 9;
const IRQ_HIGH: usize = 10;
const IRQ_LOW: usize = 11;
const AUX_HIGH: usize = 12;
const AUX_LOW: usize = 13;

/// `error_type_t` in the controller's `cfg.c`.
const CONFIG_ERROR: u32 = 1;
const CARD_ERROR: u32 = 2;
/// `cfg_error_t`.
const UNKNOWN_COMMAND: u32 = 1;
const CONFIG_INVALID_ADDRESS: u32 = 3;
const INVALID_ID: u32 = 4;
/// `sd_error_t`.
const NO_CARD: u32 = 1;
const NOT_INITIALIZED: u32 = 2;
const INVALID_ARGUMENT: u32 = 3;
const INVALID_ADDRESS: u32 = 4;
const INVALID_OPERATION: u32 = 5;
const LOCKED: u32 = 30;

/// A host disk image for the virtual SD card. The core reads it and never
/// changes it; guest writes are kept as sectors in the machine.
#[derive(Clone)]
pub struct SdCardImage {
    bytes: Arc<[u8]>,
    sha256: [u8; 32],
}

/// Rejection of an SD card image.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SdCardImageError {
    /// The image holds no sector.
    Empty,
    /// The length is not a whole number of 512-byte sectors.
    PartialSector,
    /// The image has more sectors than a 32-bit sector number reaches.
    TooLarge,
}

impl fmt::Display for SdCardImageError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Empty => "the SD card image is empty",
            Self::PartialSector => "the SD card image is not a whole number of 512-byte sectors",
            Self::TooLarge => "the SD card image has more than 2^32 sectors",
        })
    }
}

impl std::error::Error for SdCardImageError {}

impl SdCardImage {
    /// Validate a raw disk image of whole 512-byte sectors.
    pub fn new(bytes: Arc<[u8]>) -> Result<Self, SdCardImageError> {
        if bytes.is_empty() {
            return Err(SdCardImageError::Empty);
        }
        if !bytes.len().is_multiple_of(SECTOR_BYTES) {
            return Err(SdCardImageError::PartialSector);
        }
        if u32::try_from(bytes.len() / SECTOR_BYTES).is_err() {
            return Err(SdCardImageError::TooLarge);
        }
        let sha256 = Sha256::digest(&bytes).into();
        Ok(Self { bytes, sha256 })
    }

    /// The number of 512-byte sectors.
    pub fn sectors(&self) -> u32 {
        (self.bytes.len() / SECTOR_BYTES) as u32
    }

    /// The SHA-256 of the image bytes, which names the card in snapshots.
    pub fn sha256(&self) -> [u8; 32] {
        self.sha256
    }

    /// The image bytes as mounted.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

impl fmt::Debug for SdCardImage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SdCardImage")
            .field("sectors", &self.sectors())
            .finish_non_exhaustive()
    }
}

/// One packet the guest sent to the USB host with USB_WRITE.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Sc64UsbPacket {
    /// The top byte of the USB_WRITE length argument. UNFLoader and
    /// libdragon use 1 for text.
    pub datatype: u8,
    /// The packet's bytes as read from the board's memory.
    pub bytes: Vec<u8>,
}

/// USB packets the guest sent since the last drain.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Sc64UsbOutput {
    /// Whole packets, in the order the guest sent them.
    pub packets: Vec<Sc64UsbPacket>,
    /// Packets discarded because the pending output reached its capacity.
    /// The kept packets are then the start of what the guest sent.
    pub dropped: u64,
}

/// Undrained USB output and the bytes it holds.
#[derive(Clone, Default)]
struct PendingUsb {
    output: Sc64UsbOutput,
    /// Payload bytes plus `PACKET_OVERHEAD_BYTES` for each kept packet.
    bytes: usize,
}

impl PendingUsb {
    fn push(&mut self, packet: Sc64UsbPacket) {
        let cost = packet.bytes.len() + PACKET_OVERHEAD_BYTES;
        if self.output.dropped != 0 || self.bytes + cost > PENDING_USB_MAX_BYTES {
            self.output.dropped += 1;
        } else {
            self.bytes += cost;
            self.output.packets.push(packet);
        }
    }
}

/// Rejection when attaching the SummerCart64 board.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Sc64AttachError {
    /// The machine has no cartridge profile.
    NoCartridge,
    /// Guest execution already started; the board is a launch choice.
    NotCold,
    /// The machine already has a board.
    AlreadyAttached,
}

impl fmt::Display for Sc64AttachError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::NoCartridge => "the machine has no cartridge",
            Self::NotCold => "guest execution has already started",
            Self::AlreadyAttached => "a SummerCart64 board is already attached",
        })
    }
}

impl std::error::Error for Sc64AttachError {}

/// Sectors the guest wrote to an SD card that differ from its image, each
/// whole as last written. The image itself never changes; a host keeps
/// these beside it to resume the card in a later session.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SdCardWrites {
    sectors: BTreeMap<u32, Box<[u8; SECTOR_BYTES]>>,
}

/// The first bytes of an [`SdCardWrites`] file, with its format version.
const WRITES_MAGIC: [u8; 8] = *b"P64SDW\x00\x01";
/// The magic, the image's SHA-256 and the sector count.
const WRITES_HEADER_BYTES: usize = 8 + 32 + 4;
/// A sector's number and its bytes.
const WRITES_ENTRY_BYTES: usize = 4 + SECTOR_BYTES;

/// Rejection of an [`SdCardWrites`] file.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SdCardWritesError {
    /// The bytes are not an SD card writes file of this version, or are
    /// cut short, repeat a sector or hold sectors the card does not have.
    Format,
    /// The file holds writes to another card image.
    OtherCard,
}

impl fmt::Display for SdCardWritesError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Format => "not a Pinch64 SD card writes file",
            Self::OtherCard => "the file holds writes to another SD card image",
        })
    }
}

impl std::error::Error for SdCardWritesError {}

impl SdCardWrites {
    /// How many sectors differ from the image.
    pub fn len(&self) -> usize {
        self.sectors.len()
    }

    /// Whether no sector differs from the image.
    pub fn is_empty(&self) -> bool {
        self.sectors.is_empty()
    }

    /// The written sectors by ascending sector number.
    pub fn sectors(&self) -> impl Iterator<Item = (u32, &[u8; SECTOR_BYTES])> {
        self.sectors
            .iter()
            .map(|(&sector, bytes)| (sector, &**bytes))
    }

    /// The size of a [`to_file`](Self::to_file) file for `card` with every
    /// sector written, the most a host needs to read.
    pub fn max_file_bytes(card: &SdCardImage) -> usize {
        WRITES_HEADER_BYTES + card.sectors() as usize * WRITES_ENTRY_BYTES
    }

    /// Whether these are the sectors the guest has written to the SD card
    /// in `machine`, compared without copying them.
    pub fn matches(&self, machine: &crate::Machine) -> bool {
        self.sectors().eq(machine.sd_card_written_sectors())
    }

    /// A file holding these writes to `card`: [`WRITES_MAGIC`], the
    /// image's SHA-256, the sector count as a big-endian `u32`, then each
    /// sector as its big-endian `u32` number and its 512 bytes, in order.
    pub fn to_file(&self, card: &SdCardImage) -> Vec<u8> {
        let mut bytes =
            Vec::with_capacity(WRITES_HEADER_BYTES + self.sectors.len() * WRITES_ENTRY_BYTES);
        bytes.extend(WRITES_MAGIC);
        bytes.extend(card.sha256);
        bytes.extend(
            u32::try_from(self.sectors.len())
                .expect("sector numbers are u32")
                .to_be_bytes(),
        );
        for (sector, data) in &self.sectors {
            bytes.extend(sector.to_be_bytes());
            bytes.extend(data.as_slice());
        }
        bytes
    }

    /// Read a file [`to_file`](Self::to_file) wrote for `card`.
    pub fn from_file(card: &SdCardImage, bytes: &[u8]) -> Result<Self, SdCardWritesError> {
        let rest = bytes
            .strip_prefix(&WRITES_MAGIC)
            .ok_or(SdCardWritesError::Format)?;
        let (sha256, rest) = rest
            .split_first_chunk::<32>()
            .ok_or(SdCardWritesError::Format)?;
        if *sha256 != card.sha256 {
            return Err(SdCardWritesError::OtherCard);
        }
        let (count, mut rest) = rest
            .split_first_chunk::<4>()
            .ok_or(SdCardWritesError::Format)?;
        let count = u32::from_be_bytes(*count);
        if count > card.sectors() {
            return Err(SdCardWritesError::Format);
        }
        let mut sectors = BTreeMap::new();
        for _ in 0..count {
            let (sector, after) = rest
                .split_first_chunk::<4>()
                .ok_or(SdCardWritesError::Format)?;
            let (data, after) = after
                .split_first_chunk::<SECTOR_BYTES>()
                .ok_or(SdCardWritesError::Format)?;
            let sector = u32::from_be_bytes(*sector);
            if sector >= card.sectors() || sectors.insert(sector, Box::new(*data)).is_some() {
                return Err(SdCardWritesError::Format);
            }
            rest = after;
        }
        if !rest.is_empty() {
            return Err(SdCardWritesError::Format);
        }
        Ok(Self { sectors })
    }
}

/// The inserted card and the firmware's view of it.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Card {
    /// Encoded snapshots name it by digest and take it from the decoding
    /// machine; in-memory snapshots carry it.
    #[serde(skip)]
    image: Option<SdCardImage>,
    sha256: [u8; 32],
    initialized: bool,
    /// The firmware's SD lock is held by the N64 side.
    locked: bool,
    byte_swap: bool,
    #[serde(with = "written_sectors")]
    written: BTreeMap<u32, Box<[u8; SECTOR_BYTES]>>,
}

impl Card {
    fn sectors(&self) -> u32 {
        self.image
            .as_ref()
            .expect("a live card has its image")
            .sectors()
    }

    fn read(&self, sector: u32, out: &mut [u8]) {
        if let Some(bytes) = self.written.get(&sector) {
            out.copy_from_slice(bytes.as_slice());
            return;
        }
        let start = sector as usize * SECTOR_BYTES;
        let image = self.image.as_ref().expect("a live card has its image");
        out.copy_from_slice(&image.bytes[start..start + SECTOR_BYTES]);
    }

    fn write(&mut self, sector: u32, bytes: &[u8]) {
        let image = self.image.as_ref().expect("a live card has its image");
        let start = sector as usize * SECTOR_BYTES;
        if image.bytes[start..start + SECTOR_BYTES] == *bytes {
            // Equal to the image again: nothing differs to keep.
            self.written.remove(&sector);
            return;
        }
        let mut sector_bytes = Box::new([0; SECTOR_BYTES]);
        sector_bytes.copy_from_slice(bytes);
        self.written.insert(sector, sector_bytes);
    }
}

mod written_sectors {
    use super::SECTOR_BYTES;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::collections::BTreeMap;

    #[derive(Serialize, Deserialize)]
    struct Sector(
        u32,
        #[serde(with = "crate::snapshot::bytes")] Box<[u8; SECTOR_BYTES]>,
    );

    pub(super) fn serialize<S: Serializer>(
        sectors: &BTreeMap<u32, Box<[u8; SECTOR_BYTES]>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(
            sectors
                .iter()
                .map(|(&sector, bytes)| Sector(sector, bytes.clone())),
        )
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<BTreeMap<u32, Box<[u8; SECTOR_BYTES]>>, D::Error> {
        let sectors: Vec<Sector> = Deserialize::deserialize(deserializer)?;
        Ok(sectors
            .into_iter()
            .map(|Sector(sector, bytes)| (sector, bytes))
            .collect())
    }
}

/// A 4 KiB SDRAM page with the bytes the guest wrote to it marked.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct SdramPage {
    #[serde(with = "crate::snapshot::bytes")]
    bytes: Box<[u8; SDRAM_PAGE_BYTES]>,
    /// One bit per byte, set where the guest wrote.
    #[serde(with = "crate::snapshot::bytes")]
    written: Box<[u8; SDRAM_PAGE_BYTES / 8]>,
}

impl SdramPage {
    fn new() -> Self {
        Self {
            bytes: Box::new([0; SDRAM_PAGE_BYTES]),
            written: Box::new([0; SDRAM_PAGE_BYTES / 8]),
        }
    }

    fn written(&self, offset: usize) -> bool {
        self.written[offset / 8] & (1 << (offset % 8)) != 0
    }
}

/// SDRAM the guest wrote, by page number from `SDRAM_BASE`. Everything else
/// is the cartridge image or bytes this model does not know.
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
struct Sdram {
    pages: BTreeMap<u32, SdramPage>,
}

impl Sdram {
    /// The pages and in-page ranges of `length` bytes at `address`.
    fn spans(address: u32, length: usize) -> impl Iterator<Item = (u32, std::ops::Range<usize>)> {
        let start = (address - SDRAM_BASE) as usize;
        let end = start + length;
        (start / SDRAM_PAGE_BYTES..end.div_ceil(SDRAM_PAGE_BYTES)).map(move |page| {
            let base = page * SDRAM_PAGE_BYTES;
            (
                page as u32,
                start.max(base) - base..end.min(base + SDRAM_PAGE_BYTES) - base,
            )
        })
    }

    fn write(&mut self, address: u32, bytes: &[u8]) {
        let mut source = bytes;
        for (page, range) in Self::spans(address, bytes.len()) {
            let page = self.pages.entry(page).or_insert_with(SdramPage::new);
            let (head, rest) = source.split_at(range.len());
            page.bytes[range.clone()].copy_from_slice(head);
            for offset in range {
                page.written[offset / 8] |= 1 << (offset % 8);
            }
            source = rest;
        }
    }

    /// Whether any byte of the span was written.
    fn touches(&self, address: u32, length: usize) -> bool {
        let start = address.max(SDRAM_BASE);
        let end = (u64::from(address) + length as u64).min(u64::from(SDRAM_END));
        if self.pages.is_empty() || u64::from(start) >= end {
            return false;
        }
        Self::spans(start, (end - u64::from(start)) as usize).any(|(page, range)| {
            self.pages
                .get(&page)
                .is_some_and(|page| range.into_iter().any(|offset| page.written(offset)))
        })
    }

    /// Whether the guest wrote every byte of the span.
    fn covers(&self, address: u32, length: usize) -> bool {
        Self::spans(address, length).all(|(page, range)| {
            self.pages
                .get(&page)
                .is_some_and(|page| range.into_iter().all(|offset| page.written(offset)))
        })
    }

    /// The span's bytes, which [`Self::covers`] accepted.
    fn read(&self, address: u32, length: usize) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(length);
        for (page, range) in Self::spans(address, length) {
            bytes.extend_from_slice(&self.pages[&page].bytes[range]);
        }
        bytes
    }

    fn hash_state(&self, hash: &mut Sha256) {
        hash.update((self.pages.len() as u64).to_be_bytes());
        for (page, contents) in &self.pages {
            hash.update(page.to_be_bytes());
            hash.update(contents.bytes.as_slice());
            hash.update(contents.written.as_slice());
        }
    }
}

/// A PI bus word as the two halfword writes the board receives.
fn halves(address: PhysicalAddress, word: u32) -> [(u32, u16); 2] {
    [
        (address.0, (word >> 16) as u16),
        (address.0 + 2, word as u16),
    ]
}

/// The effect of a modeled command, decided before it changes anything.
enum Effect {
    None,
    RomWrite(bool),
    CardInit,
    CardDeinit,
    ByteSwap(bool),
    Sector(u32),
    ReadSectors {
        offset: usize,
        count: u32,
    },
    WriteSectors {
        offset: usize,
        count: u32,
    },
    /// USB_WRITE of the packet with this header from the region.
    UsbWrite {
        header: u32,
        source: UsbSource,
    },
}

/// Where USB_WRITE reads its packet.
enum UsbSource {
    DataBuffer(usize),
    Sdram(u32),
}

/// A modeled command's results and effect.
struct Completion {
    results: [u32; 2],
    error: bool,
    effect: Effect,
}

impl Completion {
    fn reply(results: [u32; 2], effect: Effect) -> Self {
        Self {
            results,
            error: false,
            effect,
        }
    }

    /// `cfg_cmd_reply_error`: the code in DATA0 and zero in DATA1.
    fn error(kind: u32, code: u32) -> Self {
        Self {
            results: [(kind << 24) | (code & 0x00ff_ffff), 0],
            error: true,
            effect: Effect::None,
        }
    }
}

/// Where the firmware's `cfg_translate_address` places a transfer.
enum Region {
    DataBuffer(usize),
    /// SDRAM at this PI address.
    Sdram(u32),
    /// Flash, the board's save buffers or a transfer that wraps: valid on
    /// the board, but not modeled.
    Unmodeled,
    Invalid,
}

/// `cfg_translate_address` with SDRAM and BRAM, and with the flash windows
/// when `flash` is set.
fn translate(address: u32, length: u32, flash: bool) -> Region {
    if length == 0 {
        return Region::Invalid;
    }
    let address = address & 0x1fff_ffff;
    // The firmware adds in 32 bits, so a long transfer can wrap past its
    // region check. Such a transfer runs on the board but is not modeled.
    let check = |start: u32, end: u32| {
        if !(start..end).contains(&address) || address.wrapping_add(length) > end {
            None
        } else {
            Some(u64::from(address) + u64::from(length) <= u64::from(end))
        }
    };
    match check(BUFFER_BASE, BUFFER_BASE + BUFFER_BYTES as u32) {
        Some(true) => return Region::DataBuffer((address - BUFFER_BASE) as usize),
        Some(false) => return Region::Unmodeled,
        None => {}
    }
    match check(SDRAM_BASE, SDRAM_END) {
        Some(true) => return Region::Sdram(address),
        Some(false) => return Region::Unmodeled,
        None => {}
    }
    let sdram_and_buffers = [
        (0x0600_0000, 0x0640_0000),
        (0x0800_0000, 0x0802_0000),
        (BUFFER_BASE + BUFFER_BYTES as u32, BUFFER_BASE + 0x2800),
    ];
    let flash_windows = [(0x1400_0000, 0x14e0_0000), (SHADOW_BASE, BUFFER_BASE)];
    let flash_windows = if flash { &flash_windows[..] } else { &[] };
    if sdram_and_buffers
        .iter()
        .chain(flash_windows)
        .any(|&(start, end)| check(start, end).is_some())
    {
        Region::Unmodeled
    } else {
        Region::Invalid
    }
}

/// The register-file state that KEY, IRQ and argument writes change.
#[derive(Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
struct Registers {
    unlocked: bool,
    unlock_step: u8,
    /// One `0xFFFF` KEY halfword of the lock sequence was written.
    lock_armed: bool,
    usb_irq_mask: bool,
    aux_irq_mask: bool,
    /// Command arguments the guest wrote.
    arguments: [u32; 2],
}

impl Registers {
    /// The register-file writes other than the command, per `n64_cfg.sv`.
    fn write(&mut self, index: usize, value: u16) {
        if !self.unlocked {
            if matches!(index, KEY_HIGH | KEY_LOW) {
                let step = usize::from(self.unlock_step);
                if value == UNLOCK_SEQUENCE[step] {
                    if step + 1 == UNLOCK_SEQUENCE.len() {
                        self.unlock_step = 0;
                        self.unlocked = true;
                    } else {
                        self.unlock_step += 1;
                    }
                } else {
                    self.unlock_step = 0;
                }
            }
            return;
        }
        match index {
            DATA0_HIGH..=DATA1_LOW => {
                let index = index - DATA0_HIGH;
                let argument = &mut self.arguments[index / 2];
                *argument = if index.is_multiple_of(2) {
                    (*argument & 0xffff) | (u32::from(value) << 16)
                } else {
                    (*argument & 0xffff_0000) | u32::from(value)
                };
            }
            KEY_HIGH | KEY_LOW => {
                if value != 0xffff {
                    self.lock_armed = false;
                } else if self.lock_armed {
                    // Locking also clears both interrupt masks.
                    *self = Self {
                        arguments: self.arguments,
                        ..Self::default()
                    };
                } else {
                    self.lock_armed = true;
                }
            }
            IRQ_LOW => {
                // Enable then disable: a store with both bits disables.
                if value & (1 << 10) != 0 {
                    self.usb_irq_mask = true;
                }
                if value & (1 << 11) != 0 {
                    self.usb_irq_mask = false;
                }
                if value & (1 << 8) != 0 {
                    self.aux_irq_mask = true;
                }
                if value & (1 << 9) != 0 {
                    self.aux_irq_mask = false;
                }
            }
            // These clear interrupts that never rise here.
            IDENTIFIER_HIGH | IRQ_HIGH => {}
            // STATUS and IDENTIFIER_LOW ignore writes; AUX is refused before
            // a store.
            _ => {}
        }
    }
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct Sc64 {
    registers: Registers,
    command: u8,
    error: bool,
    /// Command results the guest reads at the same addresses.
    results: [u32; 2],
    rom_write: bool,
    /// SAVE_TYPE as the firmware numbers the cartridge's save board.
    save_type: u8,
    #[serde(with = "crate::snapshot::bytes")]
    buffer: Box<[u8; BUFFER_BYTES]>,
    sector: u32,
    card: Option<Card>,
    sdram: Sdram,
    /// The host stream of sent USB packets, outside guest state.
    #[serde(skip)]
    usb_output: PendingUsb,
}

impl Sc64 {
    pub(crate) fn new(save_type: u8, card: Option<SdCardImage>) -> Self {
        Self {
            registers: Registers::default(),
            command: 0,
            error: false,
            results: [0; 2],
            rom_write: false,
            save_type,
            buffer: Box::new([0; BUFFER_BYTES]),
            sector: 0,
            card: card.map(|image| Card {
                sha256: image.sha256,
                image: Some(image),
                initialized: false,
                locked: false,
                byte_swap: false,
                written: BTreeMap::new(),
            }),
            sdram: Sdram::default(),
            usb_output: PendingUsb::default(),
        }
    }

    /// Whether ROM writes are enabled. The model refuses them while they are.
    pub(crate) fn rom_writable(&self) -> bool {
        self.rom_write
    }

    /// Whether the unlocked board decodes a load at `address`, which then
    /// never reads the open-bus pattern.
    pub(crate) fn decodes_read(&self, address: PhysicalAddress) -> bool {
        self.registers.unlocked && (SHADOW_BASE..WINDOW_END).contains(&address.0)
    }

    /// Whether a CPU store to `address` reaches the board. The register file
    /// listens for KEY writes even when locked.
    pub(crate) fn decodes_write(&self, address: PhysicalAddress) -> bool {
        (REGISTER_BASE..WINDOW_END).contains(&address.0)
            || self.registers.unlocked && (BUFFER_BASE..REGISTER_BASE).contains(&address.0)
    }

    /// The start of the window that the board decodes for a PI DMA in the
    /// given direction, when `address` is below the window's end, so an
    /// open-bus transfer can end where the window begins. `None` where the
    /// board decodes nothing at or above `address` in that direction.
    pub(crate) fn decoded_window_start(&self, address: u32, write: bool) -> Option<u32> {
        let start = match (write, self.registers.unlocked) {
            (false, false) => return None,
            (false, true) => SHADOW_BASE,
            (true, false) => REGISTER_BASE,
            (true, true) => BUFFER_BASE,
        };
        (address < WINDOW_END).then_some(start)
    }

    /// The PI bus word at a halfword-aligned address that the board
    /// decodes, or `None` where the model has no answer.
    pub(crate) fn read_word(&self, address: PhysicalAddress) -> Option<u32> {
        if !self.decodes_read(address) || address.0 >> 16 != (address.0 + 2) >> 16 {
            return None;
        }
        let high = self.read_half(address.0)?;
        let low = self.read_half(address.0 + 2)?;
        Some((u32::from(high) << 16) | u32::from(low))
    }

    fn read_half(&self, address: u32) -> Option<u16> {
        let offset = (address & 0xffff) as usize;
        match address >> 16 {
            0x1fff => Some(self.register(offset)),
            0x1ffe if offset < BUFFER_BYTES => Some(u16::from_be_bytes([
                self.buffer[offset],
                self.buffer[offset + 1],
            ])),
            0x1ffe if offset >= RESERVED_END => Some(0),
            // The flash ROM shadow and the board's save buffers.
            _ => None,
        }
    }

    fn register(&self, offset: usize) -> u16 {
        if offset >= 0x20 {
            return 0;
        }
        let word = |value: u32, low: bool| {
            if low {
                value as u16
            } else {
                (value >> 16) as u16
            }
        };
        let index = offset / 2;
        match index {
            STATUS => {
                (u16::from(self.error) << 14)
                    | (1 << 12) // BTN_IRQ_MASK
                    | (1 << 10) // CMD_IRQ_MASK
                    | (u16::from(self.registers.usb_irq_mask) << 8)
                    | (u16::from(self.registers.aux_irq_mask) << 6)
            }
            COMMAND => u16::from(self.command),
            DATA0_HIGH..=DATA1_LOW => {
                let index = index - DATA0_HIGH;
                word(self.results[index / 2], index % 2 == 1)
            }
            IDENTIFIER_HIGH | IDENTIFIER_LOW => word(IDENTIFIER, index == IDENTIFIER_LOW),
            // KEY and IRQ read zero, and no host ever sends AUX data.
            _ => 0,
        }
    }

    /// Whether the model can complete a CPU store of `word` to `address`
    /// without leaving its modeled subset. Checked when the PI accepts the
    /// store, before any effect. Nothing else changes the board until the
    /// store completes.
    pub(crate) fn accepts_write(&self, address: PhysicalAddress, word: u32) -> bool {
        if address.0 >> 16 != (address.0 + 2) >> 16 {
            return false;
        }
        let mut registers = self.registers;
        for (address, value) in halves(address, word) {
            let offset = (address & 0xffff) as usize;
            match address >> 16 {
                0x1fff if registers.unlocked && offset < 0x20 => match offset / 2 {
                    // The rest of the store cannot start another command.
                    COMMAND => {
                        return value & 0x100 == 0
                            && self.completion(value as u8, registers.arguments).is_some();
                    }
                    AUX_HIGH | AUX_LOW => return false,
                    index => registers.write(index, value),
                },
                0x1fff if offset < 0x20 => registers.write(offset / 2, value),
                0x1fff => {}
                _ if registers.unlocked && offset < BUFFER_BYTES => {}
                _ => return false,
            }
        }
        true
    }

    /// Complete a PI bus word store as two halfword writes. The store was
    /// accepted by [`Self::accepts_write`].
    pub(crate) fn write_word(&mut self, address: PhysicalAddress, word: u32) {
        // A command started by the first halfword is still running when the
        // second arrives, so the register file ignores argument writes.
        let mut running = false;
        for (address, value) in halves(address, word) {
            let offset = (address & 0xffff) as usize;
            match address >> 16 {
                0x1fff if offset < 0x20 => {
                    let index = offset / 2;
                    if running && (DATA0_HIGH..=DATA1_LOW).contains(&index) {
                        continue;
                    }
                    if self.registers.unlocked && index == COMMAND {
                        self.run(value as u8);
                        running = true;
                    } else {
                        self.registers.write(index, value);
                    }
                }
                0x1fff => {}
                _ => {
                    debug_assert!(self.registers.unlocked && offset < BUFFER_BYTES);
                    self.buffer[offset..offset + 2].copy_from_slice(&value.to_be_bytes());
                }
            }
        }
    }

    fn run(&mut self, command: u8) {
        self.command = command;
        let completion = self
            .completion(command, self.registers.arguments)
            .expect("an accepted command is modeled");
        match completion.effect {
            Effect::None => {}
            Effect::RomWrite(enabled) => self.rom_write = enabled,
            Effect::CardInit => {
                let card = self.card.as_mut().expect("init found a card");
                card.locked = true;
                card.byte_swap = false;
                card.initialized = true;
            }
            Effect::CardDeinit => {
                if let Some(card) = self.card.as_mut() {
                    card.initialized = false;
                    card.byte_swap = false;
                    card.locked = false;
                }
            }
            Effect::ByteSwap(enabled) => {
                self.card.as_mut().expect("an initialized card").byte_swap = enabled;
            }
            Effect::Sector(sector) => self.sector = sector,
            Effect::ReadSectors { offset, count } => {
                let card = self.card.as_ref().expect("an initialized card");
                for index in 0..count as usize {
                    let start = offset + index * SECTOR_BYTES;
                    card.read(
                        self.sector + index as u32,
                        &mut self.buffer[start..start + SECTOR_BYTES],
                    );
                }
                self.sector += count;
            }
            Effect::UsbWrite { header, source } => {
                let length = (header & 0x00ff_ffff) as usize;
                let bytes = match source {
                    UsbSource::DataBuffer(offset) => self.buffer[offset..offset + length].to_vec(),
                    UsbSource::Sdram(address) => self.sdram.read(address, length),
                };
                self.usb_output.push(Sc64UsbPacket {
                    datatype: (header >> 24) as u8,
                    bytes,
                });
            }
            Effect::WriteSectors { offset, count } => {
                let card = self.card.as_mut().expect("an initialized card");
                for index in 0..count as usize {
                    let start = offset + index * SECTOR_BYTES;
                    card.write(
                        self.sector + index as u32,
                        &self.buffer[start..start + SECTOR_BYTES],
                    );
                }
                self.sector += count;
            }
        }
        self.results = completion.results;
        self.error = completion.error;
    }

    /// The firmware's `cfg_process` for `command` with the current
    /// arguments, or `None` outside the modeled subset.
    fn completion(&self, command: u8, arguments: [u32; 2]) -> Option<Completion> {
        let [argument0, argument1] = arguments;
        let reply = |results| Some(Completion::reply(results, Effect::None));
        match command {
            b'v' => reply([IDENTIFIER, argument1]),
            b'V' => reply(VERSION),
            b'c' => match argument0 {
                0 | 2 | 3 => reply([argument0, 0]),
                1 => reply([argument0, self.rom_write_value()]),
                6 => reply([argument0, u32::from(self.save_type)]),
                // Configuration this model does not represent.
                4 | 5 | 7..=14 => None,
                _ => Some(Completion::error(CONFIG_ERROR, INVALID_ID)),
            },
            b'C' => match argument0 {
                1 => Some(Completion::reply(
                    [argument0, self.rom_write_value()],
                    Effect::RomWrite(argument1 != 0),
                )),
                0 | 2..=14 => None,
                _ => Some(Completion::error(CONFIG_ERROR, INVALID_ID)),
            },
            b'i' => self.card_operation(arguments),
            b'I' => Some(match self.card.as_ref() {
                Some(card) if card.locked => {
                    Completion::reply(arguments, Effect::Sector(argument0))
                }
                _ => Completion::error(CARD_ERROR, LOCKED),
            }),
            b's' | b'S' => self.transfer(command == b'S', arguments),
            b'M' => self.usb_write(arguments),
            // The host is never busy and never sends data.
            b'U' => reply([0, argument1]),
            b'u' => reply([0, 0]),
            // Settings, time, USB_READ (which waits for host data), 64DD,
            // writeback, flash and diagnostics.
            b'a' | b'A' | b't' | b'T' | b'm' | b'D' | b'w' | b'W' | b'K' | b'p' | b'P' | b'%' => {
                None
            }
            _ => Some(Completion::error(CONFIG_ERROR, UNKNOWN_COMMAND)),
        }
    }

    fn rom_write_value(&self) -> u32 {
        if self.rom_write { ROM_WRITE_BIT } else { 0 }
    }

    /// SD_CARD_OP. The N64 is the only SD lock owner in this model, so the
    /// firmware's `sd_try_lock` always succeeds.
    fn card_operation(&self, arguments: [u32; 2]) -> Option<Completion> {
        let [argument0, operation] = arguments;
        let card = self.card.as_ref();
        let reply = |effect| Some(Completion::reply(arguments, effect));
        let locked_and_initialized = |effect| {
            Some(match card {
                Some(card) if card.locked && card.initialized => {
                    Completion::reply(arguments, effect)
                }
                Some(card) if card.locked => Completion::error(CARD_ERROR, NOT_INITIALIZED),
                _ => Completion::error(CARD_ERROR, LOCKED),
            })
        };
        match operation {
            0 => reply(Effect::CardDeinit),
            1 => match card {
                Some(_) => reply(Effect::CardInit),
                None => Some(Completion::error(CARD_ERROR, NO_CARD)),
            },
            2 => Some(Completion::reply(
                [argument0, self.card_status()],
                Effect::None,
            )),
            // GET_INFO writes card registers this model does not invent.
            3 => None,
            4 => locked_and_initialized(Effect::ByteSwap(true)),
            5 => locked_and_initialized(Effect::ByteSwap(false)),
            _ => Some(Completion::error(CARD_ERROR, INVALID_OPERATION)),
        }
    }

    /// `sd_card_get_status`. An initialized card is modeled as a
    /// high-capacity card in 50 MHz mode.
    fn card_status(&self) -> u32 {
        self.card.as_ref().map_or(0, |card| {
            (u32::from(card.byte_swap) << 4)
                | (u32::from(card.initialized) * 0b1100)
                | (u32::from(card.initialized) << 1)
                | 1
        })
    }

    /// SD_READ (`write` false) or SD_WRITE in the firmware's check order.
    fn transfer(&self, write: bool, arguments: [u32; 2]) -> Option<Completion> {
        let [address, count] = arguments;
        if count >= SECTOR_COUNT_LIMIT {
            return Some(Completion::error(CARD_ERROR, INVALID_ARGUMENT));
        }
        let region = translate(address, count * SECTOR_BYTES as u32, true);
        if matches!(region, Region::Invalid) {
            return Some(Completion::error(CARD_ERROR, INVALID_ADDRESS));
        }
        let card = match self.card.as_ref() {
            Some(card) if card.locked => card,
            _ => return Some(Completion::error(CARD_ERROR, LOCKED)),
        };
        if !card.initialized {
            return Some(Completion::error(CARD_ERROR, NOT_INITIALIZED));
        }
        if !write && card.byte_swap && !address.is_multiple_of(2) {
            return Some(Completion::error(CARD_ERROR, INVALID_ARGUMENT));
        }
        let Region::DataBuffer(offset) = region else {
            return None;
        };
        // A real card rejects sectors past its end with an I/O error whose
        // code this model does not assume.
        if u64::from(self.sector) + u64::from(count) > u64::from(card.sectors()) {
            return None;
        }
        // `cfg_translate_address` rewrites the address argument to the
        // board's internal buffer address, which the success reply returns.
        let results = [BUFFER_INTERNAL_BASE + offset as u32, count];
        let effect = if write {
            Effect::WriteSectors { offset, count }
        } else {
            Effect::ReadSectors { offset, count }
        };
        Some(Completion::reply(results, effect))
    }

    /// USB_WRITE: `cfg_translate_address` with SDRAM and BRAM, then one
    /// packet to the host, which takes it at once.
    fn usb_write(&self, arguments: [u32; 2]) -> Option<Completion> {
        let [address, header] = arguments;
        let length = header & 0x00ff_ffff;
        let (internal, source) = match translate(address, length, false) {
            Region::Invalid => {
                return Some(Completion::error(CONFIG_ERROR, CONFIG_INVALID_ADDRESS));
            }
            // The FPGA's USB DMA alignment rules are not cited here, and
            // libdragon sends from even addresses.
            Region::Unmodeled => return None,
            _ if address % 2 != 0 => return None,
            Region::DataBuffer(offset) => (
                BUFFER_INTERNAL_BASE + offset as u32,
                UsbSource::DataBuffer(offset),
            ),
            Region::Sdram(address) => {
                // Bytes the guest did not write are the cartridge image or
                // unknown; neither is modeled as a packet source.
                if !self.sdram.covers(address, length as usize) {
                    return None;
                }
                (address - SDRAM_BASE, UsbSource::Sdram(address))
            }
        };
        Some(Completion::reply(
            [internal, header],
            Effect::UsbWrite { header, source },
        ))
    }

    /// Whether a PI DMA from RDRAM of `length` bytes at `cart` is a modeled
    /// SDRAM write: ROM writes are enabled and the span stays in SDRAM past
    /// the cartridge image, below `limit`.
    pub(crate) fn sdram_dma_span(
        &self,
        cart: u32,
        length: u32,
        image_end: u32,
        limit: u32,
    ) -> bool {
        self.rom_write
            && cart >= image_end.max(SDRAM_BASE)
            && u64::from(cart) + u64::from(length.next_multiple_of(2))
                <= u64::from(limit.min(SDRAM_END))
    }

    pub(crate) fn write_sdram(&mut self, address: u32, bytes: &[u8]) {
        self.sdram.write(address, bytes);
    }

    /// Whether a guest read of `length` bytes at `address` would see SDRAM
    /// the guest wrote, which the model does not serve.
    pub(crate) fn reads_written_sdram(&self, address: u32, length: usize) -> bool {
        self.sdram.touches(address, length)
    }

    /// Drain the USB packets sent since the last call.
    pub(crate) fn take_usb_output(&mut self) -> Sc64UsbOutput {
        std::mem::take(&mut self.usb_output).output
    }

    /// The board as guest state, without the host stream.
    pub(crate) fn snapshot(&self) -> Self {
        Self {
            registers: self.registers,
            command: self.command,
            error: self.error,
            results: self.results,
            rom_write: self.rom_write,
            save_type: self.save_type,
            buffer: self.buffer.clone(),
            sector: self.sector,
            card: self.card.clone(),
            sdram: self.sdram.clone(),
            usb_output: PendingUsb::default(),
        }
    }

    /// Restore guest state from a snapshot board, keeping this board's
    /// undrained host stream.
    pub(crate) fn restore_from(&mut self, saved: &Self) {
        let output = std::mem::take(&mut self.usb_output);
        self.clone_from(saved);
        self.usb_output = output;
    }

    /// Sectors the guest wrote that differ from the mounted image, in order.
    pub(crate) fn written_sectors(&self) -> impl Iterator<Item = (u32, &[u8; SECTOR_BYTES])> {
        self.card.iter().flat_map(|card| {
            card.written
                .iter()
                .map(|(&sector, bytes)| (sector, &**bytes))
        })
    }

    /// The digest of the card image, or `None` for an empty slot.
    pub(crate) fn card_sha256(&self) -> Option<[u8; 32]> {
        self.card.as_ref().map(|card| card.sha256)
    }

    pub(crate) fn card_image(&self) -> Option<&SdCardImage> {
        self.card.as_ref().and_then(|card| card.image.as_ref())
    }

    /// Whether a decoded snapshot board matches this live board's card.
    pub(crate) fn same_media(&self, saved: &Self) -> bool {
        match (&self.card, &saved.card) {
            (None, None) => true,
            (Some(live), Some(saved)) => {
                live.sha256 == saved.sha256
                    && saved.written.keys().all(|&sector| sector < live.sectors())
            }
            _ => false,
        }
    }

    /// Give a decoded snapshot board, which matched this live board with
    /// [`Self::same_media`], the live card image it does not serialize.
    pub(crate) fn adopt_image(&mut self, live: &Self) {
        if let (Some(card), Some(live)) = (self.card.as_mut(), live.card.as_ref()) {
            card.image.clone_from(&live.image);
        }
    }

    pub(crate) fn hash_state(&self, hash: &mut Sha256) {
        hash.update(b"SC64\0");
        let registers = self.registers;
        hash.update([
            u8::from(registers.unlocked),
            registers.unlock_step,
            u8::from(registers.lock_armed),
            self.command,
            u8::from(self.error),
            u8::from(registers.usb_irq_mask),
            u8::from(registers.aux_irq_mask),
            u8::from(self.rom_write),
            self.save_type,
        ]);
        for value in registers.arguments.iter().chain(&self.results) {
            hash.update(value.to_be_bytes());
        }
        hash.update(self.sector.to_be_bytes());
        hash.update(self.buffer.as_slice());
        match &self.card {
            None => hash.update([0]),
            Some(card) => {
                hash.update([
                    1,
                    u8::from(card.initialized),
                    u8::from(card.locked),
                    u8::from(card.byte_swap),
                ]);
                hash.update(card.sha256);
                hash.update((card.written.len() as u64).to_be_bytes());
                for (sector, bytes) in &card.written {
                    hash.update(sector.to_be_bytes());
                    hash.update(bytes.as_slice());
                }
            }
        }
        self.sdram.hash_state(hash);
    }

    /// Bytes of the data buffer for a PI DMA, validated when it was issued.
    pub(crate) fn buffer_bytes(&self, address: u32, length: usize) -> &[u8] {
        let start = (address - BUFFER_BASE) as usize;
        &self.buffer[start..start + length]
    }

    pub(crate) fn write_buffer(&mut self, address: u32, bytes: &[u8]) {
        let start = (address - BUFFER_BASE) as usize;
        self.buffer[start..start + bytes.len()].copy_from_slice(bytes);
    }

    /// Whether a PI DMA of `length` bytes at `cart` stays in the data
    /// buffer. DMA strobes halfwords, so an odd length reads one more byte.
    pub(crate) fn buffer_span(cart: u32, length: u32) -> bool {
        cart >= BUFFER_BASE
            && u64::from(cart) + u64::from(length.next_multiple_of(2))
                <= u64::from(BUFFER_BASE) + BUFFER_BYTES as u64
    }
}

impl crate::Machine {
    /// Attach a SummerCart64 board, with `card` in its SD slot or an empty
    /// slot, to a cold cartridge launch.
    ///
    /// Its registers then answer at `0x1FFF0000` once the guest unlocks
    /// them, and its data buffer at `0x1FFE0000`. The board keeps the
    /// cartridge's save board and reports it through SAVE_TYPE. Attach
    /// before the first retired instruction so that every guest observation
    /// sees one board.
    pub fn attach_sc64(&mut self, card: Option<SdCardImage>) -> Result<(), Sc64AttachError> {
        if self.cartridge.is_none() {
            return Err(Sc64AttachError::NoCartridge);
        }
        if self.cpu.time.ticks() != 0 {
            return Err(Sc64AttachError::NotCold);
        }
        if self.sc64.is_some() {
            return Err(Sc64AttachError::AlreadyAttached);
        }
        let eeprom = self
            .cartridge_si
            .as_ref()
            .and_then(crate::m1::Si::eeprom_contents)
            .map(<[u8]>::len);
        let save_type = match (&self.cartridge_save, eeprom) {
            (Some(crate::cartridge::ParallelSave::Flash(_)), _) => 4,
            (Some(crate::cartridge::ParallelSave::Sram(sram)), _) => match sram.len() {
                crate::cartridge::SRAM_BYTES => 3,
                crate::cartridge::BANKED_SRAM_BYTES => 5,
                _ => 6,
            },
            (None, Some(512)) => 1,
            (None, Some(_)) => 2,
            (None, None) => 0,
        };
        self.sc64 = Some(Sc64::new(save_type, card));
        Ok(())
    }

    /// Attach a SummerCart64 board like `previous`'s to this cold machine,
    /// with the same card image and the sectors the guest wrote to it, as
    /// the card keeps its contents across a power cycle. The board itself
    /// starts locked with its card uninitialized and no SDRAM written. USB
    /// packets `previous` sent and nobody drained carry over. Returns
    /// `Ok(false)` and attaches nothing when `previous` has no board.
    pub fn carry_sc64_from(&mut self, previous: &Self) -> Result<bool, Sc64AttachError> {
        let Some(board) = &previous.sc64 else {
            return Ok(false);
        };
        self.attach_sc64(board.card_image().cloned())?;
        let new = self.sc64.as_mut().expect("the board was just attached");
        new.usb_output.clone_from(&board.usb_output);
        if let (Some(new), Some(old)) = (
            self.sc64.as_mut().and_then(|board| board.card.as_mut()),
            board.card.as_ref(),
        ) {
            new.written.clone_from(&old.written);
        }
        Ok(true)
    }

    /// Drain the USB packets the guest sent through an attached
    /// SummerCart64 board since the last call. Empty without a board.
    pub fn take_sc64_usb_output(&mut self) -> Sc64UsbOutput {
        self.sc64
            .as_mut()
            .map(Sc64::take_usb_output)
            .unwrap_or_default()
    }

    /// The SD card image in an attached SummerCart64 board, as mounted.
    pub fn sd_card_image(&self) -> Option<&SdCardImage> {
        self.sc64.as_ref().and_then(Sc64::card_image)
    }

    /// The sectors the guest wrote to the SD card that differ from its
    /// mounted image, by ascending sector number. Empty without a card.
    pub fn sd_card_written_sectors(&self) -> impl Iterator<Item = (u32, &[u8; SECTOR_BYTES])> {
        self.sc64.iter().flat_map(Sc64::written_sectors)
    }

    /// What the guest wrote to the SD card in an attached SummerCart64
    /// board, or `None` without a card.
    pub fn sd_card_writes(&self) -> Option<SdCardWrites> {
        let card = self.sc64.as_ref()?.card.as_ref()?;
        Some(SdCardWrites {
            sectors: card.written.clone(),
        })
    }

    /// Replace what the guest wrote to the SD card with `writes`, as a host
    /// does before the console runs to resume a card written in an earlier
    /// session. The card keeps its identity, so states saved from that
    /// session still match it. Returns false, changing nothing, once the
    /// console has run, without a card, or when `writes` names a sector the
    /// card does not have. Writes equal to the image are dropped, as the
    /// guest's own are.
    pub fn set_sd_card_writes(&mut self, writes: SdCardWrites) -> bool {
        if self.cpu.time.ticks() != 0 {
            return false;
        }
        let Some(card) = self.sc64.as_mut().and_then(|board| board.card.as_mut()) else {
            return false;
        };
        if writes
            .sectors
            .keys()
            .any(|&sector| sector >= card.sectors())
        {
            return false;
        }
        card.written.clear();
        for (sector, bytes) in &writes.sectors {
            card.write(*sector, bytes.as_slice());
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(length: usize) -> Sc64UsbPacket {
        Sc64UsbPacket {
            datatype: 1,
            bytes: vec![0x41; length],
        }
    }

    #[test]
    fn pending_usb_output_keeps_a_bounded_prefix() {
        let mut pending = PendingUsb::default();
        let large = PENDING_USB_MAX_BYTES / 2;
        pending.push(packet(large));
        // A second half no longer fits with the per-packet overhead.
        pending.push(packet(large));
        // A later small packet is dropped too, so the kept packets stay
        // the start of what the guest sent.
        pending.push(packet(1));
        assert_eq!(pending.output.packets, [packet(large)]);
        assert_eq!(pending.output.dropped, 2);

        // Tiny packets count their overhead.
        let mut pending = PendingUsb::default();
        for _ in 0..PENDING_USB_MAX_BYTES {
            pending.push(packet(0));
        }
        assert_eq!(
            pending.output.packets.len(),
            PENDING_USB_MAX_BYTES / PACKET_OVERHEAD_BYTES
        );
    }
}
