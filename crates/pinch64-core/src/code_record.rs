// SPDX-License-Identifier: GPL-3.0-or-later

//! An optional record of the code a machine fetched and the cartridge
//! transfers that may have supplied it, as input for program analysis.
//!
//! The resident and native paths run instruction-cache hits and leave each
//! miss to the stepped fill, so recording the miss fill and `CACHE Fill I`
//! covers newly fetched cached code whichever engine runs. Not reported:
//! uncached (KSEG1) fetches, lines already valid when recording starts or
//! that a restore brings back, and data made valid by `CACHE Index Store
//! Tag I` without a fill. A fill is fetched code, not proof that each word
//! in the line retired. A fill that an unfinished access rolls back stays
//! reported: those bytes were fetched, and the retry repeats them.
//!
//! The record observes only. It is not machine state: it is excluded from
//! the state digest and snapshots, and it never changes timing or effects.
//!
//! Store tracking adds, for each word of a recorded line, the CPU store that
//! last wrote it. Each word below the RDRAM size, keyed by CPU physical
//! address, keeps the PC of the last reference store to any of its bytes,
//! the bytes stored and which of them were written. Higher addresses and a
//! store and fetch through different chip aliases are not attributed. A
//! fetched word names that PC only if the CPU wrote all four bytes and the
//! word as fetched still equals them, so a DMA, RSP or RDP write that changed
//! it removes the attribution without a hook in each writer. A later write
//! of identical bytes cannot be told apart and keeps it. Restoring a snapshot
//! keeps the record but discards the store history used for future fills.
//! MI Repeat stores are not attributed.
//! While tracking, the machine runs every instruction on the stepped path,
//! whose stores all pass one funnel. The engines are equivalent, so this
//! changes recording speed only.
//!
//! Store tracking also records which cartridge ROM bytes each CPU load PC
//! read from RDRAM, to link a routine that writes code to its inputs. Each
//! RDRAM byte, keyed by backing RAM index, keeps the cartridge address that
//! the last PI ROM-to-RDRAM buffer copied into it, as actually written after
//! the PI aligned or shortened the request. A CPU store to the byte clears
//! it. A stepped CPU load from RDRAM, cached or not, counts a byte only if
//! the value it received equals the image byte at that cartridge address.
//! So a DMA, RSP or RDP write that changed the byte, or a stale data cache
//! line, removes it without a hook in each writer; a later write of
//! identical bytes by another device keeps it. Bytes from save chips, the
//! SC64 buffer, open bus or beyond the image are not cartridge ROM bytes.
//! Each load PC reports merged cartridge extents with the time of the
//! earliest read in each. A decoder often reads one stream from several
//! PCs in turn, so extents of one PC that leave at most [`READ_GAP`] unread
//! bytes between them merge, and an extent can hold such unread bytes. This
//! names data a routine read, not a data flow into any particular store.
//! A restore forgets every origin, as it does the store history, so only
//! a ROM copy on the restored path makes a byte count again.

use crate::icache::LINE_BYTES;
use crate::{CartridgeImage, GuestTime, Machine, PhysicalAddress};
use std::collections::{BTreeMap, HashSet};
use std::ops::Range;

/// Entries kept in each list per drain. Later ones are only counted.
pub(crate) const LIMIT: usize = 1 << 20;

/// The most unread bytes between two merged read extents of one PC.
pub const READ_GAP: u32 = 64;

/// An instruction-cache line as filled, once per distinct contents and
/// store attribution.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CodeLine {
    /// Guest time of the first fill with these bytes.
    pub at: GuestTime,
    /// The line's first physical byte, aligned to 32 bytes.
    pub physical: PhysicalAddress,
    /// The line as filled, in RDRAM (big-endian) order.
    pub bytes: [u8; LINE_BYTES],
    /// With store tracking, the low 32 bits of the PC of the CPU store that
    /// wrote each word as fetched (see the module notes). Otherwise `None`.
    pub stores: [Option<u32>; WORDS],
}

const WORDS: usize = LINE_BYTES / 4;

/// A PI DMA request from the cartridge bus into RDRAM, as the CPU wrote
/// the registers. The source may be ROM, a save chip, an SC64 buffer or
/// open bus. The PI may align or shorten the actual transfer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CartridgeLoad {
    /// Guest time of the accepted `PI_WR_LEN` write.
    pub at: GuestTime,
    /// `PI_CART_ADDR`, a physical cartridge bus address.
    pub cartridge: u32,
    /// `PI_DRAM_ADDR`.
    pub dram: u32,
    /// The requested length in bytes, `PI_WR_LEN + 1`.
    pub length: u32,
}

/// Cartridge ROM bytes that CPU loads at one PC read from RDRAM (see the
/// module notes). Only recorded with store tracking.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CartridgeRead {
    /// Guest time of the earliest read merged into this extent.
    pub at: GuestTime,
    /// The low 32 bits of the load's PC.
    pub pc: u32,
    /// The first physical cartridge address read.
    pub cartridge: u32,
    /// The extent's length in bytes. It starts and ends with a byte read,
    /// and no more than [`READ_GAP`] bytes in a row went unread.
    pub length: u32,
}

/// Fetched code and cartridge loads, in the order they happened, and with
/// store tracking the cartridge bytes each load PC read.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CodeRecord {
    /// Distinct filled lines since the last drain.
    pub lines: Vec<CodeLine>,
    /// Transfers started since the last drain.
    pub loads: Vec<CartridgeLoad>,
    /// Cartridge bytes read since the last drain, by PC and then address.
    /// Extents of one PC that overlap or come within [`READ_GAP`] bytes
    /// are merged.
    pub reads: Vec<CartridgeRead>,
    /// Events not kept because a list was full: each repeated fill of an
    /// unkept line counts again.
    pub dropped: u64,
}

#[derive(Default)]
pub(crate) struct CodeObserver {
    pub(crate) record: CodeRecord,
    seen: HashSet<(u32, [u8; LINE_BYTES], [Option<u32>; WORDS])>,
    stores: Option<StoreShadow>,
    /// Read extents keyed by PC and first cartridge address, holding the
    /// end address and the earliest read.
    reads: BTreeMap<(u32, u32), (u32, GuestTime)>,
    pub(crate) capture: Option<Box<crate::code_replay::Capture>>,
}

/// The last CPU store to each word, indexed by CPU physical word address,
/// and the cartridge origin of each RDRAM byte, indexed by RAM index.
struct StoreShadow {
    pcs: Vec<u32>,
    values: Vec<u32>,
    lanes: Vec<u8>,
    /// Cartridge address of the ROM byte last copied here, or 0 (not ROM).
    origins: Vec<u32>,
}

impl StoreShadow {
    fn new(bytes: usize) -> Self {
        let words = bytes / 4;
        Self {
            pcs: vec![0; words],
            values: vec![0; words],
            lanes: vec![0; words],
            origins: vec![0; bytes],
        }
    }

    fn origins(&mut self, ram: Range<usize>) -> &mut [u32] {
        let end = ram.end.min(self.origins.len());
        &mut self.origins[ram.start.min(end)..end]
    }

    fn stored(&mut self, pc: u32, physical: PhysicalAddress, bytes: &[u8]) {
        for (address, &byte) in (physical.0 as usize..).zip(bytes) {
            let word = address / 4;
            let Some(value) = self.values.get_mut(word) else {
                return;
            };
            let shift = 8 * (3 - address % 4);
            *value = *value & !(0xff << shift) | u32::from(byte) << shift;
            self.lanes[word] |= 1 << (address % 4);
            self.pcs[word] = pc;
        }
    }

    fn writers(&self, line: PhysicalAddress, bytes: &[u8; LINE_BYTES]) -> [Option<u32>; WORDS] {
        let first = line.0 as usize / 4;
        std::array::from_fn(|index| {
            let word = first + index;
            let fetched = u32::from_be_bytes(bytes[4 * index..][..4].try_into().unwrap());
            (self.lanes.get(word) == Some(&0xf) && self.values[word] == fetched)
                .then(|| self.pcs[word])
        })
    }
}

impl CodeObserver {
    /// Stores from a discarded continuation cannot explain a new fill.
    /// The lane mask gates both the PC and value until all bytes are new.
    pub(crate) fn rebase(&mut self, bytes: usize) {
        if let Some(shadow) = &mut self.stores {
            if shadow.lanes.len() == bytes / 4 && shadow.origins.len() == bytes {
                shadow.lanes.fill(0);
                shadow.origins.fill(0);
            } else {
                *shadow = StoreShadow::new(bytes);
            }
        }
        if let Some(capture) = &mut self.capture {
            capture.rebase(bytes);
        }
    }

    pub(crate) fn filled(
        &mut self,
        at: GuestTime,
        physical: PhysicalAddress,
        bytes: [u8; LINE_BYTES],
    ) {
        let line = PhysicalAddress(physical.0 & !(LINE_BYTES as u32 - 1));
        let stores = self
            .stores
            .as_ref()
            .map_or([None; WORDS], |shadow| shadow.writers(line, &bytes));
        // The same bytes written by different stores are a new entry.
        if self.seen.contains(&(line.0, bytes, stores)) {
            return;
        }
        if self.record.lines.len() == LIMIT {
            self.record.dropped += 1;
            return;
        }
        self.seen.insert((line.0, bytes, stores));
        self.record.lines.push(CodeLine {
            at,
            physical: line,
            bytes,
            stores,
        });
    }

    /// For the word at `address`, if CPU stores wrote all four of its bytes
    /// since they were last forgotten: the PC of the last of those stores
    /// and the bytes they left. The replay machine passes RAM indexes, which
    /// equal its physical addresses.
    pub(crate) fn last_store(&self, address: usize) -> Option<(u32, u32)> {
        let shadow = self.stores.as_ref()?;
        let word = address / 4;
        (shadow.lanes.get(word) == Some(&0xf)).then(|| (shadow.pcs[word], shadow.values[word]))
    }

    /// The bytes at `range` (RAM indexes equal to physical addresses, as on
    /// the replay machine) changed without a CPU store, so no store explains
    /// them. Other bytes of the same words keep their stores.
    pub(crate) fn forget_stores(&mut self, range: Range<usize>) {
        if let Some(shadow) = &mut self.stores {
            for address in range {
                let Some(lanes) = shadow.lanes.get_mut(address / 4) else {
                    return;
                };
                *lanes &= !(1 << (address % 4));
            }
        }
    }

    pub(crate) fn tracks_stores(&self) -> bool {
        self.stores.is_some()
    }

    /// A CPU store of `bytes` at `physical`, executed at `pc`, to backing
    /// RAM `ram` if it maps there.
    pub(crate) fn stored(
        &mut self,
        pc: u64,
        physical: PhysicalAddress,
        ram: Option<Range<usize>>,
        bytes: &[u8],
    ) {
        if let Some(shadow) = &mut self.stores {
            shadow.stored(pc as u32, physical, bytes);
            if let Some(ram) = ram {
                shadow.origins(ram.clone()).fill(0);
                if let Some(capture) = &mut self.capture {
                    capture.stored(pc, ram);
                }
            }
        }
    }

    /// At `at` the PI copied cartridge ROM from `cartridge` onward into `ram`.
    pub(crate) fn copied_from_rom(&mut self, at: GuestTime, ram: Range<usize>, cartridge: u32) {
        if let Some(shadow) = &mut self.stores {
            for (origin, address) in shadow.origins(ram.clone()).iter_mut().zip(cartridge..) {
                *origin = address;
            }
        }
        if let Some(capture) = &mut self.capture {
            capture.copied_from_rom(at, ram, cartridge);
        }
    }

    /// A CPU load at `pc` received `bytes` from backing RAM `ram`.
    pub(crate) fn read(
        &mut self,
        at: GuestTime,
        pc: u64,
        ram: Range<usize>,
        bytes: &[u8],
        rom: &CartridgeImage,
    ) {
        let Self {
            stores: Some(shadow),
            reads,
            record,
            capture,
            ..
        } = self
        else {
            return;
        };
        let mut run: Option<Range<u32>> = None;
        let mut verified = [false; 8];
        for ((&origin, &byte), verified) in shadow
            .origins(ram.clone())
            .iter()
            .zip(bytes)
            .zip(&mut verified)
        {
            let from_rom = origin != 0
                && rom.read_bytes(PhysicalAddress(origin), 1) == Some(std::slice::from_ref(&byte));
            *verified = from_rom;
            match &mut run {
                Some(extent) if from_rom && origin == extent.end => extent.end += 1,
                _ => {
                    if let Some(extent) = run.take() {
                        add_read(reads, &mut record.dropped, at, pc as u32, extent);
                    }
                    run = from_rom.then_some(origin..origin + 1);
                }
            }
        }
        if let Some(extent) = run {
            add_read(reads, &mut record.dropped, at, pc as u32, extent);
        }
        if let Some(capture) = capture {
            capture.read(pc, ram, bytes, &verified[..bytes.len()]);
        }
    }

    pub(crate) fn loaded(&mut self, load: CartridgeLoad) {
        if self.record.loads.len() == LIMIT {
            self.record.dropped += 1;
        } else {
            self.record.loads.push(load);
        }
    }
}

/// Merge `extent` into the reads of `pc`.
fn add_read(
    reads: &mut BTreeMap<(u32, u32), (u32, GuestTime)>,
    dropped: &mut u64,
    at: GuestTime,
    pc: u32,
    extent: Range<u32>,
) {
    let (mut start, mut end, mut first) = (extent.start, extent.end, at);
    // Join the extent that starts at or before this one, if it comes close.
    if let Some((&(_, before), &(reach, earliest))) = reads.range((pc, 0)..=(pc, start)).next_back()
        && reach.saturating_add(READ_GAP) >= start
    {
        if reach >= end && earliest <= at {
            return;
        }
        reads.remove(&(pc, before));
        (start, end, first) = (before, end.max(reach), first.min(earliest));
    }
    // Absorb later extents that this one now comes close to.
    while let Some((&(_, next), &(reach, earliest))) = reads
        .range((pc, start)..=(pc, end.saturating_add(READ_GAP)))
        .next()
    {
        reads.remove(&(pc, next));
        (end, first) = (end.max(reach), first.min(earliest));
    }
    if reads.len() == LIMIT {
        *dropped += 1;
    } else {
        reads.insert((pc, start), (end, first));
    }
}

impl Machine {
    /// Begin recording fetched code and cartridge loads. Earlier activity
    /// is not reconstructed. The record stays with this machine instance,
    /// across a restore too, so entry times can step back after one.
    pub fn enable_code_record(&mut self) {
        self.code_observer.get_or_insert_with(Box::default);
    }

    /// Begin recording as [`Self::enable_code_record`] does, and also track
    /// CPU stores to name the store that wrote each fetched word. All four
    /// bytes must have been written since tracking began or since the last
    /// restore, whichever came later. Draining the record keeps this history.
    /// The record also lists the cartridge ROM bytes each load PC read back
    /// from RDRAM (see the module notes).
    /// Execution stays on the stepped path from now on (see the module notes).
    pub fn enable_code_store_record(&mut self) {
        let bytes = self.ram.len();
        let observer = self.code_observer.get_or_insert_with(Box::default);
        observer
            .stores
            .get_or_insert_with(|| StoreShadow::new(bytes));
    }

    /// Drain the record. Each drain starts afresh, so a line fetched again
    /// afterwards is reported again.
    pub fn take_code_record(&mut self) -> Option<CodeRecord> {
        let observer = self.code_observer.as_mut()?;
        observer.seen.clear();
        let mut record = std::mem::take(&mut observer.record);
        record.reads = std::mem::take(&mut observer.reads)
            .into_iter()
            .map(|((pc, cartridge), (end, at))| CartridgeRead {
                at,
                pc,
                cartridge,
                length: end - cartridge,
            })
            .collect();
        Some(record)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::VirtualAddress;

    const ROM: u32 = 0x1000_0000;

    fn observer(ram: usize) -> CodeObserver {
        CodeObserver {
            stores: Some(StoreShadow::new(ram)),
            ..CodeObserver::default()
        }
    }

    #[test]
    fn forgetting_a_byte_keeps_the_stores_of_the_rest_of_its_word() {
        let mut observer = observer(0x100);
        observer.stored(8, PhysicalAddress(0x40), Some(0x40..0x44), &[1, 2, 3, 4]);
        assert_eq!(observer.last_store(0x40), Some((8, 0x0102_0304)));
        // A placed byte leaves three stored lanes, so no store explains the
        // word until a store rewrites that byte.
        observer.forget_stores(0x41..0x42);
        assert_eq!(observer.last_store(0x40), None);
        observer.stored(12, PhysicalAddress(0x41), Some(0x41..0x42), &[9]);
        assert_eq!(observer.last_store(0x40), Some((12, 0x0109_0304)));
        // A range past the shadow is ignored.
        observer.forget_stores(0xfe..0x104);
        assert_eq!(observer.last_store(0x40), Some((12, 0x0109_0304)));
    }

    fn image() -> CartridgeImage {
        let mut bytes: Vec<u8> = (0..0x1000u32).map(|index| index as u8).collect();
        bytes[..4].copy_from_slice(&CartridgeImage::Z64_SIGNATURE);
        CartridgeImage::from_bytes(bytes).unwrap()
    }

    fn at(ticks: u64) -> GuestTime {
        GuestTime::from_ticks(ticks)
    }

    fn reads(observer: &mut CodeObserver) -> Vec<(u32, u32, u32, u64)> {
        std::mem::take(&mut observer.reads)
            .into_iter()
            .map(|((pc, start), (end, first))| (pc, start, end - start, first.ticks()))
            .collect()
    }

    #[test]
    fn reads_merge_per_pc_and_keep_the_earliest_time() {
        let mut observer = observer(0x100);
        let mut dropped = 0;
        let gap = READ_GAP;
        for (ticks, pc, extent) in [
            (5, 1, 0x200..0x204),
            (6, 1, 0x204..0x208),                     // adjacent
            (7, 1, 0x100..0x104),                     // too far before
            (3, 1, 0x202..0x206),                     // inside, earlier time
            (8, 2, 0x204..0x208),                     // another PC
            (9, 1, 0x208 + gap..0x20a + gap),         // just close enough after
            (4, 1, 0x20b + 2 * gap..0x20c + 2 * gap), // too far after
            (9, 1, 0x104 + gap..0x200 - gap),         // bridges the first two
        ] {
            add_read(&mut observer.reads, &mut dropped, at(ticks), pc, extent);
        }
        assert_eq!(dropped, 0);
        assert_eq!(
            reads(&mut observer),
            [
                (1, 0x100, 0x10a + gap, 3),
                (1, 0x20b + 2 * gap, 1, 4),
                (2, 0x204, 4, 8)
            ]
        );
    }

    #[test]
    fn a_read_names_rom_bytes_that_still_hold_their_copied_value() {
        let rom = image();
        let mut observer = observer(0x100);
        observer.copied_from_rom(at(0), 0x40..0x80, ROM + 0x200);
        // RAM 0x40.. now holds image bytes 0x200.., which are 0x00, 0x01, ...
        let ram: Vec<u8> = (0..0x40).collect();
        // One byte differs, as if another device rewrote it.
        let mut seen = ram[..8].to_vec();
        seen[3] ^= 0xff;
        observer.read(at(1), 7, 0x40..0x48, &seen, &rom);
        // A CPU store clears the origin even when it writes the same value.
        observer.stored(7, PhysicalAddress(0x50), Some(0x50..0x51), &[0x10]);
        observer.read(at(2), 8, 0x4c..0x54, &ram[0xc..0x14], &rom);
        // A range running past the shadow is clamped, not a panic.
        observer.read(at(3), 9, 0xfc..0x104, &[0; 8], &rom);
        // Unread bytes inside the gap stay in each extent.
        assert_eq!(
            reads(&mut observer),
            [(7, ROM + 0x200, 8, 1), (8, ROM + 0x20c, 8, 2)]
        );
    }

    #[test]
    fn origins_past_the_image_are_not_rom_bytes() {
        let rom = image();
        let mut observer = observer(0x100);
        observer.copied_from_rom(at(0), 0..0x10, ROM + 0xffc);
        observer.read(at(1), 1, 0..8, &[0xfc, 0xfd, 0xfe, 0xff, 0, 0, 0, 0], &rom);
        assert_eq!(reads(&mut observer), [(1, ROM + 0xffc, 4, 1)]);
    }

    #[test]
    fn a_restore_forgets_cartridge_origins() {
        let rom = image();
        let entry = VirtualAddress(0);
        let mut machine = Machine::new(entry);
        let snapshot = machine.snapshot();
        machine.enable_code_store_record();
        let observer = machine.code_observer.as_mut().unwrap();
        observer.copied_from_rom(at(0), 0..4, ROM + 0x10);
        observer.read(at(1), 1, 0..4, &[0x10, 0x11, 0x12, 0x13], &rom);
        machine.restore(&snapshot);
        // The restored bytes may equal the image, but no copy put them there.
        let observer = machine.code_observer.as_mut().unwrap();
        observer.read(at(2), 2, 0..4, &[0x10, 0x11, 0x12, 0x13], &rom);
        let record = machine.take_code_record().unwrap();
        assert_eq!(
            record.reads,
            [CartridgeRead {
                at: at(1),
                pc: 1,
                cartridge: ROM + 0x10,
                length: 4
            }]
        );
    }

    #[test]
    fn without_store_tracking_nothing_is_read() {
        let rom = image();
        let mut observer = CodeObserver::default();
        observer.copied_from_rom(at(0), 0..0x10, ROM);
        observer.read(at(1), 1, 0..4, &[0x80, 0x37, 0x12, 0x40], &rom);
        assert!(observer.reads.is_empty());
    }

    #[test]
    fn store_tracking_follows_restored_ram_size_and_survives_a_drain() {
        let entry = VirtualAddress(0);
        let mut machine = Machine::new(entry);
        let small = machine.snapshot();
        let large = Machine::with_ram(entry, Machine::BASE_RDRAM_BYTES).snapshot();
        let address = PhysicalAddress(Machine::M0_RAM_BYTES as u32);
        machine.enable_code_store_record();
        for (snapshot, writer) in [(&large, Some(44)), (&small, None)] {
            machine.restore(snapshot);
            let observer = machine.code_observer.as_mut().unwrap();
            observer.stored(44, address, None, &[7; 4]);
            assert!(machine.take_code_record().unwrap().lines.is_empty());
            let observer = machine.code_observer.as_mut().unwrap();
            observer.filled(GuestTime::default(), address, [7; LINE_BYTES]);
            assert_eq!(
                machine.take_code_record().unwrap().lines[0].stores[0],
                writer
            );
        }
    }
}
