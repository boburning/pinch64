// SPDX-License-Identifier: GPL-3.0-or-later

use crate::dp::DmaSpan;
use crate::rdp_footprint::Access;
use crate::sp_memory::SpLocalMemory;
use sha2::{Digest, Sha256};

const SP_ADDRESS_MASK: u16 = 0x1ff8;
const RDRAM_ADDRESS_MASK: u32 = 0x00ff_fff8;
const LENGTH_MASK: u32 = 0x0ff8;
const COUNT_MASK: u32 = 0x000f_f000;
const SKIP_MASK: u32 = 0xff80_0000;
pub(crate) const BEAT_BYTES: u32 = 8;
// Eight bytes per two CPU ticks approximates the documented 3.7 bytes per
// PClock without modeling contention. Cold-cartridge memory stalls count.
const BEAT_TICKS: u8 = 2;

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
}

#[derive(Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct SpDma {
    programmed_sp: u16,
    programmed_dram: u32,
    current: Registers,
    queued: Option<Request>,
    active: Option<Active>,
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
                    self.start(request);
                }
            }
            _ => return false,
        }
        true
    }

    fn start(&mut self, request: Request) {
        {
            use std::sync::atomic::Ordering::Relaxed;
            crate::audiag::DMA_DRAM.store(request.registers.dram, Relaxed);
            crate::audiag::DMA_LEN.store(request.registers.length, Relaxed);
            crate::audiag::DMA_NZ.store(0, Relaxed);
            crate::audiag::DMA_BYTES.store(0, Relaxed);
        }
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
                {
                    use std::sync::atomic::Ordering::Relaxed;
                    let nz = sp.iter().filter(|b| **b != 0).count() as u64;
                    crate::audiag::DMA_NZ.fetch_add(nz, Relaxed);
                    crate::audiag::DMA_BYTES.fetch_add(8, Relaxed);
                    crate::audiag::TASK_WBYTES.fetch_add(8, Relaxed);
                    crate::audiag::TASK_WNZ.fetch_add(nz, Relaxed);
                    crate::audiag::TASK_WLO.fetch_min(self.current.dram, Relaxed);
                    crate::audiag::TASK_WHI.fetch_max(self.current.dram + 8, Relaxed);
                }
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
            if active.direction == Direction::ToRdram {
                use std::sync::atomic::Ordering::Relaxed;
                use crate::audiag::*;
                if TYPE.load(Relaxed) == 2 {
                    eprintln!("AUD spdmaw seq={} dram={:#x} len={:#x} bytes={} nz={}", SEQ.load(Relaxed), DMA_DRAM.load(Relaxed), DMA_LEN.load(Relaxed), DMA_BYTES.load(Relaxed), DMA_NZ.load(Relaxed));
                }
            }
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
