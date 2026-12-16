// SPDX-License-Identifier: GPL-3.0-or-later

use crate::sp_memory::SpLocalMemory;
use sha2::{Digest, Sha256};

const SP_ADDRESS_MASK: u16 = 0x1ff8;
const RDRAM_ADDRESS_MASK: u32 = 0x00ff_fff8;
const LENGTH_MASK: u32 = 0x0ff8;
const COUNT_MASK: u32 = 0x000f_f000;
const SKIP_MASK: u32 = 0xff80_0000;
const BEAT_BYTES: u32 = 8;
// The reference advances on CPU retirements. Eight bytes per two retirements
// approximates the documented 3.7 bytes per PClock without modeling contention.
const BEAT_TICKS: u8 = 2;

#[cfg(feature = "rdp-publication-probe")]
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum SpDmaDrawOverlap {
    FirstBeat,
    LaterBeat,
    Disjoint,
    NoBacking,
}

#[cfg(feature = "rdp-publication-probe")]
pub(crate) struct SpDmaProbe {
    pub(crate) to_rdram: bool,
    dram: u32,
    row_bytes: u32,
    rows: u32,
    skip: u32,
}

#[cfg(feature = "rdp-publication-probe")]
pub(crate) struct SpDmaBeat {
    pub(crate) to_rdram: bool,
    pub(crate) backing: Option<std::ops::Range<usize>>,
}

#[cfg(feature = "rdp-publication-probe")]
impl SpDmaProbe {
    /// Projects offered rows against an identity map of installed RDRAM.
    /// No beat is executed, and future device or request boundaries are unknown.
    pub(crate) fn draw_overlap(
        &self,
        ram_bytes: usize,
        targets: &[std::ops::Range<usize>],
    ) -> SpDmaDrawOverlap {
        const ADDRESS_SPACE: u32 = RDRAM_ADDRESS_MASK + BEAT_BYTES;
        let overlaps = |start, end| {
            start < end
                && targets
                    .iter()
                    .any(|target| start < target.end && target.start < end)
        };
        let first = self.dram as usize;
        if first + BEAT_BYTES as usize <= ram_bytes && overlaps(first, first + BEAT_BYTES as usize)
        {
            return SpDmaDrawOverlap::FirstBeat;
        }
        let mut mapped = false;
        let mut dram = self.dram;
        for _ in 0..self.rows {
            let end = dram + self.row_bytes;
            let wrapped = end.saturating_sub(ADDRESS_SPACE) as usize;
            let start = dram as usize;
            let end = (end.min(ADDRESS_SPACE) as usize).min(ram_bytes);
            if overlaps(start, end) || overlaps(0, wrapped.min(ram_bytes)) {
                return SpDmaDrawOverlap::LaterBeat;
            }
            mapped |= start < end || wrapped != 0 && ram_bytes != 0;
            dram = (dram + self.row_bytes + self.skip) & RDRAM_ADDRESS_MASK;
        }
        if mapped {
            SpDmaDrawOverlap::Disjoint
        } else {
            SpDmaDrawOverlap::NoBacking
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    ToSp,
    ToRdram,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Registers {
    sp: u16,
    dram: u32,
    length: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Request {
    registers: Registers,
    direction: Direction,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Active {
    direction: Direction,
    row_length: u32,
    ticks_to_beat: u8,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct SpDma {
    programmed_sp: u16,
    programmed_dram: u32,
    current: Registers,
    queued: Option<Request>,
    active: Option<Active>,
}

impl SpDma {
    #[cfg(feature = "rdp-publication-probe")]
    pub(crate) fn probe_due_beat(&self, layout: crate::ri::RdramMap) -> Option<SpDmaBeat> {
        let active = self.active.filter(|active| active.ticks_to_beat == 1)?;
        Some(SpDmaBeat {
            to_rdram: active.direction == Direction::ToRdram,
            backing: layout.range(
                crate::PhysicalAddress(self.current.dram),
                BEAT_BYTES as usize,
            ),
        })
    }

    #[cfg(feature = "rdp-publication-probe")]
    pub(crate) fn probe_request(&self, offset: u32, value: u32) -> Option<SpDmaProbe> {
        let mut offered = *self;
        if self.active() || !matches!(offset, 0x08 | 0x0c) || !offered.write(offset, value) {
            return None;
        }
        let active = offered.active?;
        let registers = offered.current;
        Some(SpDmaProbe {
            to_rdram: active.direction == Direction::ToRdram,
            dram: registers.dram,
            row_bytes: active.row_length + BEAT_BYTES,
            rows: ((registers.length & COUNT_MASK) >> 12) + 1,
            skip: (registers.length & SKIP_MASK) >> 20,
        })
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
                    self.start(request);
                }
            }
            _ => return false,
        }
        true
    }

    fn start(&mut self, request: Request) {
        self.current = request.registers;
        self.active = Some(Active {
            direction: request.direction,
            row_length: self.current.length & LENGTH_MASK,
            ticks_to_beat: BEAT_TICKS,
        });
    }

    /// Whether a transfer is active. `advance` counts its beat only then.
    pub(crate) fn active(&self) -> bool {
        self.active.is_some()
    }

    pub(crate) fn advance(
        &mut self,
        memory: &mut SpLocalMemory,
        dram: &mut [u8],
        hidden: Option<&mut crate::hidden_rdram::HiddenRdram>,
        layout: crate::ri::RdramMap,
    ) {
        let Some(active) = &mut self.active else {
            return;
        };
        active.ticks_to_beat -= 1;
        if active.ticks_to_beat != 0 {
            return;
        }
        active.ticks_to_beat = BEAT_TICKS;
        let sp = memory.dma_beat(self.current.sp);
        let range = layout.range(
            crate::PhysicalAddress(self.current.dram),
            BEAT_BYTES as usize,
        );
        match (active.direction, range) {
            (Direction::ToSp, Some(range)) => layout.copy_read(dram, range, sp),
            (Direction::ToSp, None) => sp.fill(0),
            (Direction::ToRdram, Some(range)) => {
                dram[range.clone()].copy_from_slice(sp);
                crate::hidden_rdram::transfer(hidden, dram, range);
            }
            (Direction::ToRdram, None) => {}
        }
        self.current.sp = (self.current.sp & 0x1000) | ((self.current.sp + 8) & 0x0ff8);
        self.current.dram = (self.current.dram + BEAT_BYTES) & RDRAM_ADDRESS_MASK;
        if self.current.length & LENGTH_MASK != 0 {
            self.current.length -= BEAT_BYTES;
        } else if self.current.length & COUNT_MASK != 0 {
            let skip = (self.current.length & SKIP_MASK) >> 20;
            self.current.dram = (self.current.dram + skip) & RDRAM_ADDRESS_MASK;
            self.current.length = (self.current.length - 0x1000) | active.row_length;
        } else {
            self.current.length |= LENGTH_MASK;
            self.active = None;
            if let Some(request) = self.queued.take() {
                self.start(request);
            }
        }
    }

    pub(crate) fn hash_state(&self, hash: &mut Sha256) {
        if *self == Self::default() {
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
        }
        hash.update([u8::from(self.queued.is_some())]);
        if let Some(request) = self.queued {
            hash.update([u8::from(request.direction == Direction::ToRdram)]);
            request.registers.hash_state(hash);
        }
    }
}

impl Registers {
    fn hash_state(self, hash: &mut Sha256) {
        hash.update(self.sp.to_be_bytes());
        hash.update(self.dram.to_be_bytes());
        hash.update(self.length.to_be_bytes());
    }
}

#[cfg(all(test, feature = "rdp-publication-probe"))]
mod tests {
    use super::{SpDma, SpDmaDrawOverlap, SpLocalMemory};
    use crate::ri::RdramMap;

    #[test]
    fn offered_dma_overlap_respects_row_skips_and_dram_wrap() {
        const RAM_BYTES: usize = 0x200;
        for (address, length, first_target, expected_overlap, actual_ranges) in [
            (
                0x100,
                (8 << 20) | (1 << 12),
                0x100..0x108,
                SpDmaDrawOverlap::FirstBeat,
                vec![0x100..0x108, 0x110..0x118],
            ),
            (
                0x00ff_fff8,
                8,
                0..8,
                SpDmaDrawOverlap::LaterBeat,
                vec![0..8],
            ),
            (0x00ff_fff8, 0, 0..8, SpDmaDrawOverlap::NoBacking, vec![]),
        ] {
            let mut dma = SpDma::default();
            assert!(dma.write(0x04, address));
            let offered = dma.probe_request(0x0c, length).unwrap();
            assert!(offered.to_rdram);
            assert!(!dma.active());
            assert_eq!(
                offered.draw_overlap(RAM_BYTES, &[first_target]),
                expected_overlap
            );
            if address == 0x100 {
                assert_eq!(
                    offered.draw_overlap(RAM_BYTES, &[0x108..0x110]),
                    SpDmaDrawOverlap::Disjoint
                );
                assert_eq!(
                    offered.draw_overlap(RAM_BYTES, &[0x110..0x118]),
                    SpDmaDrawOverlap::LaterBeat
                );
            }

            let mut ram = [0; RAM_BYTES];
            let mut sp = SpLocalMemory::default();
            sp.write_dmem(0, &[0xa5; 16]);
            assert!(dma.write(0x0c, length));
            for _ in 0..4 {
                dma.advance(&mut sp, &mut ram, None, RdramMap::Linear(RAM_BYTES));
            }
            assert!(!dma.active());
            for (index, &byte) in ram.iter().enumerate() {
                let transferred = actual_ranges.iter().any(|range| range.contains(&index));
                assert_eq!(byte, if transferred { 0xa5 } else { 0 });
            }
        }
    }
}
