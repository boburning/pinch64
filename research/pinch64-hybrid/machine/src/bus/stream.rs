// SPDX-License-Identifier: GPL-3.0-or-later

//! One length-delimited entry at a time. Bind every interval to the
//! following checkpoint and the entire recording to a separate receipt.

#[cfg(test)]
mod tests;

use super::{BusEvent, BusTiming};
use crate::{
    CpuObservation, Machine, Position, cop0::Cop0, cop1::Cop1, cpu_stall::CpuStall, machine::HiLo,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{self, Read, Write};

const TAG: &[u8] = b"pinch64/hybrid-bus/v2\0";
const MAX_FRAME: usize = 1 << 24; // larger than a full 8 MiB start
const PAGE: usize = 4096;

/// Keep this separately from the recording. A shorter, internally valid
/// log or one with a substituted start must not pass for the same run.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BusIdentity {
    /// One recording profile for all starts, including restores and resets.
    pub contract: BusTiming,
    pub at: Position,
    pub starts: u64,
    pub checkpoints: u64,
    pub sha256: [u8; 32],
}

#[derive(Serialize, Deserialize)]
pub(crate) struct CpuState {
    pub(crate) cpu: CpuObservation,
    pub(crate) hi_lo: HiLo,
    pub(crate) cop1: Cop1,
    pub(crate) cop2_latch: u64,
    pub(crate) cop0: Cop0,
    pub(crate) stall: CpuStall,
}

impl CpuState {
    fn of(m: &Machine) -> Box<Self> {
        Box::new(Self {
            cpu: m.cpu,
            hi_lo: m.hi_lo,
            cop1: m.cop1,
            cop2_latch: m.cop2_latch,
            cop0: m.checkpoint_cop0(),
            stall: m.cpu_stall.expect("cartridge"),
        })
    }
}

#[derive(Serialize, Deserialize)]
pub(super) enum Entry {
    Start {
        contract: BusTiming,
        state: Box<CpuState>,
        ram: Vec<u8>,
    },
    Event(BusEvent),
    Checkpoint {
        state: Box<CpuState>,
        // Installed offsets. Omit unchanged pages, never missing chips.
        pages: Vec<(u32, [u8; 32])>,
        preceding: [u8; 32],
    },
    End {
        preceding: [u8; 32],
    },
}

#[derive(Default)]
struct Record {
    whole: Sha256,
    interval: Sha256,
    at: Position,
    starts: u64,
    checkpoints: u64,
}

impl Record {
    fn header(schema: [u8; 32]) -> Self {
        let mut record = Self::default();
        record.whole.update(TAG);
        record.whole.update(schema);
        record
    }

    fn frame(&mut self, at: Position, length: [u8; 4], bytes: &[u8]) {
        self.at = at;
        self.whole.update(length);
        self.whole.update(bytes);
        self.interval.update(length);
        self.interval.update(bytes);
    }

    fn preceding(&mut self) -> [u8; 32] {
        std::mem::take(&mut self.interval).finalize().into()
    }

    fn identity(self) -> BusIdentity {
        BusIdentity {
            contract: BusTiming,
            at: self.at,
            starts: self.starts,
            checkpoints: self.checkpoints,
            sha256: self.whole.finalize().into(),
        }
    }
}

pub(crate) struct Recorder {
    output: Box<dyn Write + Send>,
    failed: Option<io::Error>,
    record: Record,
    // None during exact boot and between segments.
    previous: Option<Vec<u8>>,
    staged: Vec<BusEvent>,
    mi_mode: (bool, bool),
}

impl Recorder {
    pub(crate) fn new(mut output: Box<dyn Write + Send>) -> io::Result<Self> {
        let schema = crate::snapshot::schema();
        output.write_all(TAG)?;
        output.write_all(&schema)?;
        Ok(Self {
            output,
            failed: None,
            record: Record::header(schema),
            previous: None,
            staged: Vec::new(),
            mi_mode: (false, false),
        })
    }

    pub(super) fn start(&mut self, at: Position, machine: &Machine) {
        let ram = machine.ram.to_vec();
        self.previous = Some(ram.clone());
        self.mi_mode = (false, false);
        self.record.starts += 1;
        self.write(
            at,
            Entry::Start {
                contract: BusTiming,
                state: CpuState::of(machine),
                ram,
            },
        );
    }

    pub(super) fn mi_mode(&mut self, at: Position, repeat: bool, upper: bool) {
        if self.mi_mode != (repeat, upper) {
            self.event(at, BusEvent::MiMode { repeat, upper });
            self.mi_mode = (repeat, upper);
        }
    }

    pub(crate) fn stage(&mut self, event: BusEvent) {
        self.staged.push(event);
    }

    pub(super) fn stop_step(&mut self, effect: Option<BusEvent>) {
        // A watch or shutdown can depend on a word fetched from outside
        // RAM. Only that fetch can have committed before the stop.
        if let Some(effect) = effect {
            self.staged.retain(|e| matches!(e, BusEvent::Fetch { .. }));
            self.staged.push(effect);
        } else {
            self.staged.clear();
        }
    }

    pub(super) fn commit_step(&mut self, at: Position) {
        if self.staged.is_empty() {
            return;
        }
        let mut events = std::mem::take(&mut self.staged);
        for event in events.drain(..) {
            self.event(at, event);
        }
        self.staged = events;
    }

    pub(super) fn event(&mut self, at: Position, event: BusEvent) {
        self.write(at, Entry::Event(event));
    }

    pub(super) fn checkpoint(&mut self, at: Position, machine: &Machine) {
        let previous = self.previous.as_mut().expect("active recording");
        let mut pages = Vec::new();
        for (i, (old, new)) in previous
            .chunks_mut(PAGE)
            .zip(machine.ram.chunks(PAGE))
            .enumerate()
        {
            if old != new {
                old.copy_from_slice(new);
                pages.push(((i * PAGE) as u32, Sha256::digest(new).into()));
            }
        }
        let preceding = self.record.preceding();
        self.record.checkpoints += 1;
        self.write(
            at,
            Entry::Checkpoint {
                state: CpuState::of(machine),
                pages,
                preceding,
            },
        );
    }

    pub(super) fn end_segment(&mut self) {
        self.previous = None;
    }

    fn write(&mut self, at: Position, entry: Entry) {
        if self.failed.is_some() {
            return;
        }
        let bytes = postcard::to_allocvec(&(at, entry)).expect("plain bus data");
        assert!(bytes.len() <= MAX_FRAME);
        let length = (bytes.len() as u32).to_le_bytes();
        self.record.frame(at, length, &bytes);
        // Never change guest execution because a host write failed. The
        // first error prevents publication of an identity, even after rewind.
        self.failed = self
            .output
            .write_all(&length)
            .and_then(|()| self.output.write_all(&bytes))
            .err();
    }

    pub(crate) fn finish(mut self) -> io::Result<BusIdentity> {
        let preceding = self.record.preceding();
        self.write(self.record.at, Entry::End { preceding });
        if let Some(error) = self.failed {
            return Err(error);
        }
        if self.record.starts == 0 {
            return Err(invalid("recording ended before takeover"));
        }
        self.output.flush()?;
        Ok(self.record.identity())
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

impl BusIdentity {
    /// Inspect a trusted, same-build recording. The callback gets the
    /// one-based segment and position of each interaction. Treat everything
    /// observed as provisional until the end of the stream passes. This
    /// checks the recording, not whether a CPU can reproduce the guest.
    pub fn verify(
        &self,
        input: impl Read,
        mut visit: impl FnMut(u64, Position, &BusEvent),
    ) -> io::Result<()> {
        self.inspect(input, |segment, at, entry| {
            if let Entry::Event(event) = entry {
                visit(segment, at, &event);
            }
            Ok(())
        })
    }

    // One framing, sequencing and integrity check for both consumers.
    // A caller cannot accept a prefix or skip the separate receipt.
    pub(super) fn inspect<E: From<io::Error>>(
        &self,
        mut input: impl Read,
        mut visit: impl FnMut(u64, Position, Entry) -> Result<(), E>,
    ) -> Result<(), E> {
        let mut tag = [0; TAG.len()];
        let mut schema = [0; 32];
        input.read_exact(&mut tag)?;
        input.read_exact(&mut schema)?;
        if tag != TAG || schema != crate::snapshot::schema() {
            return Err(invalid("different bus log or build").into());
        }
        let mut record = Record::header(schema);
        let mut checked = false;
        let mut installed = 0;
        let mut bytes = Vec::new();
        loop {
            let mut length = [0; 4];
            input.read_exact(&mut length)?;
            let n = u32::from_le_bytes(length) as usize;
            if !(1..=MAX_FRAME).contains(&n) {
                return Err(invalid("bad bus entry length").into());
            }
            bytes.resize(n, 0);
            input.read_exact(&mut bytes)?;
            let ((at, entry), rest): ((Position, Entry), _) =
                postcard::take_from_bytes(&bytes).map_err(|_| invalid("bad bus entry"))?;
            if !rest.is_empty() {
                return Err(invalid("extra bytes in bus entry").into());
            }
            if !matches!(entry, Entry::Start { .. })
                && (record.starts == 0
                    || at.retired < record.at.retired
                    || at.faults < record.at.faults)
            {
                return Err(invalid("missing start or backwards position").into());
            }
            let done = matches!(entry, Entry::End { .. });
            match &entry {
                Entry::Start { ram, .. } => {
                    if (record.starts != 0 && !checked)
                        || !matches!(ram.len(), 0x40_0000 | 0x80_0000)
                    {
                        return Err(invalid("invalid bus log start").into());
                    }
                    installed = ram.len();
                    record.starts += 1;
                    checked = false;
                }
                Entry::Event(event) => {
                    if let BusEvent::Write { offset, bytes } = event
                        && (bytes.is_empty()
                            || (*offset as usize).saturating_add(bytes.len()) > installed)
                    {
                        return Err(invalid("invalid RDRAM write").into());
                    }
                    checked = false;
                }
                Entry::Checkpoint {
                    preceding, pages, ..
                } => {
                    if *preceding != record.preceding() {
                        return Err(invalid("corrupt checkpoint interval").into());
                    }
                    if pages.iter().any(|&(offset, _)| {
                        offset as usize >= installed || !(offset as usize).is_multiple_of(PAGE)
                    }) || pages.windows(2).any(|pair| pair[0].0 >= pair[1].0)
                    {
                        return Err(invalid("invalid checkpoint pages").into());
                    }
                    record.checkpoints += 1;
                    checked = true;
                }
                Entry::End { preceding } => {
                    if !checked || record.at != at || *preceding != record.preceding() {
                        return Err(invalid("missing or corrupt final checkpoint").into());
                    }
                }
            }
            record.frame(at, length, &bytes);
            visit(record.starts, at, entry)?;
            if done {
                break;
            }
        }
        let mut extra = [0];
        if input.read(&mut extra)? != 0 || record.identity() != *self {
            return Err(invalid("different recording or bytes after end").into());
        }
        Ok(())
    }
}
