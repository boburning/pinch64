// SPDX-License-Identifier: GPL-3.0-or-later

use super::{NTSC_VIDEO_HZ, cpu_ticks};

const MAX_DMA_BYTES: usize = 0x3fff8;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AudioBatch {
    /// Divide `clock_hz` by `clocks_per_sample` for the actual guest rate.
    pub clock_hz: u32,
    pub clocks_per_sample: u16,
    pub samples: Vec<[i16; 2]>,
}

#[derive(Clone)]
struct Transfer {
    next_address: usize,
    end: usize,
    start_tick: u64,
    samples_read: u32,
}

#[derive(Clone, Default)]
pub(super) struct Ai {
    dram: u32,
    enabled: bool,
    dac_rate: u16,
    transfer: Option<Transfer>,
    output: Option<AudioBatch>,
}

impl Ai {
    pub(super) fn read(&self, register: u32) -> Option<u32> {
        match register {
            0 | 4 | 8 | 0x10 | 0x14 => Some(
                self.transfer
                    .as_ref()
                    .map_or(0, |dma| (dma.end - dma.next_address).div_ceil(8) as u32 * 8),
            ),
            0x0c => {
                Some((u32::from(self.transfer.is_some()) << 30) | (u32::from(self.enabled) << 25))
            }
            _ => None,
        }
    }

    pub(super) fn write(&mut self, register: u32, value: u32, tick: u64, ram_bytes: usize) -> bool {
        match register {
            0 => self.dram = value & 0x00ff_fff8,
            4 => {
                let bytes = (value as usize) & MAX_DMA_BYTES;
                if bytes == 0 {
                    return true;
                }
                let start = self.dram as usize;
                let end = start + bytes;
                let unconsumed_bytes = self
                    .output
                    .as_ref()
                    .map_or(0, |batch| batch.samples.len() * 4);
                if !self.enabled
                    || self.transfer.is_some()
                    || end > ram_bytes
                    || unconsumed_bytes + bytes > MAX_DMA_BYTES
                {
                    return false;
                }
                self.transfer = Some(Transfer {
                    next_address: start,
                    end,
                    start_tick: tick + 1,
                    samples_read: 0,
                });
            }
            8 if self.transfer.is_none() => self.enabled = value & 1 != 0,
            0x0c => (),
            0x10 if self.transfer.is_none() && self.output.is_none() => {
                self.dac_rate = (value & 0x3fff) as u16;
            }
            0x14 if value == 15 => (),
            _ => return false,
        }
        true
    }

    pub(super) fn advance(&mut self, tick: u64, ram: &[u8]) {
        let Some(dma) = self.transfer.as_mut() else {
            return;
        };
        let clocks_per_sample = self.dac_rate + 1;
        let next = cpu_ticks(u128::from(dma.samples_read + 1) * u128::from(clocks_per_sample));
        if u128::from(tick - dma.start_tick) < next {
            return;
        }
        let bytes = &ram[dma.next_address..dma.next_address + 4];
        let left = i16::from_be_bytes([bytes[0], bytes[1]]);
        let right = i16::from_be_bytes([bytes[2], bytes[3]]);
        self.output
            .get_or_insert_with(|| AudioBatch {
                clock_hz: NTSC_VIDEO_HZ as u32,
                clocks_per_sample,
                samples: Vec::new(),
            })
            .samples
            .push([left, right]);
        dma.next_address += 4;
        dma.samples_read += 1;
        if dma.next_address == dma.end {
            self.transfer = None;
        }
    }

    pub(super) fn output(&self) -> Option<&AudioBatch> {
        self.output.as_ref()
    }

    pub(super) fn take_output(&mut self) -> Option<AudioBatch> {
        self.output.take()
    }
}

impl Ai {
    pub(super) const MAX_ENCODED: usize = 4 + 1 + 2 + 1 + 4 + 4 + 8 + 4 + 4 + MAX_DMA_BYTES;

    pub(super) fn encode(&self, output: &mut Vec<u8>) {
        output.extend(self.dram.to_be_bytes());
        output.push(u8::from(self.enabled));
        output.extend(self.dac_rate.to_be_bytes());
        output.push(u8::from(self.transfer.is_some()));
        if let Some(dma) = &self.transfer {
            output.extend((dma.next_address as u32).to_be_bytes());
            output.extend((dma.end as u32).to_be_bytes());
            output.extend(dma.start_tick.to_be_bytes());
            output.extend(dma.samples_read.to_be_bytes());
        }
        let samples = self
            .output
            .as_ref()
            .map_or(&[][..], |batch| batch.samples.as_slice());
        output.extend((samples.len() as u32).to_be_bytes());
        for [left, right] in samples {
            output.extend(left.to_be_bytes());
            output.extend(right.to_be_bytes());
        }
    }

    pub(super) fn decode(reader: &mut super::codec::Reader<'_>, tick: u64) -> Option<Self> {
        let dram = reader.u32()?;
        let enabled = reader.flag()?;
        let dac_rate = reader.u16()?;
        if dram & !0x00ff_fff8 != 0 || dac_rate > 0x3fff {
            return None;
        }
        let transfer = if reader.flag()? {
            let next_address = reader.u32()? as usize;
            let end = reader.u32()? as usize;
            let start_tick = reader.u64()?;
            let samples_read = reader.u32()?;
            let prior_bytes = (samples_read as usize).checked_mul(4)?;
            if !enabled
                || start_tick > tick
                || next_address >= end
                || end > crate::Machine::M1_RAM_BYTES
                || !end.is_multiple_of(8)
                || prior_bytes > next_address
                || !(next_address - prior_bytes).is_multiple_of(8)
                || prior_bytes + (end - next_address) > MAX_DMA_BYTES
            {
                return None;
            }
            let clocks = u128::from(dac_rate + 1);
            let elapsed = u128::from(tick - start_tick);
            if elapsed < cpu_ticks(u128::from(samples_read) * clocks)
                || elapsed >= cpu_ticks(u128::from(samples_read + 1) * clocks)
            {
                return None;
            }
            Some(Transfer {
                next_address,
                end,
                start_tick,
                samples_read,
            })
        } else {
            None
        };
        let count = reader.u32()? as usize;
        let remaining = transfer
            .as_ref()
            .map_or(0, |dma| dma.end - dma.next_address);
        if count > (MAX_DMA_BYTES - remaining) / 4 {
            return None;
        }
        let output = if count == 0 {
            None
        } else {
            let stereo = reader.take(count * 4)?;
            let samples = stereo
                .as_chunks::<4>()
                .0
                .iter()
                .map(|sample| {
                    [
                        i16::from_be_bytes([sample[0], sample[1]]),
                        i16::from_be_bytes([sample[2], sample[3]]),
                    ]
                })
                .collect();
            Some(AudioBatch {
                clock_hz: NTSC_VIDEO_HZ as u32,
                clocks_per_sample: dac_rate + 1,
                samples,
            })
        };
        Some(Self {
            dram,
            enabled,
            dac_rate,
            transfer,
            output,
        })
    }
}
