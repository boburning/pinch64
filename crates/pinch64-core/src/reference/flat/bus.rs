// SPDX-License-Identifier: GPL-3.0-or-later

//! A log of everything that enters the CPU from outside it while the coarse
//! runtime plays, and what a replay of that log reads back.
//!
//! **Position.** Each entry stands at a [`Position`]: how many instructions
//! have retired under the runtime, and how many exceptions its instructions
//! have taken. The second number orders entries at one count, because an
//! instruction that takes an exception does not retire. Guest time is not a
//! position. It depends on the timing contract, and a replay has none.
//!
//! **Entries.** The log begins with the CPU's state and all of RDRAM where
//! the runtime takes over. After that come:
//! * each load and fetch by the CPU that RDRAM does not answer, with its
//!   bytes;
//! * each store that leaves the CPU for something other than RDRAM, with all
//!   the bits that it drives. It enters nothing, but a replay that stores
//!   something else has gone wrong there. In the MI's repeat mode a store to
//!   RDRAM is one of these, and what it did follows as a device's write;
//! * guest time, the interrupt lines and Random before each COP0 instruction
//!   that can see one of them, and what it writes to the timer, Status or
//!   Cause;
//! * each interrupt taken, with the lines, and each watch exception that waited for the end
//!   of a slice;
//! * the bytes that anything but the CPU wrote to RDRAM, before the next
//!   instruction runs;
//! * checkpoints, where the host asks for them.
//!
//! A restored snapshot, and a guest that comes back from the reference
//! machine, begin the log again with a new state. A checkpoint stands before
//! each new state and before the end, so nothing that ran goes unchecked.
//!
//! **Checkpoints.** One holds the CPU's registers, COP0 and the TLB, a hash
//! of each RDRAM page that changed since the last one, and a digest of the log's
//! own bytes since then. Hidden RDRAM is left out, since the CPU cannot read
//! it. So are the interrupt lines in Cause, which are inputs, and guest time.
//!
//! The log is made from the game's memory, so keep the log of a private game
//! private. It is read only by the build of the core that wrote it.

use super::*;
use crate::CpuObservation;
use sha2::{Digest, Sha256};
use std::io::{self, Read, Write};

const TAG: &[u8; 20] = b"pinch64/bus-log/v1\0\0";
/// Larger than any entry, whose largest part is all of RDRAM.
const MOST_BYTES: u32 = 1 << 24;
const PAGE: usize = 4096;
/// The interrupt lines in Cause that something outside the CPU drives.
pub(super) const LINES: u32 = 0xfc00;

/// A place in the instructions that ran under the coarse runtime.
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    Eq,
    Ord,
    PartialEq,
    PartialOrd,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct Position {
    /// Instructions retired.
    pub retired: u64,
    /// Exceptions that instructions took. Interrupts are not among them.
    pub faults: u64,
}

impl std::fmt::Display for Position {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "instruction {} (fault {})", self.retired, self.faults)
    }
}

/// The CPU's own state.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct CpuState {
    pub(super) cpu: CpuObservation,
    pub(super) hi_lo: crate::machine::HiLo,
    pub(super) cop1: crate::cop1::Cop1,
    pub(super) cop2_latch: u64,
    pub(super) cop0: Cop0,
    pub(super) stall: crate::cpu_stall::CpuStall,
}

impl CpuState {
    fn of(machine: &Machine) -> Self {
        let mut cop0 = machine.cop0.expect("the full console profile");
        if machine.dp.as_ref().is_some_and(crate::dp::Dpc::tick_owed) {
            // The last instruction has retired, but Random follows only when
            // the host has drawn.
            cop0.tlb.advance();
        }
        Self {
            cpu: machine.cpu,
            hi_lo: machine.hi_lo,
            cop1: machine.cop1,
            cop2_latch: machine.cop2_latch,
            cop0,
            stall: machine.cpu_stall.expect("the full console profile"),
        }
    }

    /// Each named value that a checkpoint compares.
    fn values(&self) -> Vec<(String, u64)> {
        let mut values = Vec::with_capacity(256);
        let mut add = |name: &str, value: u64| values.push((name.to_owned(), value));
        add("pc", self.cpu.pc.0);
        // A real slot's addresses are aligned, so all ones can say none.
        let slot = self.cpu.delay_slot;
        add("branch pc", slot.map_or(!0, |slot| slot.branch_pc.0));
        add("resume pc", slot.map_or(!0, |slot| slot.resume_pc.0));
        add("hi", self.hi_lo.hi);
        add("lo", self.hi_lo.lo);
        add("fcsr", self.cop1.fcsr().into());
        add("cop2 latch", self.cop2_latch);
        for (index, &value) in self.cpu.gpr.iter().enumerate() {
            add(&format!("r{index}"), value);
        }
        for (index, &value) in self.cop1.registers().iter().enumerate() {
            add(&format!("f{index}"), value);
        }
        self.cop0.replayed_values(LINES, &mut add);
        values
    }
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct Checkpoint {
    state: CpuState,
    /// Hashes of the pages that changed since the last checkpoint or start.
    pages: Vec<(u32, [u8; 8])>,
    /// SHA-256 of the entries since the last checkpoint.
    log: [u8; 32],
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) enum Entry {
    Start {
        state: Box<CpuState>,
        ram: Vec<u8>,
    },
    Load {
        pc: u32,
        physical: u32,
        bytes: Vec<u8>,
    },
    Store {
        pc: u32,
        physical: u32,
        bytes: Vec<u8>,
    },
    Cop0 {
        pc: u32,
        time: u64,
        lines: u32,
        random: u8,
        /// The register that it writes the timer, Status or Cause from.
        value: Option<u64>,
    },
    Write {
        physical: u32,
        bytes: Vec<u8>,
    },
    Interrupt {
        lines: u32,
    },
    Watch,
    Checkpoint(Box<Checkpoint>),
    /// Nothing follows. Without it the log was cut short.
    End {
        checkpoints: u64,
        log: [u8; 32],
    },
}

impl Entry {
    /// Whether the instruction at the entry's position consumes it.
    pub(super) fn is_input(&self) -> bool {
        matches!(
            self,
            Self::Load { .. } | Self::Store { .. } | Self::Cop0 { .. }
        )
    }

    fn name(&self) -> &'static str {
        match self {
            Self::Start { .. } => "a start",
            Self::Load { .. } => "a load",
            Self::Store { .. } => "a store",
            Self::Cop0 { .. } => "a COP0 input",
            Self::Write { .. } => "a device write",
            Self::Interrupt { .. } => "an interrupt",
            Self::Watch => "a watch exception",
            Self::Checkpoint(_) => "a checkpoint",
            Self::End { .. } => "the end",
        }
    }
}

fn hash(page: &[u8]) -> [u8; 8] {
    *Sha256::digest(page)
        .first_chunk()
        .expect("a digest has 32 bytes")
}

/// RDRAM as it was, so that only pages that differ are hashed again.
#[derive(Default)]
struct Pages {
    ram: Vec<u8>,
    hashes: Vec<[u8; 8]>,
}

impl Pages {
    fn of(ram: &[u8]) -> Self {
        Self {
            ram: ram.to_vec(),
            hashes: ram.chunks(PAGE).map(hash).collect(),
        }
    }

    /// Follow `ram`, and return the pages that differ from before.
    fn update(&mut self, ram: &[u8]) -> Vec<(u32, [u8; 8])> {
        let mut changed = Vec::new();
        let pages = self.ram.chunks_mut(PAGE).zip(ram.chunks(PAGE));
        for (index, (before, now)) in pages.enumerate() {
            if before != now {
                before.copy_from_slice(now);
                self.hashes[index] = hash(now);
                changed.push((index as u32, self.hashes[index]));
            }
        }
        changed
    }
}

/// What a finished log holds.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct BusLogSummary {
    pub at: Position,
    pub bytes: u64,
    pub entries: u64,
    /// Bytes that devices wrote to RDRAM.
    pub device_bytes: u64,
    pub starts: u64,
    pub checkpoints: u64,
    /// SHA-256 of all of it.
    pub sha256: [u8; 32],
}

/// A log being written. See the module notes.
pub struct BusLog {
    sink: Box<dyn Write + Send>,
    whole: Sha256,
    digest: Sha256,
    /// Whether the log has the state that the guest goes on from.
    started: bool,
    pages: Pages,
    /// Inputs of an instruction that may still be put off for drawing.
    staged: Vec<Entry>,
    summary: BusLogSummary,
    failed: Option<io::Error>,
}

impl BusLog {
    pub fn new(sink: Box<dyn Write + Send>) -> Self {
        let mut log = Self {
            sink,
            whole: Sha256::new(),
            digest: Sha256::new(),
            started: false,
            pages: Pages::default(),
            staged: Vec::new(),
            summary: BusLogSummary::default(),
            failed: None,
        };
        log.put(TAG);
        log.put(&crate::snapshot::schema());
        log
    }

    fn put(&mut self, bytes: &[u8]) {
        if self.failed.is_none() {
            self.failed = self.sink.write_all(bytes).err();
            self.summary.bytes += bytes.len() as u64;
            self.whole.update(bytes);
        }
    }

    fn write(&mut self, at: Position, entry: &Entry) {
        let payload = postcard::to_allocvec(&(at, entry)).expect("plain data");
        let length = (payload.len() as u32).to_le_bytes();
        self.digest.update(length);
        self.digest.update(&payload);
        self.put(&length);
        self.put(&payload);
        self.summary.at = at;
        self.summary.entries += 1;
    }

    /// End the log. An error is the first that writing it met.
    pub fn finish(mut self) -> io::Result<BusLogSummary> {
        let end = Entry::End {
            checkpoints: self.summary.checkpoints,
            log: std::mem::take(&mut self.digest).finalize().into(),
        };
        self.write(self.summary.at, &end);
        self.summary.sha256 = std::mem::take(&mut self.whole).finalize().into();
        match self.failed.take() {
            Some(error) => Err(error),
            None => self.sink.flush().map(|()| self.summary),
        }
    }
}

/// The host's side of the log, not guest state.
#[derive(Default)]
pub(crate) enum Bus {
    #[default]
    Off,
    Record(Box<BusLog>),
    Replay(Box<Feed>),
}

/// Why a replay stopped.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Mismatch {
    /// The log does not begin as this build of the core writes one.
    Foreign,
    /// An entry cannot be read, or the log ends without saying so.
    Damaged(String),
    /// The entries before a checkpoint do not have the digest it holds.
    Digest,
    /// An instruction asked the outside for something else than the log has.
    Input { wanted: String, logged: String },
    /// The replay went past an entry.
    Passed(&'static str),
    /// The CPU's state does not allow what the log has here.
    Refused(&'static str),
    /// The CPU waits for an interrupt that the log has later or not at all.
    Waits,
    /// The machine cannot go on.
    Stopped(ExecutionExit),
    /// The state at a checkpoint differs: each value that does, as logged
    /// and as replayed, and the physical address of each page that does.
    State {
        values: Vec<(String, u64, u64)>,
        pages: Vec<u32>,
    },
}

impl std::fmt::Display for Mismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Foreign => f.write_str("the log is not from this build of the core"),
            Self::Damaged(why) => write!(f, "the log is damaged: {why}"),
            Self::Digest => f.write_str("the entries before this do not have their digest"),
            Self::Input { wanted, logged } => {
                write!(f, "the replay wants {wanted}, but the log has {logged}")
            }
            Self::Passed(entry) => write!(f, "the replay went past {entry}"),
            Self::Refused(what) => write!(f, "the replay cannot take {what} here"),
            Self::Waits => f.write_str("the replay waits for an interrupt that did not come here"),
            Self::Stopped(exit) => write!(f, "the replay cannot go on: {exit:?}"),
            Self::State { values, pages } => {
                f.write_str("the state differs:")?;
                for (name, logged, replayed) in values {
                    write!(f, " {name} {logged:#x} logged {replayed:#x} replayed,")?;
                }
                write!(f, " {} pages", pages.len())?;
                for page in pages.iter().take(16) {
                    write!(f, " {page:#x}")?;
                }
                Ok(())
            }
        }
    }
}

/// Where and why a replay stopped.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Divergence {
    pub at: Position,
    pub pc: u64,
    /// Checkpoints that matched before it.
    pub checkpoints: u64,
    pub why: Mismatch,
}

impl std::fmt::Display for Divergence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self {
            at,
            pc,
            checkpoints,
            why,
        } = self;
        write!(
            f,
            "after {checkpoints} matching checkpoints, at {at}, pc {pc:#x}: {why}"
        )
    }
}

impl std::error::Error for Divergence {}

/// A log being read.
pub(crate) struct Feed {
    source: Box<dyn Read + Send>,
    /// Of every byte read.
    whole: Sha256,
    digest: Sha256,
    pub(super) head: Option<(Position, Entry)>,
    /// Page hashes that the log gives, and the replay's own.
    logged: Vec<[u8; 8]>,
    pages: Pages,
    pub(super) checkpoints: u64,
    /// Where the machine stands, for its own instruction's inputs.
    at: Position,
    /// What an instruction under way asked for in vain.
    problem: Option<Mismatch>,
}

impl Feed {
    pub(super) fn open(mut source: Box<dyn Read + Send>) -> Result<Self, Mismatch> {
        let mut header = [0; TAG.len() + 32];
        source
            .read_exact(&mut header)
            .map_err(|_| Mismatch::Foreign)?;
        let (tag, schema) = header.split_at(TAG.len());
        if tag != TAG || schema != crate::snapshot::schema() {
            return Err(Mismatch::Foreign);
        }
        let mut feed = Self {
            source,
            whole: Sha256::new_with_prefix(header),
            digest: Sha256::new(),
            head: None,
            logged: Vec::new(),
            pages: Pages::default(),
            checkpoints: 0,
            at: Position::default(),
            problem: None,
        };
        feed.advance()?;
        Ok(feed)
    }

    /// Read the next entry into `head`, and return the one that was there.
    pub(super) fn advance(&mut self) -> Result<Option<(Position, Entry)>, Mismatch> {
        if let Some((_, Entry::End { .. })) = self.head {
            return Err(Mismatch::Damaged("an entry after the end".into()));
        }
        let damaged = |error: io::Error| Mismatch::Damaged(error.to_string());
        let mut length = [0; 4];
        self.source.read_exact(&mut length).map_err(damaged)?;
        let bytes = u32::from_le_bytes(length);
        if bytes > MOST_BYTES {
            return Err(Mismatch::Damaged(format!("an entry of {bytes} bytes")));
        }
        let mut payload = vec![0; bytes as usize];
        self.source.read_exact(&mut payload).map_err(damaged)?;
        let (entry, rest) = postcard::take_from_bytes::<(Position, Entry)>(&payload)
            .map_err(|error| Mismatch::Damaged(error.to_string()))?;
        if !rest.is_empty() {
            return Err(Mismatch::Damaged("bytes after an entry".into()));
        }
        let before = match &entry.1 {
            Entry::Checkpoint(point) => Some(&point.log),
            Entry::End { log, .. } => Some(log),
            _ => None,
        };
        if let Some(before) = before
            && <[u8; 32]>::from(std::mem::take(&mut self.digest).finalize()) != *before
        {
            return Err(Mismatch::Digest);
        }
        self.digest.update(length);
        self.digest.update(&payload);
        self.whole.update(length);
        self.whole.update(&payload);
        Ok(self.head.replace(entry))
    }

    /// At the end of the log, make sure of it. Returns the digest of all of it.
    pub(super) fn finish(&mut self) -> Result<[u8; 32], Mismatch> {
        match self.source.read(&mut [0]) {
            Ok(0) => Ok(self.whole.clone().finalize().into()),
            Ok(_) => Err(Mismatch::Damaged("bytes after the end".into())),
            Err(error) => Err(Mismatch::Damaged(error.to_string())),
        }
    }

    /// The input that the instruction under way asks for, if the log has one
    /// here that `accepts`.
    fn input<T>(&mut self, wanted: String, accepts: impl Fn(&Entry) -> Option<T>) -> Option<T> {
        if self.problem.is_some() {
            return None;
        }
        let found = match &self.head {
            Some((at, entry)) if *at == self.at => accepts(entry),
            _ => None,
        };
        let next = match found {
            Some(_) => self.advance().map(|_| ()),
            None => Err(Mismatch::Input {
                wanted,
                logged: self.describe(),
            }),
        };
        self.problem = next.err();
        found.filter(|_| self.problem.is_none())
    }

    fn describe(&self) -> String {
        let Some((at, entry)) = &self.head else {
            return "nothing".into();
        };
        let what = match entry {
            Entry::Load {
                pc,
                physical,
                bytes,
            }
            | Entry::Store {
                pc,
                physical,
                bytes,
            } => format!(
                "{} at {physical:#x} from {pc:#x} of {bytes:02x?}",
                entry.name()
            ),
            Entry::Cop0 { pc, value, .. } => {
                format!("{} from {pc:#x} that writes {value:x?}", entry.name())
            }
            _ => entry.name().to_owned(),
        };
        format!("{what} at {at}")
    }
}

impl Machine {
    /// Write a [`BusLog`] of what the coarse runtime runs from here on, or
    /// from where it takes over. The guest does not notice.
    pub fn attach_bus_log(&mut self, mut log: BusLog) {
        log.started = false;
        self.bus = Bus::Record(Box::new(log));
    }

    /// Stop writing the log.
    pub fn detach_bus_log(&mut self) -> Option<BusLog> {
        self.end_logged_state();
        self.watch_device_writes(false);
        match std::mem::take(&mut self.bus) {
            Bus::Record(log) => Some(*log),
            other => {
                self.bus = other;
                None
            }
        }
    }

    /// Put a checkpoint in the log. Between requests only. Does nothing
    /// without a log or before the runtime takes over.
    pub fn checkpoint_bus_log(&mut self) {
        if !self.flat_engaged() || !matches!(self.bus, Bus::Record(_)) {
            return;
        }
        self.start_bus_log();
        self.log_device_writes();
        let at = self.flat_mode.position;
        let state = CpuState::of(self);
        let Bus::Record(log) = &mut self.bus else {
            return;
        };
        let point = Checkpoint {
            state,
            pages: log.pages.update(&self.ram),
            log: std::mem::take(&mut log.digest).finalize().into(),
        };
        log.summary.checkpoints += 1;
        log.write(at, &Entry::Checkpoint(Box::new(point)));
    }

    /// Instructions retired under the coarse runtime so far, and exceptions
    /// that they took. Snapshots carry both and digests leave them out.
    pub fn flat_position(&self) -> Position {
        self.flat_mode.position
    }

    fn watch_device_writes(&mut self, watch: bool) {
        if let Some(hidden) = self.hidden_rdram.as_mut() {
            hidden.watch_outside_writes(watch);
        }
    }

    /// The state is about to be replaced, or to go to the reference machine:
    /// check what ran up to here. The log then begins again.
    pub(crate) fn end_logged_state(&mut self) {
        if !matches!(&self.bus, Bus::Record(log) if log.started) {
            return;
        }
        self.checkpoint_bus_log();
        self.watch_device_writes(false);
        if let Bus::Record(log) = &mut self.bus {
            log.started = false;
        }
    }

    /// Give the log the state to go on from, if it lacks that.
    pub(super) fn start_bus_log(&mut self) {
        if !matches!(&self.bus, Bus::Record(log) if !log.started) {
            return;
        }
        self.watch_device_writes(true);
        let at = self.flat_mode.position;
        let start = Entry::Start {
            state: Box::new(CpuState::of(self)),
            ram: self.ram.to_vec(),
        };
        if let Bus::Record(log) = &mut self.bus {
            log.started = true;
            log.pages = Pages::of(&self.ram);
            log.summary.starts += 1;
            log.write(at, &start);
        }
    }

    /// Log what devices and the host wrote to RDRAM since the CPU last ran.
    pub(super) fn log_device_writes(&mut self) {
        let Bus::Record(log) = &mut self.bus else {
            return;
        };
        let Some(hidden) = self.hidden_rdram.as_mut() else {
            return;
        };
        let mut ranges = hidden.take_outside_writes();
        ranges.sort_unstable_by_key(|range| range.start);
        let mut merged: Vec<Range<usize>> = Vec::new();
        for range in ranges {
            match merged.last_mut() {
                Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
                _ => merged.push(range),
            }
        }
        for range in merged {
            log.summary.device_bytes += range.len() as u64;
            let write = Entry::Write {
                physical: range.start as u32,
                bytes: self.ram[range].to_vec(),
            };
            log.write(self.flat_mode.position, &write);
        }
    }

    /// Log something that happens between instructions.
    pub(super) fn log_event(&mut self, event: &Entry) {
        self.log_device_writes();
        if let Bus::Record(log) = &mut self.bus {
            log.write(self.flat_mode.position, event);
        }
    }

    /// Before the core's own step of the instruction at the PC.
    pub(super) fn begin_logged_step(&mut self) {
        self.log_device_writes();
        match &mut self.bus {
            Bus::Off => {}
            Bus::Record(log) => log.staged.clear(),
            Bus::Replay(feed) => feed.at = self.flat_mode.position,
        }
    }

    /// After it. `done` is false if it waits for drawing and will run again.
    pub(super) fn end_logged_step(&mut self, done: bool) {
        if let Bus::Record(log) = &mut self.bus {
            for entry in std::mem::take(&mut log.staged) {
                if done {
                    log.write(self.flat_mode.position, &entry);
                }
            }
        }
    }

    /// Whether an access of the CPU leaves it for the log's sake.
    #[inline]
    pub(crate) fn leaves_cpu(&self, physical: PhysicalAddress, width: usize) -> bool {
        !matches!(self.bus, Bus::Off)
            && self.flat_engaged()
            && self.rdram_range(physical, width).is_none()
    }

    /// The same for a store, which the MI's repeat mode also takes out of the
    /// CPU's hands. A replay has no MI and finds that in the log.
    #[inline]
    pub(crate) fn store_leaves_cpu(
        &self,
        address: VirtualAddress,
        physical: PhysicalAddress,
        width: usize,
    ) -> bool {
        self.leaves_cpu(physical, width)
            || match &self.bus {
                Bus::Off => false,
                Bus::Record(_) => {
                    self.flat_engaged()
                        && self.mi_repeat_active()
                        && !self.mi_upper_active()
                        && !self.flat_cached(address)
                }
                Bus::Replay(feed) => matches!(
                    &feed.head,
                    Some((at, Entry::Store { pc, .. }))
                        if *at == feed.at && *pc == self.cpu.pc.0 as u32
                ),
            }
    }

    fn refuse_input(&self, access: Access) -> ExecutionExit {
        ExecutionExit::UnsupportedAddress {
            address: self.cpu.pc,
            access,
        }
    }

    /// A load or fetch that [`Self::leaves_cpu`]: `load` it and log it, or
    /// take it from the log.
    #[cold]
    pub(crate) fn outside_load(
        &mut self,
        physical: PhysicalAddress,
        bytes: &mut [u8],
        load: impl FnOnce(&mut Self, &mut [u8]) -> Result<(), ExecutionExit>,
    ) -> Result<(), ExecutionExit> {
        let (pc, physical) = (self.cpu.pc.0 as u32, physical.0);
        if let Bus::Replay(feed) = &mut self.bus {
            let wanted = format!("{} bytes at {physical:#x} from {pc:#x}", bytes.len());
            let found = feed.input(wanted, |entry| match entry {
                Entry::Load {
                    pc: from,
                    physical: at,
                    bytes: held,
                } if (*from, *at, held.len()) == (pc, physical, bytes.len()) => Some(held.clone()),
                _ => None,
            });
            let Some(found) = found else {
                return Err(self.refuse_input(Access::Load));
            };
            bytes.copy_from_slice(&found);
            return Ok(());
        }
        load(self, bytes)?;
        if let Bus::Record(log) = &mut self.bus {
            log.staged.push(Entry::Load {
                pc,
                physical,
                bytes: bytes.to_vec(),
            });
        }
        Ok(())
    }

    /// The same for a store. A replay only checks it.
    #[cold]
    pub(crate) fn outside_store(
        &mut self,
        physical: PhysicalAddress,
        bytes: &[u8],
        store: impl FnOnce(&mut Self) -> Result<(), ExecutionExit>,
    ) -> Result<(), ExecutionExit> {
        let (pc, physical) = (self.cpu.pc.0 as u32, physical.0);
        if let Bus::Replay(feed) = &mut self.bus {
            let wanted = format!("to store {bytes:02x?} at {physical:#x} from {pc:#x}");
            let found = feed.input(wanted, |entry| match entry {
                Entry::Store {
                    pc: from,
                    physical: at,
                    bytes: held,
                } if (*from, *at, &held[..]) == (pc, physical, bytes) => Some(()),
                _ => None,
            });
            return found.ok_or_else(|| self.refuse_input(Access::Store));
        }
        store(self)?;
        if let Bus::Record(log) = &mut self.bus {
            log.staged.push(Entry::Store {
                pc,
                physical,
                bytes: bytes.to_vec(),
            });
        }
        Ok(())
    }

    /// Before a COP0 instruction that sees guest time, the interrupt lines or
    /// Random: log them, or take them from the log. `value` is what it writes.
    pub(crate) fn outside_cop0(&mut self, value: Option<u64>) -> Result<(), ExecutionExit> {
        if matches!(self.bus, Bus::Off) || !self.flat_engaged() {
            return Ok(());
        }
        let pc = self.cpu.pc.0 as u32;
        let requested = self.rcp_interrupt_requested();
        let cop0 = self.cop0.as_mut().expect("a COP0 instruction");
        match &mut self.bus {
            Bus::Off => {}
            Bus::Record(log) => log.staged.push(Entry::Cop0 {
                pc,
                time: self.cpu.time.ticks(),
                lines: cop0.cause(requested) & LINES,
                random: cop0.tlb.random(),
                value,
            }),
            Bus::Replay(feed) => {
                let wanted = format!("a COP0 input from {pc:#x} that writes {value:x?}");
                let found = feed.input(wanted, |entry| match entry {
                    Entry::Cop0 {
                        pc: from,
                        time,
                        lines,
                        random,
                        value: held,
                    } if (*from, *held) == (pc, value) => Some((*time, *lines, *random)),
                    _ => None,
                });
                let Some((time, lines, random)) = found else {
                    return Err(self.refuse_input(Access::Load));
                };
                self.cpu.time = crate::GuestTime::from_ticks(time);
                cop0.cause = cop0.cause & !LINES | lines & LINES;
                cop0.tlb.set_random(random);
            }
        }
        Ok(())
    }

    pub(super) fn feed(&mut self) -> &mut Feed {
        match &mut self.bus {
            Bus::Replay(feed) => feed,
            _ => unreachable!("only a replay asks"),
        }
    }

    pub(super) fn take_input_problem(&mut self) -> Option<Mismatch> {
        self.feed().problem.take()
    }

    /// Take the state of a start or compare with that of a checkpoint.
    pub(super) fn replay_start(&mut self, at: Position, state: &CpuState, ram: Vec<u8>) {
        self.cpu = state.cpu;
        self.hi_lo = state.hi_lo;
        self.cop1 = state.cop1;
        self.cop2_latch = state.cop2_latch;
        self.cop0 = Some(state.cop0);
        self.cpu_stall = Some(state.stall);
        let pages = Pages::of(&ram);
        let feed = self.feed();
        feed.logged.clone_from(&pages.hashes);
        feed.pages = pages;
        self.hidden_rdram = Some(crate::hidden_rdram::HiddenRdram::new(
            vec![0; ram.len() / 2].into(),
        ));
        self.ram = ram.into();
        self.flat_mode.position = at;
    }

    pub(super) fn replay_checkpoint(&mut self, point: &Checkpoint) -> Result<(), Mismatch> {
        let now = CpuState::of(self);
        let Bus::Replay(feed) = &mut self.bus else {
            unreachable!("only a replay asks");
        };
        feed.pages.update(&self.ram);
        for (page, hash) in &point.pages {
            let Some(held) = feed.logged.get_mut(*page as usize) else {
                return Err(Mismatch::Damaged(format!("page {page}")));
            };
            *held = *hash;
        }
        let values: Vec<_> = point
            .state
            .values()
            .into_iter()
            .zip(now.values())
            .filter(|((_, logged), (_, replayed))| logged != replayed)
            .map(|((name, logged), (_, replayed))| (name, logged, replayed))
            .collect();
        let pages: Vec<_> = (0u32..)
            .zip(feed.logged.iter().zip(&feed.pages.hashes))
            .filter(|(_, (logged, replayed))| logged != replayed)
            .map(|(page, _)| page * PAGE as u32)
            .collect();
        if values.is_empty() && pages.is_empty() {
            feed.checkpoints += 1;
            Ok(())
        } else {
            Err(Mismatch::State { values, pages })
        }
    }
}
