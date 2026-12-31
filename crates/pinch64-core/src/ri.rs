// SPDX-License-Identifier: GPL-3.0-or-later

use crate::{GuestTime, Machine, PhysicalAddress};
use sha2::{Digest, Sha256};
use std::ops::Range;

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
enum CurrentControl {
    Unloaded,
    Manual(u8),
    Automatic,
}

const DEVICE_ENABLE: u32 = 1 << 25;
const AUTO_CURRENT_AND_VALUE: u32 = 0x80c0_c0c0;
const CURRENT_BITS: [u32; 6] = [6, 14, 22, 7, 15, 23];
// Ares uses powered-chip thresholds in 8..=11 and 14..=17. Use the
// lower endpoints as fixed reference parameters for both modeled chips.
const CURRENT_LOW: u8 = 8;
const CURRENT_STABLE: u8 = 14;
const CHIP_SHIFT: u32 = 21;
const CHIP_BYTES: usize = 1 << CHIP_SHIFT;
/// Two base devices plus the Expansion Pak's two.
const MAX_CHIPS: usize = 4;
const BASE_CHIPS: usize = 2;
const REGISTER_APERTURE: u32 = 0x03f0_0000;
const BANK_BYTES: usize = 1 << 20;
const ROW_BYTES: usize = 1 << 11;
const BANKS: usize = MAX_CHIPS * CHIP_BYTES / BANK_BYTES;

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
struct BankRow {
    index: u16,
    source: RowSource,
}

#[derive(Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
enum RowSource {
    Read,
    WriteBack,
    Video,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RowAccess {
    Hit,
    Change,
    ChangeAfterWriteBack,
}

/// Restore a speculative instruction fetch's effect on refill timing.
pub(crate) struct DisplacedRow {
    bank: u8,
    row: BankRow,
}

/// Whether a physical address lies in the RDRAM chip register aperture,
/// whatever the RI or MI state decodes there.
pub(crate) fn in_register_aperture(physical: PhysicalAddress) -> bool {
    (REGISTER_APERTURE..=0x03ff_ffff).contains(&physical.0)
}

/// Address decoding from the RI state at a memory access.
#[derive(Clone, Copy)]
pub(crate) enum RdramMap {
    Linear(usize),
    Chips {
        selected: [Option<u32>; MAX_CHIPS],
        /// The RI is in its standard chip-bus mode, so memory-space requests
        /// reach the devices and `selected` names every one that can answer.
        bus_active: bool,
        current: [u8; MAX_CHIPS],
        time: GuestTime,
    },
}

impl RdramMap {
    #[inline]
    pub(crate) fn range(&self, physical: PhysicalAddress, length: usize) -> Option<Range<usize>> {
        let chips = match self {
            Self::Linear(bytes) => return Machine::ram_range(*bytes, physical, length),
            Self::Chips { selected, .. } => selected,
        };
        if physical.0 >= REGISTER_APERTURE || length > (REGISTER_APERTURE - physical.0) as usize {
            return None;
        }
        let id = physical.0 >> CHIP_SHIFT;
        let chip = chips.iter().position(|&selected| selected == Some(id))?;
        // At most 8 MiB of backing plus a length bounded by the 63 MiB aperture.
        let start = chip * CHIP_BYTES + (physical.0 as usize & (CHIP_BYTES - 1));
        let end = start + length;
        if end <= (chip + 1) * CHIP_BYTES {
            return Some(start..end);
        }
        Self::spanning_range(chips, chip, id, start..end)
    }

    // Keep the additional first-match searches off the single-chip path.
    #[inline(never)]
    fn spanning_range(
        chips: &[Option<u32>],
        chip: usize,
        id: u32,
        bytes: Range<usize>,
    ) -> Option<Range<usize>> {
        // A duplicate in an earlier slot can shadow an otherwise
        // consecutive mapping anywhere in the span.
        for next in chip + 1..bytes.end.div_ceil(CHIP_BYTES) {
            let region = id + (next - chip) as u32;
            let first = chips.iter().position(|&slot| slot == Some(region))?;
            if first != next {
                return None;
            }
        }
        Some(bytes)
    }

    /// Whether every RAM byte reads unchanged at its own physical address:
    /// linear decoding, or chips mapped in order at stable current.
    pub(crate) fn is_identity(self, ram_bytes: usize) -> bool {
        match self {
            Self::Linear(bytes) => bytes == ram_bytes,
            // The same answer as `range(0, ram_bytes) == Some(0..ram_bytes)`
            // with stable current, without the general span search: each
            // chip the RAM covers is selected in its own slot. Even empty
            // RAM needs chip 0 in slot 0.
            Self::Chips {
                selected, current, ..
            } => {
                let chips = ram_bytes.div_ceil(CHIP_BYTES);
                chips <= MAX_CHIPS
                    && (0..chips.max(1)).all(|chip| selected[chip] == Some(chip as u32))
                    && current[..chips]
                        .iter()
                        .all(|&level| level >= CURRENT_STABLE)
            }
        }
    }

    pub(crate) fn copy_read(self, ram: &[u8], range: Range<usize>, output: &mut [u8]) {
        let start = range.start;
        let last = range.end.saturating_sub(1);
        output.copy_from_slice(&ram[range]);
        let Self::Chips { current, time, .. } = self else {
            return;
        };
        // A full renderer refresh can span every installed chip. Stable
        // endpoints alone say nothing about the devices between them.
        if output.is_empty()
            || current[start >> CHIP_SHIFT..=last >> CHIP_SHIFT]
                .iter()
                .all(|&level| level >= CURRENT_STABLE)
        {
            return;
        }
        for (offset, byte) in output.iter_mut().enumerate() {
            let backing = start + offset;
            let level = current[backing >> CHIP_SHIFT];
            if level >= CURRENT_STABLE || *byte == 0 {
                continue;
            }
            if level <= CURRENT_LOW {
                *byte = 0;
                continue;
            }
            let threshold =
                u16::from(level - CURRENT_LOW) * 256 / u16::from(CURRENT_STABLE - CURRENT_LOW);
            // Guest time and chip backing give reproducible samples without
            // a host random source or a separate mutable generator state.
            let mut hash = Sha256::new();
            hash.update(b"pinch64/rdram-current/v1\0");
            hash.update(time.ticks().to_be_bytes());
            hash.update((backing as u32).to_be_bytes());
            let samples = hash.finalize();
            for (bit, &sample) in samples[..8].iter().enumerate() {
                if u16::from(sample) >= threshold {
                    *byte &= !(1 << bit);
                }
            }
        }
    }

    pub(crate) fn contains_cached_address(self, physical: PhysicalAddress, length: usize) -> bool {
        match self {
            Self::Linear(bytes) => Machine::ram_range(bytes, physical, length).is_some(),
            // Cache hits do not check which chip currently answers the address.
            // Misses still resolve the backing for the requested line.
            Self::Chips { .. } => (physical.0 as usize)
                .checked_add(length)
                .is_some_and(|end| end <= REGISTER_APERTURE as usize),
        }
    }

    /// Whether a memory-space access reaches the RDRAM bus where no device
    /// answers any of its bytes. Such a read returns zero and a write is
    /// ignored, as when the boot code probes past the installed modules.
    pub(crate) fn unanswered(self, physical: PhysicalAddress, length: usize) -> bool {
        let Self::Chips {
            selected,
            bus_active: true,
            ..
        } = self
        else {
            return false;
        };
        let start = physical.0 as usize;
        length > 0
            && start
                .checked_add(length)
                .is_some_and(|end| end <= REGISTER_APERTURE as usize)
            && (physical.0 >> CHIP_SHIFT..=(start + length - 1) as u32 >> CHIP_SHIFT)
                .all(|id| !selected.contains(&Some(id)))
    }

    pub(crate) fn covers(self, start: u32, end: u32) -> bool {
        match self {
            Self::Linear(bytes) => (end as usize) <= bytes && start <= end,
            Self::Chips { selected, .. } => {
                start < end
                    && end <= REGISTER_APERTURE
                    && (start >> CHIP_SHIFT..=(end - 1) >> CHIP_SHIFT)
                        .all(|id| selected.contains(&Some(id)))
            }
        }
    }

    /// Whether a PI transfer may access every byte of the span. On the active
    /// chip bus, bytes that no chip answers read as zero and drop writes, as
    /// in [`Self::unanswered`]. PI_DRAM_ADDR holds 24 bits, so a span with
    /// such bytes must end before its last doubleword.
    pub(crate) fn serves_pi_dma(self, start: u32, end: u32) -> bool {
        const LAST_DOUBLEWORD: u32 = 0x00ff_fff8;
        self.covers(start, end)
            || matches!(
                self,
                Self::Chips {
                    bus_active: true,
                    ..
                }
            ) && start < end
                && end <= LAST_DOUBLEWORD
    }
}

#[derive(Clone, Copy)]
enum ChipRegister {
    DeviceType,
    DeviceId,
    /// Shared by every chip: the RI programs it only through the broadcast.
    Delay,
    Mode,
    RefreshRow,
    RasInterval,
    DeviceManufacturer,
    /// RefInterval, MinInterval, AddressSelect and the six reserved words.
    /// No store the model accepts changes them, so they hold their reset zero.
    Unwritten,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Chip {
    device_id: u32,
    mode: u32,
    refresh_row: u32,
    ras_interval: u32,
}

impl Chip {
    fn device_number(self) -> u32 {
        (self.device_id >> 26)
            | ((self.device_id >> 17) & 0x40)
            | ((self.device_id >> 1) & 0x7f80)
            | ((self.device_id << 8) & 0x8000)
    }

    fn addressed_by(self, select: u32) -> bool {
        // A 2 MiB device ignores address bit 20, the low device-number bit.
        (self.device_number() ^ select) & !1 == 0
    }

    fn enabled(self) -> bool {
        self.mode & DEVICE_ENABLE != 0
    }

    fn current(self) -> u8 {
        let raw = CURRENT_BITS
            .into_iter()
            .enumerate()
            .fold(0, |word, (bit, pin)| {
                word | (((self.mode >> pin) & 1) as u8) << bit
            });
        raw ^ 0x3f
    }

    fn read(self, register: ChipRegister, delay: u32) -> u32 {
        match register {
            ChipRegister::DeviceType => 0xb419_0010, // 2 MiB with the ninth bit
            ChipRegister::DeviceId => self.device_id,
            // The low bits of AckWinDelay, ReadDelay, AckDelay and WriteDelay
            // are fixed at 3, 3, 2 and 3.
            ChipRegister::Delay => delay | 0x0303_0203,
            ChipRegister::Mode => self.mode ^ 0xc0c0_c0c0,
            ChipRegister::RefreshRow => self.refresh_row,
            ChipRegister::RasInterval => self.ras_interval,
            ChipRegister::DeviceManufacturer => 0x0000_0500, // NEC in bus byte order
            ChipRegister::Unwritten => 0,
        }
    }

    fn write(&mut self, register: ChipRegister, value: u32) {
        match register {
            ChipRegister::DeviceId => self.device_id = value & 0xfc80_ff80,
            // SkipValue (bit 28) reads zero.
            ChipRegister::Mode => self.mode = value & (0x6f08_0000 | AUTO_CURRENT_AND_VALUE),
            ChipRegister::RefreshRow => self.refresh_row = value & 0xfe08_0300,
            ChipRegister::RasInterval => self.ras_interval = value & 0x1f1f_1f1f,
            ChipRegister::DeviceType
            | ChipRegister::DeviceManufacturer
            | ChipRegister::Delay
            | ChipRegister::Unwritten => {}
        }
    }
}

/// Digital RDRAM-interface controls in the cold cartridge profile.
#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
pub(crate) struct RdramInterface {
    mode: u8,
    config: u8,
    select: u8,
    refresh: u32,
    current: CurrentControl,
    broadcast_delay: Option<u32>,
    route_chip_data: bool,
    /// A memory access reached the chip bus without a device acknowledging it.
    /// RI_ERROR.Ack stays set until a write to RI_ERROR.
    unacknowledged: bool,
    /// Last qualified CPU or VI transfer per 1 MiB bank of installed RAM.
    /// Unknown after other transfers. This is not RI_BANK_STATUS.
    bank_rows: [Option<BankRow>; BANKS],
    // Two 2 MiB devices, or four with the Expansion Pak, in chain order.
    // Entries past `installed` stay at reset and never respond.
    chips: [Chip; MAX_CHIPS],
    installed: usize,
    /// The chip decode that [`Self::memory_map`] reports, derived from the
    /// fields above whenever a method changes them. Every CPU memory access
    /// needs it, and the chips change only through rare RI programming.
    /// Not persisted: [`Self::finish_decode`] derives it again.
    #[serde(skip)]
    decode: ChipDecode,
}

/// The time-independent part of [`RdramMap::Chips`].
#[derive(Clone, Copy, Default)]
struct ChipDecode {
    selected: [Option<u32>; MAX_CHIPS],
    bus_active: bool,
    current: [u8; MAX_CHIPS],
}

impl Default for RdramInterface {
    fn default() -> Self {
        let mut ri = Self {
            mode: 0x0c, // STOP_R and STOP_T are enabled at power-on.
            config: 0,
            select: 0,
            refresh: 0,
            current: CurrentControl::Unloaded,
            broadcast_delay: None,
            route_chip_data: false,
            unacknowledged: false,
            bank_rows: [None; BANKS],
            chips: [Chip::default(); MAX_CHIPS],
            installed: BASE_CHIPS,
            decode: ChipDecode {
                selected: [None; MAX_CHIPS],
                bus_active: false,
                current: [0; MAX_CHIPS],
            },
        };
        ri.refresh_decode();
        ri
    }
}

impl RdramInterface {
    /// Compare a demand fill or word read with the previous 2 KiB row
    /// in its bank, if known.
    pub(crate) fn read_fill(
        &mut self,
        physical: PhysicalAddress,
        start: usize,
    ) -> Option<RowAccess> {
        // Remapped chips can respond above the eight tracked MiB.
        if physical.0 as usize >= BANK_BYTES * BANKS {
            self.forget_read_row(start);
            return None;
        }
        let bank = start / BANK_BYTES;
        let index = (start % BANK_BYTES / ROW_BYTES) as u16;
        let previous = self.bank_rows[bank].replace(BankRow {
            index,
            source: RowSource::Read,
        })?;
        if previous.index == index {
            // VI displaces other pages. There is no corresponding evidence
            // that a VI transfer primes a fast CPU fill on its own page.
            (previous.source != RowSource::Video).then_some(RowAccess::Hit)
        } else if previous.source == RowSource::WriteBack {
            Some(RowAccess::ChangeAfterWriteBack)
        } else {
            Some(RowAccess::Change)
        }
    }

    pub(crate) fn video_read(&mut self, start: usize) {
        self.bank_rows[start / BANK_BYTES] = Some(BankRow {
            index: (start % BANK_BYTES / ROW_BYTES) as u16,
            source: RowSource::Video,
        });
    }

    /// For identity-mapped RDRAM only. The victim page is the one left
    /// open in a shared bank. This ordering only describes timing history.
    pub(crate) fn dirty_fill(
        &mut self,
        incoming: PhysicalAddress,
        victim: PhysicalAddress,
    ) -> (Option<RowAccess>, bool) {
        let start = incoming.0 as usize;
        let old = victim.0 as usize;
        let prior = self.read_fill(incoming, start);
        self.bank_rows[old / BANK_BYTES] = Some(BankRow {
            index: (old % BANK_BYTES / ROW_BYTES) as u16,
            source: RowSource::WriteBack,
        });
        (prior, start / BANK_BYTES == old / BANK_BYTES)
    }

    pub(crate) fn forget_read_row(&mut self, start: usize) -> Option<DisplacedRow> {
        let bank = start / BANK_BYTES;
        self.bank_rows[bank].take().map(|row| DisplacedRow {
            bank: bank as u8,
            row,
        })
    }

    pub(crate) fn restore_read_row(&mut self, previous: DisplacedRow) {
        self.bank_rows[usize::from(previous.bank)] = Some(previous.row);
    }

    pub(crate) fn forget_read_rows(&mut self) {
        self.bank_rows = [None; BANKS];
    }

    /// Extend the chain with the Expansion Pak's two devices.
    pub(crate) fn install_expansion_pak(&mut self) {
        self.installed = MAX_CHIPS;
        self.refresh_decode();
    }

    /// Finish decoded snapshot state: refuse a chain of an unsupported size,
    /// then derive the chip decode the snapshot does not persist.
    pub(crate) fn finish_decode(&mut self) -> bool {
        if ![BASE_CHIPS, MAX_CHIPS].contains(&self.installed)
            || self.bank_rows.iter().enumerate().any(|(bank, row)| {
                row.is_some_and(|row| {
                    bank * BANK_BYTES >= self.installed_bytes()
                        || usize::from(row.index) >= BANK_BYTES / ROW_BYTES
                })
            })
        {
            return false;
        }
        self.refresh_decode();
        true
    }

    pub(crate) fn installed_bytes(&self) -> usize {
        self.installed * CHIP_BYTES
    }

    fn installed_chips(&self) -> &[Chip] {
        &self.chips[..self.installed]
    }

    pub(crate) fn enable_chip_routing(&mut self) {
        self.forget_read_rows();
        self.route_chip_data = true;
        self.refresh_decode();
    }

    pub(crate) fn memory_map(&self, ram_bytes: usize, time: GuestTime) -> RdramMap {
        if !self.route_chip_data {
            return RdramMap::Linear(ram_bytes);
        }
        debug_assert!(
            self.decode_is_current(),
            "an RI method changed the chip decode without refreshing it"
        );
        let ChipDecode {
            selected,
            bus_active,
            current,
        } = self.decode;
        RdramMap::Chips {
            selected,
            bus_active,
            current,
            time,
        }
    }

    fn derive_decode(&self) -> ChipDecode {
        let bus_active = self.chip_bus_active();
        let mut selected = [None; MAX_CHIPS];
        if bus_active {
            for (slot, chip) in selected.iter_mut().zip(self.installed_chips()) {
                *slot = chip.enabled().then_some(chip.device_number() >> 1);
            }
        }
        ChipDecode {
            selected,
            bus_active,
            current: self.chips.map(Chip::current),
        }
    }

    /// Call after any change to the mode, select, broadcast delay or chips.
    fn refresh_decode(&mut self) {
        self.decode = self.derive_decode();
    }

    fn decode_is_current(&self) -> bool {
        let (cached, derived) = (self.decode, self.derive_decode());
        cached.selected == derived.selected
            && cached.bus_active == derived.bus_active
            && cached.current == derived.current
    }

    fn chip_bus_active(&self) -> bool {
        self.broadcast_delay.is_some() && self.mode & 3 == 2 && self.select == 0x14
    }

    /// Record a memory access that no chip acknowledged.
    pub(crate) fn record_unacknowledged(&mut self) {
        self.unacknowledged = true;
    }

    /// Nominal refresh at VI HSYNC (N64brew RI r5302). Accu64 #1230
    /// observes alternating BANK even without scanout. In #1231 the
    /// addressed RefRow bank agrees when the bracketing RI reads agree.
    /// No data-bus delay or row-number progression is modeled here.
    pub(crate) fn refresh_lines(&mut self, lines: u64) {
        const ENABLE: u32 = 1 << 17;
        const BANK: u32 = 1 << 16;
        const REF_ROW_BANK: u32 = 1 << 19;
        if self.refresh & ENABLE == 0 {
            return;
        }
        if lines & 1 != 0 {
            self.refresh ^= BANK;
        }
        if self.chip_bus_active() {
            let bank = (self.refresh & BANK) << 3;
            for chip in &mut self.chips[..self.installed] {
                if chip.enabled() {
                    chip.refresh_row = (chip.refresh_row & !REF_ROW_BANK) | bank;
                }
            }
        }
    }

    pub(crate) fn read_word(&self, physical: PhysicalAddress) -> Option<u32> {
        let value = match physical.0 & 0xfff0_001f {
            0x0470_0000 => u32::from(self.mode),
            0x0470_0004 => u32::from(self.config),
            // N64brew RDRAM Interface r5302, RI_CURRENT_LOAD mirrors RI_ERROR.Ack.
            0x0470_0008 => {
                u32::from(0x06 | (self.mode & 0x08) | (self.select & 0x10))
                    | u32::from(self.unacknowledged)
            }
            0x0470_000c => u32::from(self.select),
            0x0470_0010 => self.refresh,
            _ => return None,
        };
        Some(value)
    }

    pub(crate) fn write_word(&mut self, physical: PhysicalAddress, value: u32) -> bool {
        match physical.0 & 0xfff0_001f {
            // Reset after programming Delay requires the device reset timing.
            0x0470_0000 if self.broadcast_delay.is_none() || value & 3 != 0 => {
                self.forget_read_rows();
                self.mode = value as u8 & 0x0f;
            }
            0x0470_0004 => self.config = value as u8 & 0x7f,
            0x0470_0008 => {
                // The store strobes the configured RAC input regardless of its data.
                self.current = if self.config & 0x40 == 0 {
                    CurrentControl::Manual(self.config & 0x3f)
                } else {
                    CurrentControl::Automatic
                };
            }
            0x0470_000c => {
                self.forget_read_rows();
                self.select = value as u8;
            }
            0x0470_0010 => {
                // Delay bytes followed by bank, enable, optimize and the four-bank mask.
                self.refresh = value & 0x007f_ffff;
            }
            // Any write clears all errors. Only MissingAck is tracked.
            0x0470_0018 => self.unacknowledged = false,
            _ => return false,
        }
        self.refresh_decode();
        true
    }

    pub(crate) fn write_broadcast_delay(
        &mut self,
        physical: PhysicalAddress,
        word: u32,
        repeat_length: Option<u32>,
    ) -> bool {
        // Broadcast register space mirrors each 16-word group below Row space.
        if physical.0 & 0xfff8_023f != 0x03f8_0008
            || self.mode & 3 != 2
            || self.select != 0x14
            || matches!(self.current, CurrentControl::Unloaded)
        {
            return false;
        }
        let sampled = if self.broadcast_delay.is_none() {
            if repeat_length.is_none_or(|length| length < 16) {
                return false;
            }
            // At reset the chips sample across repeated 32-bit words.
            word.rotate_left(16)
        } else {
            word
        };
        // The modeled steady bus phase requires WriteDelay = 1.
        if sampled & 0x38 != 0x08 {
            return false;
        }
        self.broadcast_delay = Some(sampled & 0x3838_1838);
        self.forget_read_rows();
        self.refresh_decode();
        true
    }

    fn chip_register(&self, physical: PhysicalAddress) -> Option<ChipRegister> {
        let address = physical.0;
        if !self.chip_bus_active()
            || !(REGISTER_APERTURE..=0x03ff_ffff).contains(&address)
            || address & 0x200 != 0
        {
            return None;
        }
        Some(match address & 0x3f {
            0x00 => ChipRegister::DeviceType,
            0x04 => ChipRegister::DeviceId,
            0x08 => ChipRegister::Delay,
            0x0c => ChipRegister::Mode,
            0x14 => ChipRegister::RefreshRow,
            0x18 => ChipRegister::RasInterval,
            0x24 => ChipRegister::DeviceManufacturer,
            _ => ChipRegister::Unwritten,
        })
    }

    fn selected_chip(&self, physical: PhysicalAddress) -> Option<usize> {
        let select = (physical.0 >> 10) & 0x1ff;
        let chips = self.installed_chips();
        let nearest_disabled = chips.iter().position(|chip| !chip.enabled());
        chips.iter().enumerate().position(|(index, chip)| {
            (chip.enabled() || Some(index) == nearest_disabled) && chip.addressed_by(select)
        })
    }

    pub(crate) fn read_chip_word(&self, physical: PhysicalAddress, upper: bool) -> Option<u32> {
        // The current model has no open rows. Keep the reset value at
        // the directed Row word, distinct from DeviceType at offset 0.
        if !upper
            && self.chip_bus_active()
            && in_register_aperture(physical)
            && physical.0 & 0x0008_03ff == 0x200
        {
            return Some(0);
        }
        self.read_register_word(physical, upper)
    }

    fn read_register_word(&self, physical: PhysicalAddress, upper: bool) -> Option<u32> {
        let register = self.chip_register(physical)?;
        if physical.0 & 0x0008_0000 != 0 {
            return None; // Broadcast space is write-only.
        }
        if !upper && physical.0 & 4 != 0 {
            return Some(0); // Only Upper routes an odd-word read.
        }
        Some(
            self.selected_chip(physical)
                .map(|index| self.chips[index])
                .filter(|chip| chip.enabled())
                .map_or(0, |chip| {
                    chip.read(register, self.broadcast_delay.unwrap_or_default())
                }),
        )
    }

    /// Bytes of the chip register aperture as CPU loads and data-cache line
    /// fills see them: each bus word is a [`Self::read_register_word`].
    pub(crate) fn read_chip_bytes(
        &self,
        physical: PhysicalAddress,
        bytes: &mut [u8],
        upper: bool,
    ) -> bool {
        let start = physical.0 & !3;
        let Some(end) = physical.0.checked_add(bytes.len() as u32) else {
            return false;
        };
        let mut word_address = start;
        while word_address < end {
            let Some(word) = self.read_register_word(PhysicalAddress(word_address), upper) else {
                return false;
            };
            for (lane, byte) in word.to_be_bytes().into_iter().enumerate() {
                let at = word_address + lane as u32;
                if (physical.0..end).contains(&at) {
                    bytes[(at - physical.0) as usize] = byte;
                }
            }
            word_address += 4;
        }
        true
    }

    pub(crate) fn write_chip_word(&mut self, physical: PhysicalAddress, value: u32) -> bool {
        let Some(register) = self.chip_register(physical) else {
            return false;
        };
        if matches!(register, ChipRegister::Delay | ChipRegister::Unwritten) {
            // Delay changes only through the broadcast; the rest are unmodeled.
            return false;
        }
        if !self.route_chip_data
            && matches!(register, ChipRegister::Mode)
            && value & AUTO_CURRENT_AND_VALUE != 0
        {
            return false;
        }
        if physical.0 & 0x0008_0000 != 0 {
            for chip in &mut self.chips[..self.installed] {
                chip.write(register, value);
            }
        } else if let Some(index) = self.selected_chip(physical) {
            self.chips[index].write(register, value);
        }
        self.forget_read_rows();
        self.refresh_decode();
        true
    }

    /// Whether an MI Repeat of `length` bytes from `physical` reaches only
    /// DeviceManufacturer and the reserved words after it. The chips
    /// ignore those writes, so only Repeat changes.
    pub(crate) fn repeat_changes_nothing(&self, physical: PhysicalAddress, length: u32) -> bool {
        let group = physical.0 & 0x3f;
        self.chip_register(physical).is_some() && group >= 0x24 && (group & !7) + length <= 0x40
    }

    pub(crate) fn hash_state(&self, hash: &mut Sha256) {
        let current = match self.current {
            CurrentControl::Unloaded => 0x80,
            CurrentControl::Manual(value) => value,
            CurrentControl::Automatic => 0x40,
        };
        let mut state = [self.mode, self.config, self.select, current, 0, 0, 0, 0];
        state[4..].copy_from_slice(&self.broadcast_delay.unwrap_or_default().to_be_bytes());
        hash.update(state);
        if self.unacknowledged {
            hash.update(b"RIACK\0");
        }
        if self.bank_rows.iter().any(Option::is_some) {
            hash.update(b"RIROW\0");
            for row in self.bank_rows {
                let code = row.map_or(u16::MAX, |row| {
                    row.index
                        | match row.source {
                            RowSource::Read => 0,
                            RowSource::WriteBack => 1 << 15,
                            RowSource::Video => 1 << 14,
                        }
                });
                hash.update(code.to_be_bytes());
            }
        }
        let chips = self.installed_chips();
        if chips.iter().any(|&chip| chip != Chip::default()) {
            hash.update(b"RICH\0");
            for chip in chips {
                hash.update(chip.device_id.to_be_bytes());
                hash.update(chip.mode.to_be_bytes());
                hash.update(chip.refresh_row.to_be_bytes());
            }
            if chips.iter().any(|chip| chip.ras_interval != 0) {
                hash.update(b"RIRA\0");
                for chip in chips {
                    hash.update(chip.ras_interval.to_be_bytes());
                }
            }
        }
        if self.refresh != 0 {
            hash.update(b"RIRF\0");
            hash.update(self.refresh.to_be_bytes());
        }
        if self.route_chip_data {
            hash.update(b"RIDM\0");
        }
        if self.installed != BASE_CHIPS {
            hash.update(b"RIXP\0");
        }
    }
}

/// Rejection when installing the Expansion Pak.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExpansionPakError {
    /// The machine has no cartridge RDRAM interface.
    NoCartridge,
    /// Guest execution already started; the memory size is a launch choice.
    NotCold,
}

impl std::fmt::Display for ExpansionPakError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::NoCartridge => "the machine has no cartridge RDRAM interface",
            Self::NotCold => "guest execution has already started",
        })
    }
}

impl std::error::Error for ExpansionPakError {}

impl crate::Machine {
    /// Install the Expansion Pak on a cold cartridge launch.
    ///
    /// RDRAM grows from two to four 2 MiB devices on the same RI chain.
    /// Boot code discovers and maps the extra devices as guest code.
    pub fn install_expansion_pak(&mut self) -> Result<(), ExpansionPakError> {
        let ri = self.ri.as_mut().ok_or(ExpansionPakError::NoCartridge)?;
        if self.cpu.time.ticks() != 0 {
            return Err(ExpansionPakError::NotCold);
        }
        ri.install_expansion_pak();
        let bytes = ri.installed_bytes();
        let mut ram = vec![0; bytes].into_boxed_slice();
        ram[..self.ram.len()].copy_from_slice(&self.ram);
        self.ram = ram;
        if let Some(hidden) = self.hidden_rdram.as_mut() {
            let mut grown = crate::dp::power_on_hidden_rdram(bytes);
            grown[..hidden.values().len()].copy_from_slice(hidden.values());
            *hidden = crate::hidden_rdram::HiddenRdram::new(grown);
        }
        self.forget_fast_ram(bytes);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broadcast_delay_samples_the_rotated_word_and_keeps_only_programmable_fields() {
        let mut ri = RdramInterface::default();
        let delay = PhysicalAddress(0x03f8_0008);
        assert!(ri.write_word(PhysicalAddress(0x0470_0004), 0x40));
        assert!(ri.write_word(PhysicalAddress(0x0470_0008), 0));
        assert!(ri.write_word(PhysicalAddress(0x0470_000c), 0x14));
        assert!(ri.write_word(PhysicalAddress(0x0470_0000), 0x0e));

        assert!(ri.write_broadcast_delay(delay, 0x1808_2838, Some(16)));
        assert_eq!(ri.broadcast_delay, Some(0x2838_1808));
        // Once programmed, the sample is the first word with read-only bits removed.
        assert!(ri.write_broadcast_delay(delay, 0xc1c7_e7cf, None));
        assert_eq!(ri.broadcast_delay, Some(0x0000_0008));
        assert!(!ri.write_word(PhysicalAddress(0x0470_0000), 0));
        assert_eq!(ri.broadcast_delay, Some(0x0000_0008));
    }

    #[test]
    fn decoded_snapshot_state_derives_its_chip_decode_and_refuses_odd_chains() {
        let mut ri = RdramInterface::default();
        ri.enable_chip_routing();
        assert!(ri.write_word(PhysicalAddress(0x0470_0004), 0x40));
        assert!(ri.write_word(PhysicalAddress(0x0470_0008), 0));
        assert!(ri.write_word(PhysicalAddress(0x0470_000c), 0x14));
        assert!(ri.write_word(PhysicalAddress(0x0470_0000), 0x0e));
        assert!(ri.write_broadcast_delay(PhysicalAddress(0x03f8_0008), 0x1808_2838, Some(16)));
        assert!(ri.decode.bus_active);

        let bytes = postcard::to_allocvec(&ri).unwrap();
        let mut decoded: RdramInterface = postcard::from_bytes(&bytes).unwrap();
        assert!(!decoded.decode_is_current());
        assert!(decoded.finish_decode());
        assert!(decoded.decode_is_current());

        for installed in [0, 3, MAX_CHIPS + 1, usize::MAX] {
            decoded.installed = installed;
            assert!(!decoded.finish_decode(), "{installed} chips");
        }
    }

    #[test]
    fn refill_history_only_accepts_installed_rows_and_tracked_addresses() {
        let mut ri = RdramInterface::default();
        // Last row on the base machine, including a saved row number of zero.
        assert_eq!(ri.read_fill(PhysicalAddress(0), 0), None);
        assert_eq!(ri.read_fill(PhysicalAddress(0x3f_fff0), 0x3f_fff0), None);
        assert!(ri.finish_decode());
        assert_eq!(
            ri.read_fill(PhysicalAddress(0x3f_f800), 0x3f_f800),
            Some(RowAccess::Hit)
        );
        // A remapped response beyond the eight banks has no timing evidence.
        assert_eq!(ri.read_fill(PhysicalAddress(0x80_0000), 0), None);
        assert_eq!(ri.read_fill(PhysicalAddress(0), 0), None);
        ri.bank_rows[3] = Some(BankRow {
            index: 512,
            source: RowSource::WriteBack,
        });
        assert!(!ri.finish_decode());
        ri.bank_rows[3] = Some(BankRow {
            index: 511,
            source: RowSource::WriteBack,
        });
        ri.bank_rows[4] = Some(BankRow {
            index: 0,
            source: RowSource::Read,
        });
        assert!(!ri.finish_decode());
        ri.install_expansion_pak();
        assert!(ri.finish_decode());
    }

    fn chips(selected: [Option<u32>; MAX_CHIPS], current: [u8; MAX_CHIPS]) -> RdramMap {
        RdramMap::Chips {
            selected,
            bus_active: true,
            current,
            time: GuestTime::default(),
        }
    }

    #[test]
    fn remapped_ram_stops_at_the_register_aperture() {
        // Slot 1 supplies the last four bytes before region 31. Slot 2
        // answers only the first MiB of that region before registers begin.
        let layout = chips(
            [None, Some(30), Some(31), None],
            [CURRENT_STABLE; MAX_CHIPS],
        );
        let start = PhysicalAddress(0x03df_fffc);
        assert_eq!(layout.range(start, 4), Some(0x003f_fffc..0x0040_0000));
        assert_eq!(
            layout.range(start, 0x10_0004),
            Some(0x003f_fffc..0x0050_0000)
        );
        assert_eq!(layout.range(start, 0x10_0005), None);
        assert_eq!(layout.range(start, usize::MAX), None);
        assert_eq!(layout.range(PhysicalAddress(0x03f0_0000), 0), None);
    }

    #[test]
    fn a_remapped_range_checks_each_chip_after_the_first_match() {
        let layout = chips(
            [None, Some(4), Some(5), Some(7)],
            [CURRENT_STABLE; MAX_CHIPS],
        );
        // The last word of physical region 4 is backed by slot 1.
        let start = PhysicalAddress((5 * CHIP_BYTES - 4) as u32);
        let backing = 2 * CHIP_BYTES - 4;
        assert_eq!(layout.range(start, 4), Some(backing..backing + 4));
        // Region 5 follows in slot 2, but the next byte would need region 6.
        let span = CHIP_BYTES + 4;
        assert_eq!(layout.range(start, span), Some(backing..backing + span));
        assert_eq!(layout.range(start, span + 1), None);
    }

    #[test]
    fn a_later_region_must_use_its_first_matching_chip_too() {
        let stable = [CURRENT_STABLE; MAX_CHIPS];
        let start = PhysicalAddress((CHIP_BYTES - 4) as u32);
        let len = CHIP_BYTES + 8;
        // Regions 0 and 1 are adjacent, but region 2 selects slot 0 over slot 3.
        let layout = chips([Some(2), Some(0), Some(1), Some(2)], stable);
        assert_eq!(
            layout.range(PhysicalAddress((2 * CHIP_BYTES) as u32), 4),
            Some(0..4)
        );
        assert_eq!(layout.range(start, len), None);

        // A duplicate *after* the selected sequence does not break it.
        let layout = chips([Some(0), Some(1), Some(2), Some(2)], stable);
        assert_eq!(
            layout.range(start, len),
            Some(CHIP_BYTES - 4..2 * CHIP_BYTES + 4)
        );
    }

    #[test]
    fn identity_needs_every_installed_chip_in_order_at_stable_current() {
        const BASE: usize = BASE_CHIPS * CHIP_BYTES;
        const FULL: usize = MAX_CHIPS * CHIP_BYTES;
        let stable = [CURRENT_STABLE; MAX_CHIPS];
        let in_order = [Some(0), Some(1), Some(2), Some(3)];
        assert!(RdramMap::Linear(BASE).is_identity(BASE));
        assert!(!RdramMap::Linear(BASE).is_identity(FULL));
        assert!(chips(in_order, stable).is_identity(BASE));
        assert!(chips(in_order, stable).is_identity(FULL));
        // Base RAM ignores the absent Expansion Pak chips.
        assert!(chips([Some(0), Some(1), None, None], stable).is_identity(BASE));
        assert!(!chips([Some(0), Some(1), None, None], stable).is_identity(FULL));
        assert!(!chips([Some(1), Some(0), Some(2), Some(3)], stable).is_identity(BASE));
        assert!(!chips([Some(0), None, Some(2), Some(3)], stable).is_identity(BASE));
        for chip in 0..MAX_CHIPS {
            let mut low = stable;
            low[chip] = CURRENT_STABLE - 1;
            assert!(!chips(in_order, low).is_identity(FULL), "chip {chip}");
            assert_eq!(
                chips(in_order, low).is_identity(BASE),
                chip >= BASE_CHIPS,
                "chip {chip}"
            );
        }
    }

    #[test]
    fn identity_agrees_with_an_identity_range_at_stable_current() {
        // Every slot selects no region or one of regions 0-4.
        let options = [None, Some(0), Some(1), Some(2), Some(3), Some(4)];
        let sizes = [
            0,
            1,
            CHIP_BYTES,
            CHIP_BYTES + 1,
            BASE_CHIPS * CHIP_BYTES,
            3 * CHIP_BYTES,
            MAX_CHIPS * CHIP_BYTES,
            MAX_CHIPS * CHIP_BYTES + 1,
        ];
        for code in 0..options.len().pow(MAX_CHIPS as u32) {
            let mut selected = [None; MAX_CHIPS];
            let mut rest = code;
            for slot in &mut selected {
                *slot = options[rest % options.len()];
                rest /= options.len();
            }
            for low in 0..1 << MAX_CHIPS {
                let current =
                    std::array::from_fn(|chip| CURRENT_STABLE - u8::from(low & (1 << chip) != 0));
                let layout = chips(selected, current);
                for bytes in sizes {
                    let covered = bytes.div_ceil(CHIP_BYTES);
                    let expected = layout.range(PhysicalAddress(0), bytes) == Some(0..bytes)
                        && current
                            .get(..covered)
                            .is_some_and(|levels| levels.iter().all(|&l| l >= CURRENT_STABLE));
                    assert_eq!(
                        layout.is_identity(bytes),
                        expected,
                        "{selected:?} {current:?} {bytes}"
                    );
                }
            }
        }
    }
}
