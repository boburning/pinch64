// SPDX-License-Identifier: GPL-3.0-or-later

//! The 64DD disk drive on the cartridge bus, with no disk inserted.
//!
//! The drive answers in PI Domain 2 at `0x05000000` and Domain 1 at
//! `0x06000000`. Its window holds the C2 sector buffer (`0x000`, 1 KiB),
//! the data sector buffer (`0x400`, 256 bytes), the ASIC registers
//! (`0x500`–`0x57f`, one halfword each at a two-byte step, written and read
//! as the high halfword of a PI word) and the microsequencer RAM (`0x580`,
//! 64 bytes). The user's IPL ROM occupies `0x06000000`–`0x063fffff`.
//! Register names, addresses and the status and BM_CTL bits follow
//! libultra's 64DD driver as decompiled in
//! [ultralib](https://github.com/decompals/ultralib/blob/e24c836796df4bf520ff8b11a5c9d2cea3a66cbd/include/PRinternal/piint.h)
//! (`LEO_*`), and its interrupt handler `__osLeoInterrupt`: a mechanism
//! interrupt is acknowledged by writing BM_CTL with
//! `LEO_BM_CTL_CLR_MECHANIC_INTR`. The drive raises the cartridge
//! interrupt, Cause bit 11, which libultra names `CAUSE_IP4` and enables
//! with `OS_IM_CART`.
//!
//! Without a disk the buffer manager never starts, so no BM interrupt or
//! sector request arises. Commands follow the pinned ares comparator
//! (`ares/n64/dd/controller.cpp` at 99a40a4): a command written while the
//! drive is busy is dropped after clearing the error flags; commands that
//! need a disk set the self-diagnostic error, which reads as
//! `LEO_STATUS_MECHANIC_ERROR`. Each command completes after
//! [`RESPONSE_TICKS`], or [`SLEEP_TICKS`] for a sleep that stops a running
//! motor, then raises the mechanism interrupt. Those delays are ares's
//! estimates and a Pinch64 comparator choice, not measured hardware timing.
//!
//! The drive's battery-backed real-time clock keeps BCD year (two digits),
//! month, day, hour, minute and second, as ares's `rtc.cpp` does. It counts
//! guest seconds from 2000-01-01 00:00:00, like the cartridge clock, and is
//! brought up to date before each clock command, as mupen64plus's
//! `dd_controller.c` does. An invalid BCD time stops it.

use crate::{GuestTime, PhysicalAddress};
use sha2::{Digest, Sha256};
use std::{fmt, sync::Arc};

pub(crate) const REGISTER_BASE: u32 = 0x0500_0000;
const SECTOR_BUFFER: u32 = 0x0500_0400;
const ASIC_BASE: u32 = 0x0500_0500;
const MICRO_RAM: u32 = 0x0500_0580;
/// The end of the drive's decoded register window.
pub(crate) const REGISTER_END: u32 = 0x0500_05c0;
pub(crate) const IPL_BASE: u32 = 0x0600_0000;
/// The IPL ROM's size and the end of its window.
pub const IPL_BYTES: usize = 0x40_0000;
pub(crate) const IPL_END: u32 = IPL_BASE + IPL_BYTES as u32;

const C2_BYTES: usize = 0x400;
const SECTOR_BYTES: usize = 0x100;
const MICRO_BYTES: usize = 0x40;

/// ASIC register indexes: the halfword offset from `ASIC_BASE` divided by
/// four, as each register is the high halfword of one PI word.
const DATA: u32 = 0;
const STATUS_CMD: u32 = 2;
const BM: u32 = 4;
const ERR_SECTOR: u32 = 5;
const SEQ: u32 = 6;
const CUR_SECTOR: u32 = 7;
const HARD_RESET: u32 = 8;
const HOST_SECBYTE: u32 = 10;
const C1_S2: u32 = 11;
const SEC_BYTE: u32 = 12;
const ID: u32 = 16;
const CUR_TK: u32 = 3;

/// `LEO_STATUS_*` in the high halfword.
const STATUS_DISK_CHANGE: u16 = 1 << 0;
const STATUS_MECHANIC_ERROR: u16 = 1 << 1;
const STATUS_WRITE_PROTECT_ERROR: u16 = 1 << 2;
const STATUS_HEAD_RETRACTED: u16 = 1 << 3;
const STATUS_MOTOR_NOT_SPINNING: u16 = 1 << 4;
const STATUS_RESET_STATE: u16 = 1 << 6;
const STATUS_BUSY_STATE: u16 = 1 << 7;
const STATUS_MECHANIC_INTERRUPT: u16 = 1 << 9;

/// `LEO_BM_CTL_*` in the high halfword.
const BM_CTL_MODE: u16 = 1 << 14;
const BM_CTL_RESET: u16 = 1 << 12;
const BM_CTL_DISABLE_OR: u16 = 1 << 11;
const BM_CTL_DISABLE_C1: u16 = 1 << 10;
const BM_CTL_BLOCK: u16 = 1 << 9;
const BM_CTL_CLR_MECHANIC_INTR: u16 = 1 << 8;

/// ERR_SECTOR bit 10 reports that no disk is present.
const ERR_SECTOR_NO_DISK: u16 = 1 << 10;
/// SEQ_CTL bit 14 enables the microsequencer.
const SEQ_CTL_MICRO_ENABLE: u16 = 1 << 14;
/// The ASIC answers this fixed low byte with the current sector.
const CUR_SECTOR_LOW: u16 = 0xc3;
/// HARD_RESET powers the drive on when it receives this halfword.
const HARD_RESET_KEY: u16 = 0xaaaa;

/// ASIC_ID_REG of a retail drive, and of the development drive whose IPL
/// carries game code `NDXJ` (ares).
const RETAIL_ID: u16 = 3;
const DEVELOPMENT_ID: u16 = 4;

/// Command completion delays, as ares's 187.5 MHz queue counts halved
/// to CPU ticks. Not hardware measurements.
pub(crate) const RESPONSE_TICKS: u64 = 8_000 / 2;
pub(crate) const SLEEP_TICKS: u64 = 83_000_000 / 2;

/// The drive commands, as written to ASIC_CMD.
mod command {
    pub(super) const NOP: u16 = 0x00;
    pub(super) const READ_SEEK: u16 = 0x01;
    pub(super) const WRITE_SEEK: u16 = 0x02;
    pub(super) const RECALIBRATION: u16 = 0x03;
    pub(super) const SLEEP: u16 = 0x04;
    pub(super) const START: u16 = 0x05;
    pub(super) const SET_STANDBY: u16 = 0x06;
    pub(super) const SET_SLEEP: u16 = 0x07;
    pub(super) const CLEAR_CHANGE_FLAG: u16 = 0x08;
    pub(super) const CLEAR_RESET_FLAG: u16 = 0x09;
    pub(super) const READ_VERSION: u16 = 0x0a;
    pub(super) const SET_DISK_TYPE: u16 = 0x0b;
    pub(super) const REQUEST_STATUS: u16 = 0x0c;
    pub(super) const STANDBY: u16 = 0x0d;
    pub(super) const INDEX_LOCK_RETRY: u16 = 0x0e;
    pub(super) const SET_RTC_YEAR_MONTH: u16 = 0x0f;
    pub(super) const SET_RTC_DAY_HOUR: u16 = 0x10;
    pub(super) const SET_RTC_MINUTE_SECOND: u16 = 0x11;
    pub(super) const GET_RTC_YEAR_MONTH: u16 = 0x12;
    pub(super) const GET_RTC_DAY_HOUR: u16 = 0x13;
    pub(super) const GET_RTC_MINUTE_SECOND: u16 = 0x14;
    pub(super) const SET_LED_BLINK_RATE: u16 = 0x15;
    pub(super) const READ_PROGRAM_VERSION: u16 = 0x1b;
}

/// The drive's internal error flags, which REQUEST_STATUS returns.
mod error {
    pub(super) const SELF_DIAGNOSTIC: u16 = 1 << 0;
    pub(super) const UNDEFINED_COMMAND: u16 = 1 << 4;
}

/// A user-supplied 64DD IPL ROM in canonical big-endian order.
#[derive(Clone)]
pub struct DiskDriveIpl {
    bytes: Arc<[u8]>,
    sha256: [u8; 32],
}

/// Rejection of an IPL ROM image.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DiskDriveIplError {
    /// The image is not exactly 4 MiB.
    Size(usize),
    /// The first word is not the 64DD IPL's PI timing word `0x80270740`,
    /// so the image is not a big-endian IPL dump.
    Signature([u8; 4]),
}

impl fmt::Display for DiskDriveIplError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Size(bytes) => write!(formatter, "a 64DD IPL is 4 MiB, not {bytes} bytes"),
            Self::Signature(word) => write!(
                formatter,
                "the image starts with {:02x}{:02x}{:02x}{:02x}, not a big-endian 64DD IPL",
                word[0], word[1], word[2], word[3]
            ),
        }
    }
}

impl std::error::Error for DiskDriveIplError {}

impl DiskDriveIpl {
    /// The PI timing word every known 64DD IPL dump starts with.
    pub const SIGNATURE: [u8; 4] = [0x80, 0x27, 0x07, 0x40];

    /// Validate a 4 MiB big-endian IPL dump. Authentication by its IPL3
    /// checksum happens at boot.
    pub fn new(bytes: Arc<[u8]>) -> Result<Self, DiskDriveIplError> {
        if bytes.len() != IPL_BYTES {
            return Err(DiskDriveIplError::Size(bytes.len()));
        }
        let signature: [u8; 4] = bytes[..4].try_into().expect("4 MiB image");
        if signature != Self::SIGNATURE {
            return Err(DiskDriveIplError::Signature(signature));
        }
        let sha256 = Sha256::digest(&bytes).into();
        Ok(Self { bytes, sha256 })
    }

    /// The SHA-256 of the image, which names it in snapshots.
    pub fn sha256(&self) -> [u8; 32] {
        self.sha256
    }

    /// The image bytes.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The four-character game code at `0x3b`, such as `NDDJ`.
    pub fn game_code(&self) -> [u8; 4] {
        self.bytes[0x3b..0x3f].try_into().expect("4 MiB image")
    }

    /// The six-byte checksum IPL2 computes over this IPL's IPL3 with `seed`.
    pub fn ipl2_checksum(&self, seed: u8) -> [u8; 6] {
        let ipl3 = self.bytes[0x40..0x1000].try_into().expect("4 MiB image");
        crate::ipl2_checksum::checksum(ipl3, seed)
    }
}

impl fmt::Debug for DiskDriveIpl {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DiskDriveIpl")
            .field("game_code", &String::from_utf8_lossy(&self.game_code()))
            .finish_non_exhaustive()
    }
}

/// A PI bus word as the two halfwords the drive receives.
fn halves(address: u32, word: u32) -> [(u32, u16); 2] {
    [(address, (word >> 16) as u16), (address + 2, word as u16)]
}

/// The register index of an ASIC halfword address, or `None` for the low
/// halfword of a register word, which reads zero and ignores writes.
fn register(address: u32) -> Option<u32> {
    let offset = address - ASIC_BASE;
    offset.is_multiple_of(4).then_some(offset / 4)
}

/// The drive's guest-visible state. The IPL ROM is named by digest and
/// supplied again by the restoring machine.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct DiskDrive {
    #[serde(skip)]
    ipl: Option<DiskDriveIpl>,
    ipl_sha256: [u8; 32],
    #[serde(with = "crate::snapshot::bytes")]
    c2: Box<[u8; C2_BYTES]>,
    #[serde(with = "crate::snapshot::bytes")]
    sector: Box<[u8; SECTOR_BYTES]>,
    #[serde(with = "crate::snapshot::bytes")]
    micro: Box<[u8; MICRO_BYTES]>,
    data: u16,
    /// `STATUS_*` bits the drive keeps, without the interrupt line.
    status: u16,
    /// Internal error flags reported by REQUEST_STATUS.
    errors: u16,
    /// BM_CTL bits 9–14 as last written.
    bm_control: u16,
    current_sector: u8,
    micro_enable: bool,
    host_sector_bytes: u8,
    sector_bytes: u8,
    sector_block: u8,
    disk_type: u8,
    mechanic_interrupt: bool,
    /// When the command in progress completes.
    response: Option<GuestTime>,
    id: u16,
    clock: DriveClock,
}

/// The drive's real-time clock: BCD year, month, day, hour, minute and
/// second, and the guest tick at which the current second began.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
struct DriveClock {
    time: [u8; 6],
    second_began: u64,
}

impl DriveClock {
    /// 2000-01-01 00:00:00 at guest tick 0.
    const fn new() -> Self {
        Self {
            time: [0x00, 0x01, 0x01, 0x00, 0x00, 0x00],
            second_began: 0,
        }
    }

    /// Count the whole seconds that passed before `at`.
    fn update(&mut self, at: GuestTime) {
        let elapsed = at.ticks().saturating_sub(self.second_began) / crate::GUEST_TICKS_PER_SECOND;
        self.second_began += elapsed * crate::GUEST_TICKS_PER_SECOND;
        if !self.valid() {
            return;
        }
        for _ in 0..elapsed {
            self.tick_second();
        }
    }

    fn read(&self, pair: usize) -> u16 {
        u16::from_be_bytes([self.time[pair], self.time[pair + 1]])
    }

    fn write(&mut self, pair: usize, value: u16) {
        self.time[pair..pair + 2].copy_from_slice(&value.to_be_bytes());
    }

    fn days_in_month(&self) -> u8 {
        match bcd(self.time[1]) {
            2 if bcd(self.time[0]).is_multiple_of(4) => 29,
            2 => 28,
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        }
    }

    fn valid(&self) -> bool {
        let [year, month, day, hour, minute, second] = self.time;
        self.time.iter().all(|&digit| digit & 0xf < 0xa)
            && year < 0xa0
            && (0x01..=0x12).contains(&month)
            && (1..=self.days_in_month()).contains(&bcd(day))
            && hour < 0x24
            && minute < 0x60
            && second < 0x60
    }

    fn tick_second(&mut self) {
        // Second, minute and hour wrap to zero; day and month to one.
        for (index, limit, first) in [(5, 60, 0), (4, 60, 0), (3, 24, 0)] {
            if self.increment(index) < limit {
                return;
            }
            self.time[index] = first;
        }
        if self.increment(2) <= self.days_in_month() {
            return;
        }
        self.time[2] = 0x01;
        if self.increment(1) <= 12 {
            return;
        }
        self.time[1] = 0x01;
        self.time[0] = to_bcd((bcd(self.time[0]) + 1) % 100);
    }

    /// Add one to a BCD byte and return its new value in binary.
    fn increment(&mut self, index: usize) -> u8 {
        let value = bcd(self.time[index]) + 1;
        self.time[index] = to_bcd(value);
        value
    }
}

fn bcd(value: u8) -> u8 {
    (value >> 4) * 10 + (value & 0xf)
}

fn to_bcd(value: u8) -> u8 {
    ((value / 10) << 4) | (value % 10)
}

impl DiskDrive {
    pub(crate) fn new(ipl: DiskDriveIpl) -> Self {
        let id = if ipl.game_code() == *b"NDXJ" {
            DEVELOPMENT_ID
        } else {
            RETAIL_ID
        };
        let mut drive = Self {
            ipl_sha256: ipl.sha256,
            ipl: Some(ipl),
            c2: Box::new([0; C2_BYTES]),
            sector: Box::new([0; SECTOR_BYTES]),
            micro: Box::new([0; MICRO_BYTES]),
            data: 0,
            status: 0,
            errors: 0,
            bm_control: 0,
            current_sector: 0,
            micro_enable: false,
            host_sector_bytes: 0,
            sector_bytes: 0,
            sector_block: 0,
            disk_type: 0,
            mechanic_interrupt: false,
            response: None,
            id,
            clock: DriveClock::new(),
        };
        drive.power_on();
        drive
    }

    /// Power-on and HARD_RESET: cleared buffers and registers, the reset
    /// and disk-change flags set, the motor stopped and heads retracted.
    /// The battery-backed clock keeps counting.
    fn power_on(&mut self) {
        let id = self.id;
        self.c2.fill(0);
        self.sector.fill(0);
        self.micro.fill(0);
        self.data = 0;
        self.status = STATUS_RESET_STATE
            | STATUS_DISK_CHANGE
            | STATUS_HEAD_RETRACTED
            | STATUS_MOTOR_NOT_SPINNING;
        self.errors = 0;
        self.bm_control = 0;
        self.current_sector = 0;
        self.micro_enable = false;
        self.host_sector_bytes = 0;
        self.sector_bytes = 0;
        self.sector_block = 0;
        self.disk_type = 0;
        self.mechanic_interrupt = false;
        self.response = None;
        self.id = id;
    }

    /// Keep `previous`'s battery-backed clock, as read at `previous_time`,
    /// in this freshly powered drive. The part of a second already counted
    /// starts again.
    pub(crate) fn carry_clock(&mut self, previous: &Self, previous_time: GuestTime) {
        let mut clock = previous.clock;
        clock.update(previous_time);
        self.clock = DriveClock {
            time: clock.time,
            second_began: 0,
        };
    }

    pub(crate) fn ipl(&self) -> &DiskDriveIpl {
        self.ipl.as_ref().expect("a live drive holds its IPL")
    }

    /// Take the IPL from the live drive after decoding a snapshot.
    pub(crate) fn adopt_ipl(&mut self, live: &Self) {
        self.ipl.clone_from(&live.ipl);
    }

    /// Whether `other` holds the same IPL image.
    pub(crate) fn same_ipl(&self, other: &Self) -> bool {
        self.ipl_sha256 == other.ipl_sha256
    }

    /// The cartridge interrupt line.
    pub(crate) fn interrupt(&self) -> bool {
        self.mechanic_interrupt
    }

    /// Whether the drive decodes a PI word at `address` for a load or store.
    pub(crate) fn decodes(address: PhysicalAddress) -> bool {
        Self::decodes_span(address.0, 4)
    }

    /// Whether `length` bytes from `address` all fall in one decoded region.
    pub(crate) fn decodes_span(address: u32, length: u32) -> bool {
        let Some(end) = address.checked_add(length) else {
            return false;
        };
        (REGISTER_BASE..=REGISTER_END).contains(&end) && address >= REGISTER_BASE
            || (IPL_BASE..=IPL_END).contains(&end) && address >= IPL_BASE
    }

    /// Whether a PI DMA can move `length` bytes at `address` to or from
    /// the drive: the IPL ROM toward RDRAM, a buffer either way. Transfers
    /// touching the registers are outside the model.
    pub(crate) fn dma_span(address: u32, length: u32, to_drive: bool) -> bool {
        let Some(end) = address.checked_add(length) else {
            return false;
        };
        let within = |start: u32, stop: u32| address >= start && end <= stop;
        within(REGISTER_BASE, SECTOR_BUFFER)
            || within(SECTOR_BUFFER, ASIC_BASE)
            || within(MICRO_RAM, REGISTER_END)
            || !to_drive && within(IPL_BASE, IPL_END)
    }

    /// The PI bus word at a halfword-aligned `address` the drive decodes.
    pub(crate) fn read_word(&self, address: PhysicalAddress) -> Option<u32> {
        if !Self::decodes(address) {
            return None;
        }
        let [(high, _), (low, _)] = halves(address.0, 0);
        Some((u32::from(self.read_half(high)) << 16) | u32::from(self.read_half(low)))
    }

    /// `length` bytes for a PI DMA that [`Self::dma_span`] accepted.
    pub(crate) fn dma_bytes(&self, address: u32, length: usize) -> &[u8] {
        let (bytes, offset): (&[u8], u32) = match address {
            IPL_BASE.. => (self.ipl().bytes(), address - IPL_BASE),
            MICRO_RAM.. => (&self.micro[..], address - MICRO_RAM),
            SECTOR_BUFFER.. => (&self.sector[..], address - SECTOR_BUFFER),
            _ => (&self.c2[..], address - REGISTER_BASE),
        };
        &bytes[offset as usize..offset as usize + length]
    }

    /// Store a PI DMA's bytes into a buffer that [`Self::dma_span`] accepted.
    pub(crate) fn write_dma(&mut self, address: u32, bytes: &[u8]) {
        let (buffer, offset): (&mut [u8], u32) = match address {
            MICRO_RAM.. => (&mut self.micro[..], address - MICRO_RAM),
            SECTOR_BUFFER.. => (&mut self.sector[..], address - SECTOR_BUFFER),
            _ => (&mut self.c2[..], address - REGISTER_BASE),
        };
        buffer[offset as usize..offset as usize + bytes.len()].copy_from_slice(bytes);
    }

    fn buffer_half(bytes: &[u8], offset: u32) -> u16 {
        let offset = offset as usize;
        u16::from_be_bytes([bytes[offset], bytes[offset + 1]])
    }

    fn read_half(&self, address: u32) -> u16 {
        match address {
            IPL_BASE.. => Self::buffer_half(self.ipl().bytes(), address - IPL_BASE),
            MICRO_RAM.. => Self::buffer_half(&self.micro[..], address - MICRO_RAM),
            ASIC_BASE.. => register(address).map_or(0, |index| self.read_register(index)),
            SECTOR_BUFFER.. => Self::buffer_half(&self.sector[..], address - SECTOR_BUFFER),
            _ => Self::buffer_half(&self.c2[..], address - REGISTER_BASE),
        }
    }

    fn read_register(&self, index: u32) -> u16 {
        match index {
            DATA => self.data,
            STATUS_CMD => {
                self.status | (u16::from(self.mechanic_interrupt) * STATUS_MECHANIC_INTERRUPT)
            }
            // No disk: the heads have never found a track.
            CUR_TK => 0,
            // The buffer manager never runs or reports an error; BM_STATUS
            // bit 8 echoes BM_CTL BLOCK, as in ares `io.cpp`.
            BM => (self.bm_control & BM_CTL_BLOCK) >> 1,
            ERR_SECTOR => ERR_SECTOR_NO_DISK,
            CUR_SECTOR => (u16::from(self.current_sector) << 8) | CUR_SECTOR_LOW,
            HOST_SECBYTE => u16::from(self.host_sector_bytes),
            SEC_BYTE => (u16::from(self.sector_block) << 8) | u16::from(self.sector_bytes),
            ID => self.id,
            _ => 0,
        }
    }

    /// Complete a store the PI finished at `at`.
    pub(crate) fn write_word(&mut self, address: PhysicalAddress, word: u32, at: GuestTime) {
        for (address, value) in halves(address.0, word) {
            let bytes = value.to_be_bytes();
            let (buffer, offset): (&mut [u8], u32) = match address {
                // The IPL is read-only.
                IPL_BASE.. => continue,
                MICRO_RAM.. => (&mut self.micro[..], address - MICRO_RAM),
                ASIC_BASE.. => {
                    if let Some(index) = register(address) {
                        self.write_register(index, value, at);
                    }
                    continue;
                }
                SECTOR_BUFFER.. => (&mut self.sector[..], address - SECTOR_BUFFER),
                _ => (&mut self.c2[..], address - REGISTER_BASE),
            };
            buffer[offset as usize..offset as usize + 2].copy_from_slice(&bytes);
        }
    }

    fn write_register(&mut self, index: u32, value: u16, at: GuestTime) {
        match index {
            DATA => self.data = value,
            STATUS_CMD => self.command(value, at),
            BM => self.write_bm_control(value),
            SEQ => self.micro_enable = value & SEQ_CTL_MICRO_ENABLE != 0,
            HARD_RESET if value == HARD_RESET_KEY => self.power_on(),
            HOST_SECBYTE => self.host_sector_bytes = value as u8,
            // ASIC_C1_S2 sets the sector size and sectors per block that
            // ASIC_SEC_BYTE reads back.
            C1_S2 => {
                self.sector_bytes = value as u8;
                self.sector_block = (value >> 8) as u8;
            }
            _ => {}
        }
    }

    /// BM_CTL. Without a disk the start bit (15) starts nothing, and a
    /// buffer-manager reset has no transfer to clear.
    fn write_bm_control(&mut self, value: u16) {
        self.bm_control = value
            & (BM_CTL_MODE | BM_CTL_RESET | BM_CTL_DISABLE_OR | BM_CTL_DISABLE_C1 | BM_CTL_BLOCK);
        if value & BM_CTL_CLR_MECHANIC_INTR != 0 {
            self.mechanic_interrupt = false;
        }
        self.current_sector = value as u8;
    }

    fn command(&mut self, value: u16, at: GuestTime) {
        self.errors = 0;
        self.status &= !(STATUS_MECHANIC_ERROR | STATUS_WRITE_PROTECT_ERROR);
        if self.status & STATUS_BUSY_STATE != 0 {
            return;
        }
        self.status |= STATUS_BUSY_STATE;
        let mut ticks = RESPONSE_TICKS;
        match value {
            command::NOP | command::SET_STANDBY | command::SET_SLEEP => {}
            command::READ_SEEK
            | command::WRITE_SEEK
            | command::RECALIBRATION
            | command::START
            | command::STANDBY
            | command::INDEX_LOCK_RETRY => self.errors |= error::SELF_DIAGNOSTIC,
            command::SLEEP => {
                let stopped = STATUS_HEAD_RETRACTED | STATUS_MOTOR_NOT_SPINNING;
                if self.status & stopped != stopped {
                    ticks = SLEEP_TICKS;
                }
                self.status |= stopped;
            }
            command::CLEAR_CHANGE_FLAG => self.status &= !STATUS_DISK_CHANGE,
            command::CLEAR_RESET_FLAG => {
                self.status &= !(STATUS_DISK_CHANGE | STATUS_RESET_STATE);
            }
            command::READ_VERSION => {
                self.data = if self.data & 1 == 0 { 0x0114 } else { 0x5300 };
            }
            command::SET_DISK_TYPE => self.disk_type = (self.data & 0xf) as u8,
            command::REQUEST_STATUS => self.data = (self.data & !0x7f) | self.errors,
            command::SET_RTC_YEAR_MONTH
            | command::SET_RTC_DAY_HOUR
            | command::SET_RTC_MINUTE_SECOND => {
                self.clock.update(at);
                let pair = usize::from(value - command::SET_RTC_YEAR_MONTH) * 2;
                self.clock.write(pair, self.data);
            }
            command::GET_RTC_YEAR_MONTH
            | command::GET_RTC_DAY_HOUR
            | command::GET_RTC_MINUTE_SECOND => {
                self.clock.update(at);
                let pair = usize::from(value - command::GET_RTC_YEAR_MONTH) * 2;
                self.data = self.clock.read(pair);
            }
            command::SET_LED_BLINK_RATE => {}
            command::READ_PROGRAM_VERSION => self.data = 0x0003,
            _ => self.errors |= error::UNDEFINED_COMMAND,
        }
        if self.errors != 0 {
            self.status |= STATUS_MECHANIC_ERROR;
        }
        self.response = Some(GuestTime::from_ticks(at.ticks() + ticks));
    }

    /// The tick at which the command in progress completes.
    pub(crate) fn next_due(&self) -> Option<u64> {
        self.response.map(GuestTime::ticks)
    }

    /// Complete a command whose response is due at `time`.
    pub(crate) fn advance(&mut self, time: GuestTime) {
        if self.response.is_some_and(|due| due <= time) {
            self.response = None;
            self.status &= !STATUS_BUSY_STATE;
            self.mechanic_interrupt = true;
        }
    }

    /// Hash the drive's guest-visible state.
    pub(crate) fn hash_state(&self, hash: &mut Sha256) {
        hash.update(b"64DD\0");
        hash.update(self.ipl_sha256);
        hash.update(&self.c2[..]);
        hash.update(&self.sector[..]);
        hash.update(&self.micro[..]);
        for value in [
            self.data,
            self.status,
            self.errors,
            self.bm_control,
            self.id,
        ] {
            hash.update(value.to_be_bytes());
        }
        hash.update([
            self.current_sector,
            u8::from(self.micro_enable),
            self.host_sector_bytes,
            self.sector_bytes,
            self.sector_block,
            self.disk_type,
            u8::from(self.mechanic_interrupt),
        ]);
        hash.update(self.clock.time);
        hash.update(self.clock.second_began.to_be_bytes());
        hash.update(
            self.response
                .map_or(u64::MAX, GuestTime::ticks)
                .to_be_bytes(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clock(time: [u8; 6]) -> DriveClock {
        DriveClock {
            time,
            second_began: 0,
        }
    }

    fn after(mut clock: DriveClock, ticks: u64) -> DriveClock {
        clock.update(GuestTime::from_ticks(ticks));
        clock
    }

    const SECOND: u64 = crate::GUEST_TICKS_PER_SECOND;

    #[test]
    fn the_clock_carries_each_field_into_the_next() {
        for (before, expected) in [
            (
                [0x99, 0x12, 0x31, 0x23, 0x59, 0x59],
                [0x00, 0x01, 0x01, 0x00, 0x00, 0x00],
            ),
            (
                [0x24, 0x02, 0x28, 0x23, 0x59, 0x59],
                [0x24, 0x02, 0x29, 0x00, 0x00, 0x00],
            ),
            (
                [0x23, 0x02, 0x28, 0x23, 0x59, 0x59],
                [0x23, 0x03, 0x01, 0x00, 0x00, 0x00],
            ),
            (
                [0x00, 0x02, 0x29, 0x23, 0x59, 0x59],
                [0x00, 0x03, 0x01, 0x00, 0x00, 0x00],
            ),
            (
                [0x05, 0x04, 0x30, 0x23, 0x59, 0x59],
                [0x05, 0x05, 0x01, 0x00, 0x00, 0x00],
            ),
            (
                [0x05, 0x01, 0x31, 0x09, 0x59, 0x59],
                [0x05, 0x01, 0x31, 0x10, 0x00, 0x00],
            ),
            (
                [0x05, 0x01, 0x09, 0x19, 0x19, 0x09],
                [0x05, 0x01, 0x09, 0x19, 0x19, 0x10],
            ),
        ] {
            assert_eq!(after(clock(before), SECOND).time, expected, "{before:x?}");
        }
    }

    #[test]
    fn the_clock_counts_only_whole_seconds_and_keeps_the_rest() {
        let start = clock([0x00, 0x01, 0x01, 0x00, 0x00, 0x00]);
        let early = after(start, SECOND - 1);
        assert_eq!(early, start);
        let later = after(early, 2 * SECOND + SECOND / 2);
        assert_eq!(later.time, [0x00, 0x01, 0x01, 0x00, 0x00, 0x02]);
        assert_eq!(later.second_began, 2 * SECOND);
        assert_eq!(after(later, 3 * SECOND).time[5], 0x03);
        assert_eq!(after(start, 3_600 * SECOND).time[3..], [0x01, 0x00, 0x00]);
    }

    #[test]
    fn a_carried_clock_counts_the_old_machines_whole_seconds() {
        let old = DiskDrive {
            clock: clock([0x99, 0x12, 0x31, 0x23, 0x59, 0x58]),
            ..DiskDrive::new(test_ipl())
        };
        let mut new = DiskDrive::new(test_ipl());
        new.carry_clock(&old, GuestTime::from_ticks(2 * SECOND + SECOND / 2));
        assert_eq!(new.clock.time, [0x00, 0x01, 0x01, 0x00, 0x00, 0x00]);
        assert_eq!(new.clock.second_began, 0);
    }

    #[test]
    fn every_clock_command_brings_the_clock_up_to_date() {
        for (command, expected) in [
            (command::GET_RTC_YEAR_MONTH, 0x0001),
            (command::GET_RTC_DAY_HOUR, 0x0100),
            (command::GET_RTC_MINUTE_SECOND, 0x0000),
        ] {
            let mut drive = DiskDrive {
                clock: clock([0x99, 0x12, 0x31, 0x23, 0x59, 0x59]),
                ..DiskDrive::new(test_ipl())
            };
            drive.command(command, GuestTime::from_ticks(SECOND));
            assert_eq!(drive.data, expected, "{command:#x}");
        }
    }

    fn test_ipl() -> DiskDriveIpl {
        let mut bytes = vec![0; IPL_BYTES];
        bytes[..4].copy_from_slice(&DiskDriveIpl::SIGNATURE);
        DiskDriveIpl::new(Arc::from(bytes)).unwrap()
    }

    #[test]
    fn an_invalid_time_stops_the_clock() {
        for time in [
            [0x00, 0x13, 0x01, 0x00, 0x00, 0x00],
            [0x00, 0x00, 0x01, 0x00, 0x00, 0x00],
            [0x01, 0x02, 0x29, 0x00, 0x00, 0x00],
            [0x00, 0x04, 0x31, 0x00, 0x00, 0x00],
            [0x00, 0x01, 0x01, 0x24, 0x00, 0x00],
            [0x00, 0x01, 0x01, 0x00, 0x0a, 0x00],
            [0xa0, 0x01, 0x01, 0x00, 0x00, 0x00],
        ] {
            let stopped = after(clock(time), 5 * SECOND);
            assert_eq!(stopped.time, time, "{time:x?}");
        }
    }
}
