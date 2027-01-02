// SPDX-License-Identifier: GPL-3.0-or-later

use crate::dp::DmaSpan;
use crate::rdp_footprint::Access;
use crate::sp_memory::{BANK_BYTES, SpLocalMemory};
use crate::wider_view::BYTES as MATRIX_BYTES;
use sha2::{Digest, Sha256};

const SP_ADDRESS_MASK: u16 = 0x1ff8;
const RDRAM_ADDRESS_MASK: u32 = 0x00ff_fff8;
const LENGTH_MASK: u32 = 0x0ff8;
const COUNT_MASK: u32 = 0x000f_f000;
const SKIP_MASK: u32 = 0xff80_0000;
pub(crate) const BEAT_BYTES: u32 = 8;
// Five eight-byte beats per nine CPU ticks within a row: two ticks apart,
// with every fifth interval one tick. Accu64 #1038's totals point to about
// 1.8 ticks per beat, and #1040's queued chain to under about 1.91
// (docs/ARCHITECTURE.md). A waiting CPU read does not slow the DMA.
const BEAT_TICKS: u8 = 2;
const SHORT_INTERVAL_EVERY: u32 = 5;
// Accu64 SBR1 with VI format disabled: the RSP's DMEM load returns the
// first word of an eight-byte RD_LEN at gap 16, not 15 (other observers,
// schedules and harnesses see 15–21; docs/ARCHITECTURE.md), so the first
// beat of a transfer started from idle lands 25 CPU ticks after the length
// write. Calibrated for RSP-issued transfers only.
const START_TICKS: u8 = 25;
// Accu64 fixed-address row geometry: 256 rows of eight bytes take
// 2,013–2,355 Count more than one 2,048-byte row, and 32 rows of 64 bytes
// 6–110 more with Cause-only sampling. A row's first beat follows the
// previous row's first beat by at least 19 CPU ticks. A queued successor
// follows its predecessor the same way (inferred).
const ROW_TICKS: u8 = 19;
// Accu64 ISD1 (DSV5 subset) with an RSP-issued eight-byte read: a CPU
// DMEM load at programmed +196 Count returns the old word for 13–14
// Count over a NOP, at +198 the new word for 27–28, and at +216 the new
// word for 13–14 again. Only the +198 load overlaps the beat's port
// turnaround, so a CPU DMEM read granted within 30 CPU ticks after a
// transfer's final inbound beat starts its ordinary service when the
// turnaround ends. This also delays a read held through the transfer,
// which #1040 leaves broad. Fetches and IMEM reads pay none.
const DMEM_TURNAROUND_TICKS: u32 = 30;

#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum Direction {
    ToSp,
    ToRdram,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Registers {
    sp: u16,
    dram: u32,
    length: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Request {
    registers: Registers,
    direction: Direction,
}

#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Active {
    direction: Direction,
    row_length: u32,
    ticks_to_beat: u8,
    /// An inbound DMEM beat has landed. Keep ownership across row transitions.
    holds_dmem: bool,
}

/// The last row of a transfer into DMEM.
#[cfg(feature = "graphics-tasks")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Landing {
    /// Where it begins in DMEM.
    pub(crate) dmem: usize,
    pub(crate) bytes: usize,
    /// Where it began in RDRAM.
    pub(crate) address: u32,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct SpDma {
    programmed_sp: u16,
    programmed_dram: u32,
    current: Registers,
    queued: Option<Request>,
    active: Option<Active>,
    /// The tick of the last final inbound DMEM beat. It holds the CPU's
    /// response for the turnaround. An older beat has no effect on
    /// timing, but stays in the state hash as history.
    dmem_beat: Option<u64>,
    /// Host policy: whether a camera loaded into DMEM is widened
    /// ([`crate::wider_view`]). No part of the guest's state.
    #[serde(skip)]
    pub(crate) wider_view: bool,
}

impl SpDma {
    /// The address and direction of the beat the next CPU tick will execute.
    #[cfg(feature = "rdp-output-window")]
    pub(crate) fn due_beat(&self) -> Option<(crate::PhysicalAddress, bool)> {
        let active = self.active.filter(|active| active.ticks_to_beat == 1)?;
        Some((
            crate::PhysicalAddress(self.current.dram),
            active.direction == Direction::ToRdram,
        ))
    }

    /// RDRAM the active and queued transfers may still access.
    pub(crate) fn rdram_spans(&self) -> [Option<DmaSpan>; 2] {
        [
            self.active.map(|active| {
                self.current.span(
                    active.direction,
                    active.row_length.max(self.current.length & LENGTH_MASK),
                )
            }),
            self.queued.map(|request| {
                request
                    .registers
                    .span(request.direction, request.registers.length & LENGTH_MASK)
            }),
        ]
    }

    /// RDRAM a write of `value` to register `offset` would start or queue a
    /// transfer over.
    pub(crate) fn requested_span(&self, offset: u32, value: u32) -> Option<DmaSpan> {
        let direction = match offset {
            0x08 => Direction::ToSp,
            0x0c => Direction::ToRdram,
            _ => return None,
        };
        let registers = Registers {
            sp: self.programmed_sp,
            dram: self.programmed_dram,
            length: value & (SKIP_MASK | COUNT_MASK | LENGTH_MASK),
        };
        Some(registers.span(direction, registers.length & LENGTH_MASK))
    }

    pub(crate) fn status(&self) -> u16 {
        (u16::from(self.active.is_some()) << 2) | (u16::from(self.queued.is_some()) << 3)
    }

    pub(crate) fn read(&self, offset: u32) -> Option<u32> {
        Some(match offset {
            0x00 => u32::from(self.current.sp),
            0x04 => self.current.dram,
            0x08 | 0x0c => self.current.length,
            0x14 => u32::from(self.queued.is_some()),
            0x18 => u32::from(self.active.is_some()),
            _ => return None,
        })
    }

    pub(crate) fn write(&mut self, offset: u32, value: u32) -> bool {
        match offset {
            0x14 | 0x18 => {} // The dedicated DMA status mirrors are read-only.
            // Reprogramming a full queue is outside the qualified register sequence.
            _ if self.queued.is_some() => return false,
            0x00 => self.programmed_sp = value as u16 & SP_ADDRESS_MASK,
            0x04 => self.programmed_dram = value & RDRAM_ADDRESS_MASK,
            0x08 | 0x0c => {
                let request = Request {
                    registers: Registers {
                        sp: self.programmed_sp,
                        dram: self.programmed_dram,
                        length: value & (SKIP_MASK | COUNT_MASK | LENGTH_MASK),
                    },
                    direction: if offset == 0x08 {
                        Direction::ToSp
                    } else {
                        Direction::ToRdram
                    },
                };
                if self.active.is_some() {
                    self.queued = Some(request);
                } else {
                    self.start(request, START_TICKS);
                }
            }
            _ => return false,
        }
        true
    }

    fn start(&mut self, request: Request, ticks_to_beat: u8) {
        self.current = request.registers;
        self.active = Some(Active {
            direction: request.direction,
            row_length: self.current.length & LENGTH_MASK,
            ticks_to_beat,
            holds_dmem: false,
        });
    }

    /// Ticks from beat `beat` of a row (counted from zero) to the next.
    fn beat_interval(beat: u32) -> u8 {
        if (beat + 1).is_multiple_of(SHORT_INTERVAL_EVERY) {
            BEAT_TICKS - 1
        } else {
            BEAT_TICKS
        }
    }

    /// Ticks from a row's first beat to beat `beats`.
    fn since_first(beats: u32) -> u32 {
        u32::from(BEAT_TICKS) * beats - beats / SHORT_INTERVAL_EVERY
    }

    /// Ticks from a row's last beat to the next row's first beat.
    fn next_row_ticks(row_length: u32) -> u8 {
        let since_first = Self::since_first(row_length / BEAT_BYTES);
        u32::from(ROW_TICKS)
            .saturating_sub(since_first)
            .max(u32::from(BEAT_TICKS)) as u8
    }

    /// Whether a transfer is active. `advance` counts its beat only then.
    pub(crate) fn active(&self) -> bool {
        self.active.is_some()
    }

    /// Busy ticks with stable IMEM, including the tick just serviced.
    /// Stop before this row's last beat, even if queued.
    pub(crate) fn busy_with_stable_imem(&self) -> u64 {
        let Some(active) = self.active else {
            return 0;
        };
        if active.direction == Direction::ToSp && self.current.sp & 0x1000 != 0 {
            return 0;
        }
        // LENGTH counts bytes remaining after the next beat. Count the
        // short intervals from that beat's actual position within the row.
        let last = active.row_length / BEAT_BYTES;
        let next = last - (self.current.length & LENGTH_MASK) / BEAT_BYTES;
        u64::from(active.ticks_to_beat)
            + u64::from(Self::since_first(last) - Self::since_first(next))
    }

    /// An uncached CPU data read waits for the current owner. A
    /// queued successor claims the port only on its own first beat.
    pub(crate) fn holds_dmem(&self) -> bool {
        self.active.is_some_and(|active| active.holds_dmem)
    }

    /// Ticks a CPU DMEM read granted at `now` waits for the turnaround
    /// after a transfer's final inbound beat.
    pub(crate) fn dmem_turnaround(&self, now: u64) -> u32 {
        // Stay exact at the end of guest time: never form beat + 30.
        self.dmem_beat
            .map_or(0, |beat| match now.checked_sub(beat) {
                Some(since) => {
                    DMEM_TURNAROUND_TICKS.saturating_sub(since.min(u64::from(u32::MAX)) as u32)
                }
                None => {
                    DMEM_TURNAROUND_TICKS
                        + (beat - now).min(u64::from(u32::MAX - DMEM_TURNAROUND_TICKS)) as u32
                }
            })
    }

    /// Advance a prefix of the ticks covered by an RSP busy poll, after
    /// the current tick. Only busy reads can observe this interval.
    /// Return elapsed ticks and any RDRAM write.
    #[inline]
    pub(crate) fn advance_poll(
        &mut self,
        ticks: u64,
        memory: &mut SpLocalMemory,
        dram: &mut [u8],
        hidden: Option<&mut crate::hidden_rdram::HiddenRdram>,
        layout: impl FnOnce() -> crate::ri::RdramMap,
    ) -> (u64, Option<std::ops::Range<usize>>) {
        debug_assert!(ticks < self.busy_with_stable_imem());
        let active = self.active.as_mut().expect("busy poll");
        let wait = ticks.min(u64::from(active.ticks_to_beat - 1));
        active.ticks_to_beat -= wait as u8;
        if wait == ticks {
            return (wait, None);
        }

        // The first remaining tick transfers beat `next`. Beat i lands
        // at ceil(i * 9/5) from the row's first beat, so through tick t
        // the last beat that lands is floor(t * 5/9). Stay in this row.
        const PERIOD: u32 = BEAT_TICKS as u32 * SHORT_INTERVAL_EVERY - 1;
        let length = self.current.length & LENGTH_MASK;
        let next = (active.row_length - length) / BEAT_BYTES;
        let t = Self::since_first(next) + (ticks - wait - 1) as u32;
        let end = t * SHORT_INTERVAL_EVERY / PERIOD + 1;
        let bytes = (end - next) * BEAT_BYTES;
        debug_assert!(bytes <= length);

        // Keep bank wraps, IMEM, unmapped bytes and time-dependent RI
        // reads on the per-beat path. No other service can change a
        // stable decode during this poll.
        if usize::from(self.current.sp) + bytes as usize > BANK_BYTES
            || self.current.dram as usize + bytes as usize > dram.len()
            || !layout().is_identity(dram.len())
        {
            return (wait, None);
        }
        active.ticks_to_beat = (Self::since_first(end) - t) as u8;
        let linear = crate::ri::RdramMap::Linear(dram.len());
        let written = self.transfer(memory, dram, hidden, linear, bytes);
        (ticks, written.map(|start| start..start + bytes as usize))
    }

    /// Return the backing offset only for an actual eight-byte write to RDRAM.
    #[inline]
    pub(crate) fn advance(
        &mut self,
        now: u64,
        memory: &mut SpLocalMemory,
        dram: &mut [u8],
        hidden: Option<&mut crate::hidden_rdram::HiddenRdram>,
        layout: impl FnOnce() -> crate::ri::RdramMap,
    ) -> Option<usize> {
        let active = self.active.as_mut()?;
        active.ticks_to_beat -= 1;
        if active.ticks_to_beat != 0 {
            return None;
        }
        // Only a beat uses the current RI decode. Keep the countdown
        // and the transfer on the same clock.
        let inbound = active.direction == Direction::ToSp && self.current.sp & 0x1000 == 0;
        let row_end = self.current.length & LENGTH_MASK == 0;
        let last = row_end && self.current.length & COUNT_MASK == 0;
        let written = self.transfer_beat(memory, dram, hidden, layout());
        if inbound && last {
            self.dmem_beat = Some(now);
        }
        written
    }

    /// Copy everything the active and queued transfers still owe. Memory and
    /// registers end as after the last beat. `written` gets each range of
    /// RDRAM that a transfer wrote.
    pub(crate) fn finish(
        &mut self,
        memory: &mut SpLocalMemory,
        dram: &mut [u8],
        mut hidden: Option<&mut crate::hidden_rdram::HiddenRdram>,
        layout: crate::ri::RdramMap,
        mut written: impl FnMut(&[u8], std::ops::Range<usize>),
    ) {
        while self.active.is_some() {
            let (start, bytes) = self.finish_run(memory, dram, hidden.as_deref_mut(), layout);
            if let Some(start) = start {
                written(dram, start..start + bytes as usize);
            }
        }
        self.dmem_beat = None;
    }

    /// Copy as much of the active transfer as one copy can.
    fn finish_run(
        &mut self,
        memory: &mut SpLocalMemory,
        dram: &mut [u8],
        hidden: Option<&mut crate::hidden_rdram::HiddenRdram>,
        layout: crate::ri::RdramMap,
    ) -> (Option<usize>, u32) {
        // The run stops before the row's last beat, which moves on to
        // the next row. It crosses no bank or RDRAM end.
        let before_last = self.current.length & LENGTH_MASK;
        let bank = (BANK_BYTES - usize::from(self.current.sp & 0x0ff8)) as u32;
        let room = dram.len().saturating_sub(self.current.dram as usize) as u32;
        let run = before_last.min(bank).min(room) & !(BEAT_BYTES - 1);
        let bytes = if run > BEAT_BYTES && layout.is_identity(dram.len()) {
            run
        } else {
            BEAT_BYTES
        };
        (self.transfer(memory, dram, hidden, layout, bytes), bytes)
    }

    /// [`Self::finish`] over identity-decoded RDRAM, but stop once a transfer
    /// has put its last row into DMEM.
    #[cfg(feature = "graphics-tasks")]
    pub(crate) fn finish_to_landing(
        &mut self,
        memory: &mut SpLocalMemory,
        dram: &mut [u8],
    ) -> Option<Landing> {
        while self.active.is_some() {
            let landing = self.landing();
            self.finish_run(memory, dram, None, crate::ri::RdramMap::Linear(dram.len()));
            if landing.is_some() {
                return landing;
            }
        }
        self.dmem_beat = None;
        None
    }

    /// What the next beat completes: a transfer into DMEM whose last row ends
    /// before the end of the bank. The last beat always goes alone.
    #[cfg(feature = "graphics-tasks")]
    fn landing(&self) -> Option<Landing> {
        let active = self.active?;
        let bytes = active.row_length as usize + BEAT_BYTES as usize;
        let end = usize::from(self.current.sp) + BEAT_BYTES as usize;
        (active.direction == Direction::ToSp
            && self.current.length & (LENGTH_MASK | COUNT_MASK) == 0
            && (bytes..BANK_BYTES).contains(&end))
        .then(|| Landing {
            dmem: end - bytes,
            bytes,
            address: (self.current.dram + BEAT_BYTES).wrapping_sub(bytes as u32)
                & RDRAM_ADDRESS_MASK,
        })
    }

    fn transfer_beat(
        &mut self,
        memory: &mut SpLocalMemory,
        dram: &mut [u8],
        hidden: Option<&mut crate::hidden_rdram::HiddenRdram>,
        layout: crate::ri::RdramMap,
    ) -> Option<usize> {
        let active = self.active.as_mut().expect("beat after countdown");
        let beat = (active.row_length - (self.current.length & LENGTH_MASK)) / BEAT_BYTES;
        active.ticks_to_beat = Self::beat_interval(beat);
        self.transfer(memory, dram, hidden, layout, BEAT_BYTES)
    }

    /// A single beat or a contiguous run strictly before the row's
    /// last beat. The caller has set the next in-row deadline.
    // Specialize the two callers: fixed eight-byte beats on ordinary
    // ticks and a linear RDRAM mapping for covered polls.
    #[inline(always)]
    fn transfer(
        &mut self,
        memory: &mut SpLocalMemory,
        dram: &mut [u8],
        hidden: Option<&mut crate::hidden_rdram::HiddenRdram>,
        layout: crate::ri::RdramMap,
        bytes: u32,
    ) -> Option<usize> {
        #[cfg(feature = "graphics-tasks")]
        let landing = self.landing();
        let active = self.active.as_mut().expect("beat after countdown");
        active.holds_dmem = active.direction == Direction::ToSp && self.current.sp & 0x1000 == 0;
        let row_length = active.row_length;
        let sp = memory.dma_bytes(self.current.sp, bytes as usize);
        let range = layout.range(crate::PhysicalAddress(self.current.dram), bytes as usize);
        let mut written = None;
        match (active.direction, range) {
            (Direction::ToSp, Some(range)) => layout.copy_read(dram, range, sp),
            (Direction::ToSp, None) => sp.fill(0),
            (Direction::ToRdram, Some(range)) => {
                written = Some(range.start);
                dram[range.clone()].copy_from_slice(sp);
                crate::hidden_rdram::transfer(hidden, dram, range);
            }
            (Direction::ToRdram, None) => {}
        }
        if let Some(mut camera) = memory.camera.take() {
            let start = usize::from(self.current.sp);
            camera.dma(
                active.direction == Direction::ToSp,
                self.current.sp,
                self.current.dram,
                &memory.bytes()[start..start + bytes as usize],
            );
            memory.camera = Some(camera);
        }
        self.current.sp = (self.current.sp & 0x1000) | ((self.current.sp + bytes as u16) & 0x0ff8);
        self.current.dram = (self.current.dram + bytes) & RDRAM_ADDRESS_MASK;
        if self.current.length & LENGTH_MASK != 0 {
            self.current.length -= bytes;
        } else if self.current.length & COUNT_MASK != 0 {
            let skip = (self.current.length & SKIP_MASK) >> 20;
            self.current.dram = (self.current.dram + skip) & RDRAM_ADDRESS_MASK;
            self.current.length = (self.current.length - 0x1000) | active.row_length;
            active.ticks_to_beat = Self::next_row_ticks(row_length);
        } else {
            if self.wider_view {
                self.widen_view(memory);
            }
            #[cfg(feature = "graphics-tasks")]
            if let Some(landing) = landing {
                memory.tasks.landed(memory, landing);
            }
            self.current.length |= LENGTH_MASK;
            self.active = None;
            if let Some(request) = self.queued.take() {
                self.start(request, Self::next_row_ticks(row_length));
            }
        }
        written
    }

    /// The last beat has landed. If its row is one matrix in DMEM, widen the
    /// view. Some microcodes load eight bytes more than the matrix. Earlier
    /// rows and a row that ends with DMEM are not looked at.
    #[cold]
    fn widen_view(&self, memory: &mut SpLocalMemory) {
        let active = self.active.expect("the last beat's transfer");
        let bytes = active.row_length as usize + BEAT_BYTES as usize;
        let end = usize::from(self.current.sp);
        if active.direction == Direction::ToSp
            && (MATRIX_BYTES..=MATRIX_BYTES + BEAT_BYTES as usize).contains(&bytes)
            && (bytes..BANK_BYTES).contains(&end)
        {
            let block = memory.dma_bytes((end - bytes) as u16, MATRIX_BYTES);
            if crate::wider_view::widen(block.try_into().expect("one matrix"))
                && let Some(camera) = &mut memory.camera
            {
                camera.projection(end - bytes);
            }
        }
    }

    pub(crate) fn hash_state(&self, hash: &mut Sha256) {
        let idle = Self {
            wider_view: self.wider_view,
            ..Self::default()
        };
        if *self == idle {
            return;
        }
        hash.update(b"SPDM\0");
        hash.update(self.programmed_sp.to_be_bytes());
        hash.update(self.programmed_dram.to_be_bytes());
        self.current.hash_state(hash);
        hash.update([u8::from(self.active.is_some())]);
        if let Some(active) = self.active {
            hash.update([
                u8::from(active.direction == Direction::ToRdram),
                active.ticks_to_beat,
            ]);
            hash.update(active.row_length.to_be_bytes());
            if active.holds_dmem {
                hash.update(b"DMEM\0");
            }
        }
        if let Some(beat) = self.dmem_beat {
            hash.update(b"DMRT\0");
            hash.update(beat.to_be_bytes());
        }
        hash.update([u8::from(self.queued.is_some())]);
        if let Some(request) = self.queued {
            hash.update([u8::from(request.direction == Direction::ToRdram)]);
            request.registers.hash_state(hash);
        }
    }
}

impl Registers {
    /// From the current address through the remaining rows, each at most
    /// `row_length` plus one beat long, followed by its skip.
    fn span(self, direction: Direction, row_length: u32) -> DmaSpan {
        let rows = u64::from((self.length & COUNT_MASK) >> 12) + 1;
        let skip = u64::from((self.length & SKIP_MASK) >> 20);
        let access = match direction {
            Direction::ToSp => Access::Read,
            Direction::ToRdram => Access::Write,
        };
        let row = u64::from(row_length) + u64::from(BEAT_BYTES);
        (self.dram, rows * (row + skip), access)
    }

    fn hash_state(self, hash: &mut Sha256) {
        hash.update(self.sp.to_be_bytes());
        hash.update(self.dram.to_be_bytes());
        hash.update(self.length.to_be_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beats_come_five_per_nine_ticks_and_rows_keep_their_cadence() {
        let landed: Vec<u32> = (0..=10).map(SpDma::since_first).collect();
        assert_eq!(landed, [0, 2, 4, 6, 8, 9, 11, 13, 15, 17, 18]);
        // 63 intervals of a 512-byte row and 255 of a 2 KiB row.
        assert_eq!(SpDma::since_first(63), 114);
        assert_eq!(SpDma::since_first(255), 459);
        for beats in 1..=10 {
            let row_length = (beats - 1) * BEAT_BYTES;
            let next = SpDma::since_first(beats - 1) + u32::from(SpDma::next_row_ticks(row_length));
            assert_eq!(next, 19, "{beats} beats");
        }
        assert_eq!(SpDma::next_row_ticks(63 * BEAT_BYTES), 2);
    }

    /// Two transfers with rows and skips, the first over the end of DMEM.
    #[test]
    fn finishing_at_once_copies_what_the_beats_would() {
        let layout = crate::ri::RdramMap::Linear(0x4000);
        for length in [0x08, 0x0c] {
            for beats in [0, 1, 20, 100] {
                let mut dma = SpDma::default();
                let mut memory = SpLocalMemory::default();
                let mut dram: Vec<u8> = (0..0x4000).map(|at| (at % 251) as u8).collect();
                let bank: [u8; 0x1000] = std::array::from_fn(|at| (at % 241) as u8);
                memory.dma_bytes(0, 0x1000).copy_from_slice(&bank);
                for (sp, address) in [(0x0f80, 0x100), (0x0100, 0x2008)] {
                    assert!(dma.write(0x00, sp));
                    assert!(dma.write(0x04, address));
                    // Four rows of 200 bytes, 48 bytes apart.
                    assert!(dma.write(length, 48 << 20 | 3 << 12 | 199));
                }
                let mut stepped = Vec::new();
                for now in 0..beats {
                    stepped.extend(dma.advance(now, &mut memory, &mut dram, None, || layout));
                }
                let mut at_once = stepped.clone();
                let (mut other, mut other_memory) = (dma, memory.clone());
                let mut other_dram = dram.clone();
                let mut now = beats;
                while dma.active() {
                    stepped.extend(dma.advance(now, &mut memory, &mut dram, None, || layout));
                    now += 1;
                }
                other.finish(
                    &mut other_memory,
                    &mut other_dram,
                    None,
                    layout,
                    |_, range| at_once.extend(range.step_by(8)),
                );
                assert!(!other.active());
                assert!(other_dram == dram);
                assert_eq!(at_once, stepped);
                let bank = memory.dma_bytes(0, 0x1000).to_vec();
                assert!(bank == *other_memory.dma_bytes(0, 0x1000));
                for register in [0x00, 0x04, 0x08, 0x0c] {
                    assert_eq!(other.read(register), dma.read(register));
                }
            }
        }
    }

    /// A matrix is widened when the last beat of its load lands, whether the
    /// beats land one by one or at once, and only on its way into DMEM.
    #[test]
    fn a_wider_view_changes_only_a_matrix_loaded_into_dmem() {
        use crate::wider_view::tests::{encode, projection};
        let layout = crate::ri::RdramMap::Linear(0x1000);
        let matrix = encode(&projection());
        let mut widened = matrix;
        crate::wider_view::widen(&mut widened);
        assert_ne!(widened, matrix);
        for (wider, sp, bytes, inbound, expected) in [
            (true, 0x0100, 64, true, widened),
            (true, 0x0100, 72, true, widened),
            (false, 0x0100, 64, true, matrix),
            (true, 0x0100, 56, true, matrix),
            (true, 0x0100, 80, true, matrix),
            (true, 0x1100, 64, true, matrix),
            (true, 0x0fc0, 64, true, matrix),
            (true, 0x0fb8, 72, true, matrix),
            (true, 0x0100, 64, false, matrix),
        ] {
            for at_once in [false, true] {
                let mut dma = SpDma {
                    wider_view: wider,
                    ..SpDma::default()
                };
                let mut memory = SpLocalMemory::default();
                let mut dram = vec![0; 0x1000];
                dram[0x200..0x240].copy_from_slice(&matrix);
                memory.dma_bytes(0x0100, 64).copy_from_slice(&matrix);
                assert!(dma.write(0x00, sp));
                assert!(dma.write(0x04, 0x200));
                let length = if inbound { 0x08 } else { 0x0c };
                assert!(dma.write(length, bytes - 1));
                if at_once {
                    dma.finish(&mut memory, &mut dram, None, layout, |_, _| ());
                }
                for now in 0.. {
                    if !dma.active() {
                        break;
                    }
                    if dma.current.length & LENGTH_MASK == 0 && inbound {
                        // All but the last beat have landed.
                        let landed = bytes as usize - 8;
                        let loaded = memory.dma_bytes(sp as u16, landed).to_vec();
                        assert_eq!(loaded[..landed.min(64)], matrix[..landed.min(64)]);
                    }
                    dma.advance(now, &mut memory, &mut dram, None, || layout);
                }
                let shown = bytes.min(64) as usize;
                let loaded = memory.dma_bytes(sp as u16, 64).to_vec();
                assert_eq!(
                    loaded[..shown],
                    expected[..shown],
                    "{wider} {sp:#x} {bytes}"
                );
                assert_eq!(dram[0x200..0x240], matrix);
            }
        }
    }

    #[test]
    fn the_turnaround_stays_exact_at_the_end_of_guest_time() {
        // Complete one eight-byte beat on the last ticks of guest time.
        let mut dma = SpDma::default();
        let mut memory = SpLocalMemory::default();
        let mut dram = [0x5a; 16];
        assert!(dma.write(0x00, 0x800));
        assert!(dma.write(0x04, 0x8));
        assert!(dma.write(0x08, 7));
        let mut now = u64::MAX - u64::from(START_TICKS) - 10;
        while dma.active() {
            now += 1;
            let layout = || crate::ri::RdramMap::Linear(16);
            assert_eq!(dma.advance(now, &mut memory, &mut dram, None, layout), None);
        }
        assert_eq!(now, u64::MAX - 10);
        assert_eq!(dma.status(), 0);
        assert_eq!(dma.dmem_turnaround(now), 30);
        assert_eq!(dma.dmem_turnaround(now + 1), 29);
        assert_eq!(dma.dmem_turnaround(u64::MAX), 20);
        let bytes = postcard::to_allocvec(&dma).unwrap();
        let restored: SpDma = postcard::from_bytes(&bytes).unwrap();
        assert!(restored == dma);
        assert_eq!(restored.dmem_turnaround(now + 1), 29);
    }
}
