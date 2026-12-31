// SPDX-License-Identifier: GPL-3.0-or-later

//! An optional record of the code a machine fetched and the cartridge
//! transfers that may have supplied it, as input for program analysis.
//!
//! The resident path runs instruction-cache hits and leaves each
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
//!
//! The same origins name, for each word of a filled line, the cartridge
//! address it was copied from: the four bytes must have consecutive
//! origins, and the image must hold the fetched bytes there. So code that
//! a DMA brought from the cartridge and nothing changed since is tied to
//! the image, while a word the CPU patched (a relocation, say) is not.

use crate::icache::LINE_BYTES;
use crate::{CartridgeImage, GuestTime, Machine, PhysicalAddress};
use std::collections::{BTreeMap, HashMap, HashSet};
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
    /// With store tracking, the cartridge address that each word was
    /// copied from: its four bytes still hold what one PI ROM copy, or
    /// copies of consecutive addresses, wrote there, and the image holds
    /// those bytes at those addresses (see the module notes). Otherwise
    /// `None`.
    pub rom: [Option<u32>; WORDS],
}

const WORDS: usize = LINE_BYTES / 4;

/// A value or none for each word of a line.
type WordTags = [Option<u32>; WORDS];

/// A fill that changed what a line holds: its bytes differ from the
/// previous fill of that line, or no fill of the line was seen since
/// recording began or since the last restore. Unlike [`CodeLine`], a line
/// that returns to earlier contents is listed again, so the changes of one
/// line, in order, give the span in which each version was the line's last
/// fill. A line can stay valid in the cache after RAM changes, so a version
/// can run after its bytes in RAM were replaced. The span does not show that
/// the version stayed cached or ran: the cache is indexed by virtual
/// address, so an alias can hold an older version past the next change,
/// and a line made valid without a fill is not seen. Both this list and
/// [`CodeRecord::lines`] count entries past their limit in
/// [`CodeRecord::dropped`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LineChange {
    /// Guest time of the fill.
    pub at: GuestTime,
    /// The line's first physical byte, aligned to 32 bytes.
    pub physical: PhysicalAddress,
    /// The line as filled, in RDRAM (big-endian) order.
    pub bytes: [u8; LINE_BYTES],
    /// The bytes of the line's previous fill, if one was seen.
    pub replaced: Option<[u8; LINE_BYTES]>,
}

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
    /// Fills since the last drain that changed what their line holds.
    pub changes: Vec<LineChange>,
    /// Transfers started since the last drain.
    pub loads: Vec<CartridgeLoad>,
    /// Cartridge bytes read since the last drain, by PC and then address.
    /// Extents of one PC that overlap or come within [`READ_GAP`] bytes
    /// are merged.
    pub reads: Vec<CartridgeRead>,
    /// Events not kept because a list was full: each repeated fill of an
    /// unkept line counts again, and one fill can count for both `lines`
    /// and `changes`.
    pub dropped: u64,
}

#[derive(Default)]
pub(crate) struct CodeObserver {
    pub(crate) record: CodeRecord,
    /// Kept lines by address, bytes, store writers and cartridge origins.
    seen: HashSet<(u32, [u8; LINE_BYTES], WordTags, WordTags)>,
    /// The bytes of each line's last fill, kept across drains.
    filled: HashMap<u32, [u8; LINE_BYTES]>,
    stores: Option<Stores>,
    /// Read extents keyed by PC and first cartridge address, holding the
    /// end address and the earliest read.
    reads: BTreeMap<(u32, u32), (u32, GuestTime)>,
    pub(crate) capture: Option<Box<crate::code_replay::Capture>>,
    replayed: crate::code_replay::Instructions,
    /// Made for the retire record alone: fills and loads are not recorded.
    pub(crate) counts_only: bool,
    /// See [`crate::RetireRecord`]. It shares this observer so that the
    /// step tests one pointer whether or not anything is recorded.
    pub(crate) retire: Option<Box<crate::retire_record::RetireObserver>>,
}

enum Stores {
    Record(StoreShadow),
    /// Indexed by backing RAM word on the bare replay machine.
    Replay(WordStores, StoreSteps),
}

/// One-based producer instruction that last touched each word. Only
/// capture and bare replay need this. Allocate pages as stores arrive.
pub(crate) struct StoreSteps {
    pub(crate) completed: u64,
    pages: Vec<Option<Box<[u64; STEP_WORDS]>>>,
}

// A page tracks 512 bytes of guest memory. Keep scattered writes cheap
// while spending under 1% of a fully populated map on directory entries.
const STEP_WORDS: usize = 128;

impl StoreSteps {
    pub(crate) fn new(bytes: usize, completed: u64) -> Self {
        Self {
            completed,
            pages: vec![None; bytes.div_ceil(4 * STEP_WORDS)],
        }
    }

    pub(crate) fn stored(&mut self, start: usize, len: usize) {
        // The CPU reports the store before retirement. A wide or masked
        // store gives every word it touches the same instruction number.
        if len == 0 {
            return;
        }
        for word in start / 4..start.saturating_add(len).div_ceil(4) {
            let Some(page) = self.pages.get_mut(word / STEP_WORDS) else {
                break;
            };
            let steps = page.get_or_insert_with(|| Box::new([0; STEP_WORDS]));
            steps[word % STEP_WORDS] = self.completed + 1;
        }
    }

    pub(crate) fn at(&self, address: usize) -> u64 {
        let word = address / 4;
        self.pages
            .get(word / STEP_WORDS)
            .and_then(Option::as_ref)
            .map_or(0, |page| page[word % STEP_WORDS])
    }
}

/// Last PC touching any byte of each word, and the last CPU store value
/// of each written byte. A dirty data cache can differ from RAM.
struct WordStores {
    pcs: Vec<u32>,
    values: Vec<u32>,
    lanes: Vec<u8>,
}

impl WordStores {
    fn new(words: usize) -> Self {
        Self {
            pcs: vec![0; words],
            values: vec![0; words],
            lanes: vec![0; words],
        }
    }

    fn stored(&mut self, pc: u32, start: usize, bytes: &[u8]) {
        for (address, &byte) in (start..).zip(bytes) {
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

    fn writer(&self, word: usize, fetched: [u8; 4]) -> Option<u32> {
        (self.lanes.get(word) == Some(&0xf) && self.values[word] == u32::from_be_bytes(fetched))
            .then(|| self.pcs[word])
    }
}

struct StoreShadow {
    /// Indexed by CPU physical word address.
    cpu: WordStores,
    /// Cartridge address of the ROM byte last copied here, or 0 (not ROM).
    /// Indexed by backing RAM byte.
    origins: Vec<u32>,
}

impl StoreShadow {
    fn new(bytes: usize) -> Self {
        Self {
            cpu: WordStores::new(bytes / 4),
            origins: vec![0; bytes],
        }
    }

    fn origins(&mut self, ram: Range<usize>) -> &mut [u32] {
        let end = ram.end.min(self.origins.len());
        &mut self.origins[ram.start.min(end)..end]
    }

    /// The cartridge address of each word of a line filled from `ram` with
    /// `bytes`, where all four bytes are image bytes at consecutive
    /// addresses that a ROM copy put there.
    fn rom_words(
        &mut self,
        ram: Range<usize>,
        bytes: &[u8; LINE_BYTES],
        image: &CartridgeImage,
    ) -> [Option<u32>; WORDS] {
        let origins = self.origins(ram);
        std::array::from_fn(|index| {
            let word = origins.get(4 * index..4 * index + 4)?;
            let first = word[0];
            let consecutive = (first..)
                .zip(word)
                .all(|(expected, &origin)| origin == expected);
            let fetched = &bytes[4 * index..4 * index + 4];
            (first != 0
                && consecutive
                && image.read_image_bytes(PhysicalAddress(first), 4) == Some(fetched))
            .then_some(first)
        })
    }

    fn writers(&self, line: PhysicalAddress, bytes: &[u8; LINE_BYTES]) -> [Option<u32>; WORDS] {
        let first = line.0 as usize / 4;
        std::array::from_fn(|index| {
            self.cpu
                .writer(first + index, bytes.as_chunks::<4>().0[index])
        })
    }
}

impl CodeObserver {
    pub(crate) fn retired(&mut self, pc: u64, instruction: u32) {
        if let Some(capture) = &mut self.capture {
            capture.retired(pc, instruction);
        } else if let Some(Stores::Replay(_, steps)) = &mut self.stores {
            steps.completed += 1;
            self.replayed.record(pc, instruction);
        }
    }

    pub(crate) fn replayed_instructions(&mut self) -> [u8; 32] {
        std::mem::take(&mut self.replayed).finish()
    }

    pub(crate) fn for_replay(ram: usize) -> Self {
        Self {
            stores: Some(Stores::Replay(
                WordStores::new(ram.div_ceil(4)),
                StoreSteps::new(ram, 0),
            )),
            ..Self::default()
        }
    }

    pub(crate) fn begin_replay_segment(&mut self, completed: u64) {
        let Some(Stores::Replay(_, steps)) = &mut self.stores else {
            unreachable!("bare replay observer")
        };
        steps.completed = completed;
    }

    /// Supplying a byte from the capture or the image replaces any CPU
    /// store to it, even if it has the same value.
    pub(crate) fn supplied(&mut self, ram: Range<usize>) {
        if let Some(Stores::Replay(written, _)) = &mut self.stores {
            for address in ram {
                written.lanes[address / 4] &= !(1 << (address % 4));
            }
        }
    }

    pub(crate) fn replay_writer(&self, address: usize, word: [u8; 4]) -> Option<(u32, u64)> {
        let Some(Stores::Replay(written, steps)) = &self.stores else {
            return None;
        };
        debug_assert!(address.is_multiple_of(4));
        Some((written.writer(address / 4, word)?, steps.at(address)))
    }

    /// Stores from a discarded continuation cannot explain a new fill.
    /// The lane mask gates both the PC and value until all bytes are new.
    pub(crate) fn rebase(&mut self, bytes: usize, same_image: bool) {
        // The restored cache was not filled on this path.
        self.filled.clear();
        if let Some(Stores::Record(shadow)) = &mut self.stores {
            if shadow.cpu.lanes.len() == bytes / 4 && shadow.origins.len() == bytes {
                shadow.cpu.lanes.fill(0);
                shadow.origins.fill(0);
            } else {
                *shadow = StoreShadow::new(bytes);
            }
        }
        if !same_image {
            // Replay has exactly one image for every recorded PI copy.
            self.capture = None;
        } else if let Some(capture) = &mut self.capture {
            capture.rebase(bytes, self.record.lines.len());
        }
    }

    /// A fill of the line holding `physical` with `bytes`, read from
    /// backing RAM `ram` of a machine whose cartridge is `image`.
    pub(crate) fn filled(
        &mut self,
        at: GuestTime,
        physical: PhysicalAddress,
        bytes: [u8; LINE_BYTES],
        source: Option<(Range<usize>, &CartridgeImage)>,
    ) {
        if self.counts_only {
            return;
        }
        let line = PhysicalAddress(physical.0 & !(LINE_BYTES as u32 - 1));
        let (stores, rom) = match &mut self.stores {
            Some(Stores::Record(shadow)) => {
                let rom = source.map_or([None; WORDS], |(ram, image)| {
                    shadow.rom_words(ram, &bytes, image)
                });
                (shadow.writers(line, &bytes), rom)
            }
            Some(Stores::Replay(..)) => return,
            None => ([None; WORDS], [None; WORDS]),
        };
        let replaced = self.filled.insert(line.0, bytes);
        if replaced != Some(bytes) {
            if self.record.changes.len() == LIMIT {
                self.record.dropped += 1;
            } else {
                self.record.changes.push(LineChange {
                    at,
                    physical: line,
                    bytes,
                    replaced,
                });
            }
        }
        // The same bytes written by different stores are a new entry.
        if self.seen.contains(&(line.0, bytes, stores, rom)) {
            return;
        }
        if self.record.lines.len() == LIMIT {
            self.record.dropped += 1;
            return;
        }
        self.seen.insert((line.0, bytes, stores, rom));
        let entry = CodeLine {
            at,
            physical: line,
            bytes,
            stores,
            rom,
        };
        if let Some(capture) = &mut self.capture {
            capture.filled(&entry);
        }
        self.record.lines.push(entry);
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
        match &mut self.stores {
            Some(Stores::Record(shadow)) => {
                shadow.cpu.stored(pc as u32, physical.0 as usize, bytes);
                if let Some(capture) = &mut self.capture {
                    capture.stored(pc, physical, bytes.len(), ram.clone());
                }
                if let Some(ram) = ram {
                    shadow.origins(ram).fill(0);
                }
            }
            Some(Stores::Replay(written, steps)) => {
                if let Some(ram) = ram {
                    debug_assert_eq!(ram.len(), bytes.len());
                    written.stored(pc as u32, ram.start, bytes);
                    steps.stored(ram.start, bytes.len());
                }
            }
            None => {}
        }
    }

    /// At `at` the PI copied cartridge ROM from `cartridge` onward into `ram`.
    /// `written` holds the bytes the copy left in `ram`.
    pub(crate) fn copied_from_rom(
        &mut self,
        at: GuestTime,
        ram: Range<usize>,
        cartridge: u32,
        written: &[u8],
        image: &CartridgeImage,
    ) {
        if let Some(Stores::Record(shadow)) = &mut self.stores {
            for (origin, address) in shadow.origins(ram.clone()).iter_mut().zip(cartridge..) {
                *origin = address;
            }
        }
        if let Some(capture) = &mut self.capture {
            capture.copied_from_rom(at, ram, cartridge, written, image);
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
            stores: Some(Stores::Record(shadow)),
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
                && rom.read_image_bytes(PhysicalAddress(origin), 1)
                    == Some(std::slice::from_ref(&byte));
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
        if self.counts_only {
            return;
        }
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
        self.code_observer
            .get_or_insert_with(Box::default)
            .counts_only = false;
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
        observer.counts_only = false;
        observer
            .stores
            .get_or_insert_with(|| Stores::Record(StoreShadow::new(bytes)));
    }

    /// Drain the record. Each drain starts afresh, so a line fetched again
    /// afterwards is reported again. Changes continue from the fills before
    /// the drain. An active code capture keeps its segments, retired code
    /// and any drop count. Replay checks only fills since the last drain.
    pub fn take_code_record(&mut self) -> Option<CodeRecord> {
        let observer = self
            .code_observer
            .as_mut()
            .filter(|observer| !observer.counts_only)?;
        observer.seen.clear();
        if let Some(capture) = &mut observer.capture {
            capture.record_drained(observer.record.dropped);
        }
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
            stores: Some(Stores::Record(StoreShadow::new(ram))),
            ..CodeObserver::default()
        }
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
    fn store_positions_preserve_the_full_step_and_only_touch_written_words() {
        let boundary = STEP_WORDS * 4;
        let prefix = 1_u64 << 32;
        let mut steps = StoreSteps::new(boundary * 3, prefix);
        steps.stored(boundary - 1, 2);
        assert_eq!(steps.at(boundary - 8), 0);
        assert_eq!(steps.at(boundary - 4), prefix + 1);
        assert_eq!(steps.at(boundary), prefix + 1);
        assert_eq!(steps.at(boundary + 4), 0);
        steps.completed += 1;
        steps.stored(boundary - 1, 1);
        assert_eq!(steps.at(boundary - 4), prefix + 2);
        assert_eq!(steps.at(boundary), prefix + 1);
        assert!(steps.pages[2].is_none());
    }

    #[test]
    fn replay_must_rewrite_only_the_bytes_replaced_by_an_input() {
        let mut replay = CodeObserver::for_replay(8);
        let pc = 0xffff_ffff_8000_1000;
        replay.stored(pc, PhysicalAddress(0), Some(0..8), b"abcdefgh");
        replay.retired(pc, 0);
        assert_eq!(replay.replay_writer(0, *b"abcd"), Some((0x8000_1000, 1)));
        assert_eq!(replay.replay_writer(4, *b"efgh"), Some((0x8000_1000, 1)));

        // An input replaces the last byte of one word and the first of
        // the next. Even identical replacement values revoke both writers.
        replay.supplied(3..5);
        assert_eq!(replay.replay_writer(0, *b"abcd"), None);
        assert_eq!(replay.replay_writer(4, *b"efgh"), None);
        replay.stored(pc + 4, PhysicalAddress(3), Some(3..4), b"d");
        replay.retired(pc + 4, 0);
        assert_eq!(replay.replay_writer(0, *b"abcd"), Some((0x8000_1004, 2)));
        assert_eq!(replay.replay_writer(4, *b"efgh"), None);
        replay.stored(pc + 8, PhysicalAddress(4), Some(4..5), b"e");
        assert_eq!(replay.replay_writer(4, *b"efgh"), Some((0x8000_1008, 3)));
        assert_eq!(replay.replay_writer(0, *b"abcd"), Some((0x8000_1004, 2)));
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
        observer.copied_from_rom(at(0), 0x40..0x80, ROM + 0x200, &[0; 0x40], &image());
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
        observer.copied_from_rom(at(0), 0..0x10, ROM + 0xffc, &[0; 0x10], &image());
        observer.read(at(1), 1, 0..8, &[0xfc, 0xfd, 0xfe, 0xff, 0, 0, 0, 0], &rom);
        assert_eq!(reads(&mut observer), [(1, ROM + 0xffc, 4, 1)]);
    }

    #[test]
    fn zeros_that_the_header_checksum_proves_are_not_image_bytes() {
        let mut bytes = vec![0; 0x1000];
        bytes[..4].copy_from_slice(&CartridgeImage::Z64_SIGNATURE);
        bytes[0x10..0x18].copy_from_slice(&0xf8ca_4ddc_303a_4ddc_u64.to_be_bytes());
        let rom = CartridgeImage::from_bytes(bytes).unwrap();
        assert!(
            rom.read_bytes(PhysicalAddress(ROM + 0x1000), 0x10)
                .is_some()
        );
        let mut shadow = StoreShadow::new(LINE_BYTES);
        let mut observer = observer(LINE_BYTES);
        observer.copied_from_rom(at(0), 0..0x10, ROM + 0xff8, &[0; 0x10], &rom);
        observer.read(at(1), 1, 4..12, &[0; 8], &rom);
        assert_eq!(reads(&mut observer), [(1, ROM + 0xffc, 4, 1)]);
        for (origin, address) in shadow.origins(0..LINE_BYTES).iter_mut().zip(ROM + 0xff8..) {
            *origin = address;
        }
        let words = shadow.rom_words(0..LINE_BYTES, &[0; LINE_BYTES], &rom);
        assert_eq!(words[..3], [Some(ROM + 0xff8), Some(ROM + 0xffc), None]);
        assert!(words[3..].iter().all(Option::is_none));
    }

    #[test]
    fn a_restore_forgets_cartridge_origins() {
        let rom = image();
        let entry = VirtualAddress(0);
        let mut machine = Machine::new(entry);
        let snapshot = machine.snapshot();
        machine.enable_code_store_record();
        let observer = machine.code_observer.as_mut().unwrap();
        observer.copied_from_rom(at(0), 0..4, ROM + 0x10, &[0; 0x4], &image());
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
        observer.copied_from_rom(at(0), 0..0x10, ROM, &[0; 0x10], &image());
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
            observer.filled(GuestTime::default(), address, [7; LINE_BYTES], None);
            assert_eq!(
                machine.take_code_record().unwrap().lines[0].stores[0],
                writer
            );
        }
    }

    #[test]
    fn a_line_that_returns_to_earlier_bytes_lists_each_change() {
        let mut observer = CodeObserver::default();
        let (a, b) = ([1; LINE_BYTES], [2; LINE_BYTES]);
        // The fill address need not be the line's first byte.
        let line = PhysicalAddress(0x2000);
        for (ticks, bytes) in [(1, a), (2, a), (3, b), (4, a), (5, a)] {
            observer.filled(at(ticks), PhysicalAddress(0x2008), bytes, None);
        }
        observer.rebase(0x100, true);
        observer.filled(at(6), line, a, None);
        let changes: Vec<_> = observer
            .record
            .changes
            .iter()
            .map(|change| {
                (
                    change.at.ticks(),
                    change.physical,
                    change.bytes[0],
                    change.replaced,
                )
            })
            .collect();
        assert_eq!(
            changes,
            [
                (1, line, 1, None),
                (3, line, 2, Some(a)),
                (4, line, 1, Some(b)),
                (6, line, 1, None)
            ]
        );
        // The distinct list keeps each version once.
        assert_eq!(observer.record.lines.len(), 2);
    }

    #[test]
    fn a_filled_word_names_its_cartridge_address_while_it_holds_copied_bytes() {
        let rom = image();
        let mut first = observer(0x100);
        // RAM 0x40..0x60 holds image bytes 0x200..0x220 (0x00, 0x01, ...),
        // except word 1, which is copied from 0x300 by a second transfer.
        let mut line: [u8; LINE_BYTES] = std::array::from_fn(|index| index as u8);
        first.copied_from_rom(at(0), 0x40..0x60, ROM + 0x200, &line, &rom);
        first.copied_from_rom(at(0), 0x44..0x48, ROM + 0x300, &[0; 4], &rom);
        line[4..8].copy_from_slice(&[0x00, 0x01, 0x02, 0x03]);
        // A CPU store to word 2 clears its origin even with the same value.
        first.stored(1, PhysicalAddress(0x48), Some(0x48..0x4c), &line[8..12]);
        // Word 3 differs from the image, as if another device rewrote it.
        line[12] ^= 0xff;
        first.filled(at(2), PhysicalAddress(0x40), line, Some((0x40..0x60, &rom)));
        let words = first.record.lines[0].rom;
        assert_eq!(
            words[..4],
            [Some(ROM + 0x200), Some(ROM + 0x300), None, None]
        );
        assert_eq!(
            words[4..],
            [4, 5, 6, 7].map(|word| Some(ROM + 0x200 + 4 * word))
        );
        // Bytes from two places within one word are not one copied word,
        // even though each byte matches the image.
        let mut split_observer = observer(0x100);
        split_observer.copied_from_rom(at(0), 0x40..0x42, ROM + 0x200, &[0; 2], &rom);
        split_observer.copied_from_rom(at(0), 0x42..0x44, ROM + 0x400, &[0; 2], &rom);
        let mut split = [0; LINE_BYTES];
        split[..4].copy_from_slice(&[0x00, 0x01, 0x00, 0x01]);
        split_observer.filled(
            at(1),
            PhysicalAddress(0x40),
            split,
            Some((0x40..0x60, &rom)),
        );
        assert_eq!(split_observer.record.lines[0].rom, [None; 8]);
    }
}
