// SPDX-License-Identifier: GPL-3.0-or-later

use std::ops::Range;

use crate::{PhysicalAddress, dp::DmaSpan, ri::RdramMap};

use super::{CPU_HZ, NTSC_VIDEO_HZ, cpu_ticks, cpu_ticks_at};

const MAX_DMA_BYTES: usize = 0x3fff8;
const CARRY_PAGE_BYTES: usize = 0x2000;

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AudioBatch {
    /// Divide `clock_hz` by `clocks_per_sample` for the actual guest rate.
    pub clock_hz: u32,
    pub clocks_per_sample: u16,
    pub samples: Vec<[i16; 2]>,
    /// Delivery lost samples: the capture reached its 65,534-frame bound, or
    /// (M1 direct-load profile only) the rate changed. A cartridge capture
    /// starts a new batch at a rate change instead.
    pub incomplete: bool,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Transfer {
    next_address: usize,
    end: usize,
    start_tick: u64,
    samples_read: u32,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct CartridgeFifo {
    clock_hz: u32,
    queued: Option<Range<usize>>,
    samples_before_active: u64,
    interrupt: bool,
    delayed_carry: bool,
    paused: bool,
    /// The sample deadline that was in progress when `AI_DACRATE` changed
    /// during playback. Later deadlines follow it at the new rate. `None`
    /// counts every deadline from the start at the current rate.
    phase: Option<KeptPhase>,
    /// The serial half period in video clocks (`AI_BITRATE + 1`) from the
    /// last accepted write, or `None` before any write. The DAC framing is
    /// checked against it whenever a buffer is queued or playing.
    half_period: Option<u8>,
}

/// Whether one 66-half-period serial frame fits a DAC sample period of
/// `dac_rate + 1` clocks. The existing setting 15 is accepted at any rate.
/// Setting 0 stops the bit clock, so no frame fits it.
fn serial_frame_fits(half_period: u8, dac_rate: u16) -> bool {
    half_period == 16 || half_period > 1 && 66 * u32::from(half_period) <= u32::from(dac_rate) + 1
}

/// A deadline kept across a rate change: frame `frame` of the active chain
/// (counted as in [`Ai::next_sample_ticks`]) falls `ticks` after the active
/// transfer's start tick, which promoted buffers inherit from the chain's
/// first buffer.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
struct KeptPhase {
    frame: u64,
    ticks: u64,
}

/// The last computed sample deadline, keyed by every input it depends on.
/// It is derived state, so it is neither encoded nor compared.
#[derive(Clone, Copy)]
struct SampleDeadline {
    frame: u128,
    clocks_per_sample: u16,
    clock_hz: u32,
    phase: Option<KeptPhase>,
    ticks: u128,
}

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct Ai {
    dram: u32,
    enabled: bool,
    dac_rate: u16,
    transfer: Option<Transfer>,
    /// Captured PCM, oldest first: one batch per contiguous rate. The M1
    /// direct-load profile keeps at most one (its snapshot holds one), so a
    /// rate change there marks that batch incomplete instead.
    output: Vec<AudioBatch>,
    cartridge: Option<CartridgeFifo>,
    #[serde(skip)]
    deadline: Option<SampleDeadline>,
}

impl Ai {
    pub(crate) fn cartridge_clock(&self) -> Option<u32> {
        self.cartridge.as_ref().map(|fifo| fifo.clock_hz)
    }

    pub(crate) fn cartridge(tv: crate::Television) -> Self {
        Self {
            cartridge: Some(CartridgeFifo {
                clock_hz: tv.clock_hz(),
                queued: None,
                samples_before_active: 0,
                interrupt: false,
                delayed_carry: false,
                paused: false,
                phase: None,
                half_period: None,
            }),
            ..Self::default()
        }
    }

    pub(crate) fn register(address: PhysicalAddress) -> Option<u32> {
        (address.0 & 0xfff0_0000 == 0x0450_0000).then_some(address.0 & 0x1f)
    }

    /// RDRAM the active and queued buffers have yet to read.
    pub(crate) fn rdram_spans(&self) -> [Option<DmaSpan>; 2] {
        let read = |range: Range<usize>| {
            (
                range.start as u32,
                range.len() as u64,
                crate::rdp_footprint::Access::Read,
            )
        };
        [
            self.transfer
                .as_ref()
                .map(|transfer| read(transfer.next_address..transfer.end)),
            self.cartridge
                .as_ref()
                .and_then(|fifo| fifo.queued.clone())
                .map(read),
        ]
    }

    /// RDRAM a write of `value` to `register` would queue for reading,
    /// including a carried start one page later.
    pub(crate) fn requested_span(&self, register: u32, value: u32) -> Option<DmaSpan> {
        (register == 4).then(|| {
            let bytes = (value as usize & MAX_DMA_BYTES) + CARRY_PAGE_BYTES;
            (self.dram, bytes as u64, crate::rdp_footprint::Access::Read)
        })
    }

    pub(crate) fn interrupt_pending(&self) -> bool {
        self.cartridge.as_ref().is_some_and(|fifo| fifo.interrupt)
    }

    pub(crate) fn read(&self, register: u32) -> Option<u32> {
        match register {
            0 | 4 | 8 | 0x10 | 0x14 => Some(
                self.transfer
                    .as_ref()
                    .map_or(0, |dma| (dma.end - dma.next_address).div_ceil(8) as u32 * 8),
            ),
            0x0c => {
                // Cartridge AI_STATUS reads one at bits 24 and 20.
                let fixed = if self.cartridge.is_some() {
                    0x0110_0000
                } else {
                    0
                };
                Some(
                    fixed
                        | (u32::from(self.transfer.is_some()) << 30)
                        | (u32::from(self.enabled) << 25)
                        | if self.full() { 0x8000_0001 } else { 0 },
                )
            }
            _ => None,
        }
    }

    pub(crate) fn write(&mut self, register: u32, value: u32, tick: u64, layout: RdramMap) -> bool {
        match register {
            0 | 4 if self.full() => (),
            0 => self.dram = value & 0x00ff_fff8,
            4 => {
                if self.transfer.is_none() && !self.serial_setting_fits(self.dac_rate) {
                    return false;
                }
                return self.queue_transfer((value as usize) & MAX_DMA_BYTES, tick, layout);
            }
            8 => return self.set_enabled(value & 1 != 0, tick),
            0x0c => {
                if let Some(fifo) = &mut self.cartridge {
                    fifo.interrupt = false;
                }
            }
            0x10 => {
                let rate = (value & 0x3fff) as u16;
                if self.transfer.is_some() {
                    if self.cartridge.is_none() || !self.serial_setting_fits(rate) {
                        return false;
                    }
                    if rate != self.dac_rate && !self.try_keep_phase_for_rate_change() {
                        return false;
                    }
                }
                self.dac_rate = rate;
            }
            0x14 => {
                if let Some(fifo) = &mut self.cartridge {
                    // AI_BITRATE sets the serial half period, not the PCM
                    // width. A queued or playing buffer needs the frame to
                    // fit the current DAC rate. Otherwise the AI_LEN that
                    // fills an empty FIFO checks it.
                    let half_period = (value & 0x0f) as u8 + 1;
                    if self.transfer.is_some() && !serial_frame_fits(half_period, self.dac_rate) {
                        return false;
                    }
                    fifo.half_period = Some(half_period);
                } else if value != 15 {
                    return false;
                }
            }
            _ => return false,
        }
        true
    }

    /// Whether the last cartridge serial setting, if any, fits `dac_rate`.
    fn serial_setting_fits(&self, dac_rate: u16) -> bool {
        self.cartridge
            .as_ref()
            .and_then(|fifo| fifo.half_period)
            .is_none_or(|half_period| serial_frame_fits(half_period, dac_rate))
    }

    /// Whether a cartridge buffer takes a new rate now; if so, this keeps
    /// its phase, so call it only for a rate that differs. A zero-length
    /// entry already has a deadline, and a paused buffer's phase is still
    /// running. An unstarted buffer takes its phase from the initial enable.
    /// During playback the deadline in progress stays where the old rate put
    /// it, and the new period applies after it, as in the pinned ares
    /// comparator's already scheduled event (#377).
    fn try_keep_phase_for_rate_change(&mut self) -> bool {
        let (Some(dma), Some(fifo)) = (&self.transfer, &self.cartridge) else {
            return false;
        };
        if fifo.paused || dma.next_address == dma.end {
            return false;
        }
        if !self.enabled {
            return true;
        }
        let frame = fifo.samples_before_active + u64::from(dma.samples_read) + 1;
        let ticks = self.next_sample_ticks();
        // A deadline beyond u64 ticks cannot arise from 14-bit rates and
        // 32-bit sample counts; refusing keeps the state unchanged if it did.
        let Ok(ticks) = u64::try_from(ticks) else {
            return false;
        };
        let fifo = self.cartridge.as_mut().expect("cartridge AI");
        fifo.phase = Some(KeptPhase { frame, ticks });
        true
    }

    pub(crate) fn full(&self) -> bool {
        self.cartridge
            .as_ref()
            .is_some_and(|fifo| fifo.queued.is_some())
    }

    fn set_enabled(&mut self, enabled: bool, tick: u64) -> bool {
        if let Some(dma) = self
            .transfer
            .as_mut()
            .filter(|dma| dma.next_address < dma.end)
        {
            let Some(fifo) = &mut self.cartridge else {
                return false;
            };
            match (self.enabled, enabled) {
                (true, false) => fifo.paused = true,
                (false, true) if fifo.paused => {
                    // The DAC clock runs with DMA gated. Skip elapsed
                    // sampling deadlines without consuming DMA bytes.
                    let ticks = u128::from(tick - dma.start_tick);
                    let clocks_per_sample = u128::from(self.dac_rate + 1);
                    let frames_in = |ticks: u128| {
                        (ticks * u128::from(fifo.clock_hz) / (clocks_per_sample * CPU_HZ)) as u64
                    };
                    let elapsed_frames = match fifo.phase {
                        None => frames_in(ticks),
                        Some(kept) if ticks < u128::from(kept.ticks) => kept.frame - 1,
                        Some(kept) => kept.frame + frames_in(ticks - u128::from(kept.ticks)),
                    };
                    fifo.samples_before_active = elapsed_frames - u64::from(dma.samples_read);
                    fifo.paused = false;
                }
                (false, true) => {
                    // A buffer submitted while gated has yet to start.
                    dma.start_tick = tick + 1;
                }
                _ => {}
            }
        }
        self.enabled = enabled;
        true
    }

    fn queue_transfer(&mut self, bytes: usize, tick: u64, layout: RdramMap) -> bool {
        if bytes == 0 && self.cartridge.is_none() {
            return true;
        }
        if self.cartridge.is_none() && (!self.enabled || self.transfer.is_some()) {
            return false;
        }
        let carry = self.cartridge.as_ref().is_some_and(|fifo| {
            self.transfer
                .as_ref()
                .filter(|active| active.next_address < active.end)
                .map_or(fifo.delayed_carry, |active| {
                    active.end.is_multiple_of(CARRY_PAGE_BYTES)
                })
        });
        let start = (self.dram as usize + usize::from(carry) * CARRY_PAGE_BYTES) & 0x00ff_ffff;
        let end = start + bytes;
        if bytes != 0 && !layout.covers(start as u32, end as u32) {
            return false;
        }
        if let Some(fifo) = &mut self.cartridge {
            if self.transfer.is_some() {
                fifo.queued = Some(start..end);
                return true;
            }
            if bytes != 0 {
                fifo.delayed_carry = false;
            }
            fifo.interrupt = true;
        }
        self.transfer = Some(Transfer {
            next_address: start,
            end,
            start_tick: tick + 1,
            samples_read: 0,
        });
        true
    }

    /// Whether `advance` at `tick` would take a sample or finish a buffer.
    /// Skipping it otherwise is exact.
    pub(crate) fn due(&mut self, tick: u64) -> bool {
        let Some(dma) = &self.transfer else {
            return false;
        };
        if !self.enabled && dma.next_address != dma.end {
            return false;
        }
        let start_tick = dma.start_tick;
        u128::from(tick - start_tick) >= self.next_sample_ticks()
    }

    /// The earliest tick at which [`Self::due`] becomes true while no
    /// register access intervenes, if any.
    pub(crate) fn next_due(&mut self) -> Option<u64> {
        let dma = self.transfer.as_ref()?;
        if !self.enabled && dma.next_address != dma.end {
            return None;
        }
        let start_tick = dma.start_tick;
        let ticks = u64::try_from(self.next_sample_ticks()).unwrap_or(u64::MAX);
        Some(start_tick.saturating_add(ticks))
    }

    /// The tick at which the current buffer ends, if that is the next edge
    /// besides samples that a slice of guest time could reach. A slice is
    /// shorter than eight samples at every rate that games use.
    pub(crate) fn buffer_end(&mut self) -> Option<u64> {
        let dma = self.transfer.as_ref()?;
        let left = (dma.end - dma.next_address) / 4;
        if !self.enabled && left != 0 {
            return None;
        }
        let next = self.next_due()?;
        if left <= 1 {
            return Some(next);
        }
        let clocks = u128::from(self.dac_rate + 1) * (left as u128 - 1);
        let clock_hz = self
            .cartridge
            .as_ref()
            .map_or(NTSC_VIDEO_HZ as u32, |fifo| fifo.clock_hz);
        // The last deadline rounds on its own, so allow for one tick less.
        let ticks = cpu_ticks_at(clocks, u128::from(clock_hz));
        Some(next.saturating_add(u64::try_from(ticks).unwrap_or(u64::MAX) - 1))
    }

    /// Ticks from the transfer's start to its next sampling deadline.
    fn next_sample_ticks(&mut self) -> u128 {
        let dma = self.transfer.as_ref().expect("an AI transfer");
        let clocks_per_sample = self.dac_rate + 1;
        let (clock_hz, prior_frames, phase) = self
            .cartridge
            .as_ref()
            .map_or((NTSC_VIDEO_HZ as u32, 0, None), |fifo| {
                (fifo.clock_hz, fifo.samples_before_active, fifo.phase)
            });
        let frame = u128::from(prior_frames) + u128::from(dma.samples_read) + 1;
        if let Some(deadline) = self.deadline
            && deadline.frame == frame
            && deadline.clocks_per_sample == clocks_per_sample
            && deadline.clock_hz == clock_hz
            && deadline.phase == phase
        {
            return deadline.ticks;
        }
        let ticks = match phase {
            None => cpu_ticks_at(frame * u128::from(clocks_per_sample), u128::from(clock_hz)),
            Some(kept) => {
                u128::from(kept.ticks)
                    + cpu_ticks_at(
                        (frame - u128::from(kept.frame)) * u128::from(clocks_per_sample),
                        u128::from(clock_hz),
                    )
            }
        };
        self.deadline = Some(SampleDeadline {
            frame,
            clocks_per_sample,
            clock_hz,
            phase,
            ticks,
        });
        ticks
    }

    /// Return whether either channel was nonzero if a stereo frame was sampled.
    pub(crate) fn advance(&mut self, tick: u64, ram: &[u8], layout: RdramMap) -> Option<bool> {
        if !self.due(tick) {
            return None;
        }
        let clocks_per_sample = self.dac_rate + 1;
        let clock_hz = self
            .cartridge
            .as_ref()
            .map_or(NTSC_VIDEO_HZ as u32, |fifo| fifo.clock_hz);
        let dma = self.transfer.as_mut()?;
        let empty = dma.next_address == dma.end;
        let mut nonzero = None;
        if !empty {
            let mut bytes = [0; 4];
            if let Some(range) = layout.range(PhysicalAddress(dma.next_address as u32), bytes.len())
            {
                layout.copy_read(ram, range, &mut bytes);
            }
            nonzero = Some(bytes != [0; 4]);
            let left = i16::from_be_bytes([bytes[0], bytes[1]]);
            let right = i16::from_be_bytes([bytes[2], bytes[3]]);
            let captured: usize = self.output.iter().map(|batch| batch.samples.len()).sum();
            let room = captured < MAX_DMA_BYTES / 4;
            let cartridge = self.cartridge.is_some();
            match self.output.last_mut() {
                Some(batch)
                    if batch.clocks_per_sample == clocks_per_sample
                        && batch.clock_hz == clock_hz =>
                {
                    if !batch.incomplete && room {
                        batch.samples.push([left, right]);
                    } else {
                        batch.incomplete = true;
                    }
                }
                Some(batch) if !cartridge || batch.incomplete || !room => {
                    batch.incomplete = true;
                }
                _ => self.output.push(AudioBatch {
                    clock_hz,
                    clocks_per_sample,
                    samples: vec![[left, right]],
                    incomplete: false,
                }),
            }
            dma.next_address += 4;
            dma.samples_read += 1;
        }
        if dma.next_address == dma.end {
            self.transfer = self.cartridge.as_mut().and_then(|fifo| {
                let carry = if empty {
                    fifo.delayed_carry
                } else {
                    dma.end.is_multiple_of(CARRY_PAGE_BYTES)
                };
                if let Some(buffer) = fifo.queued.take() {
                    fifo.samples_before_active += u64::from(dma.samples_read) + u64::from(empty);
                    fifo.delayed_carry = buffer.is_empty() && carry;
                    fifo.paused = !self.enabled && !buffer.is_empty();
                    fifo.interrupt = true;
                    Some(Transfer {
                        next_address: buffer.start,
                        end: buffer.end,
                        start_tick: dma.start_tick,
                        samples_read: 0,
                    })
                } else {
                    fifo.samples_before_active = 0;
                    fifo.phase = None;
                    fifo.delayed_carry = carry;
                    fifo.paused = false;
                    None
                }
            });
        }
        nonzero
    }

    pub(super) fn output(&self) -> Option<&AudioBatch> {
        self.output.first()
    }

    pub(super) fn take_output(&mut self) -> Option<AudioBatch> {
        (!self.output.is_empty()).then(|| self.output.remove(0))
    }
}

impl Ai {
    pub(super) const MAX_ENCODED: usize = 4 + 1 + 2 + 1 + 4 + 4 + 8 + 4 + 4 + 2 + 1 + MAX_DMA_BYTES;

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
    }

    pub(crate) fn encode_cartridge(&self, output: &mut Vec<u8>) {
        self.encode(output);
        let fifo = self.cartridge.as_ref().expect("cartridge AI");
        output.extend(fifo.clock_hz.to_be_bytes());
        output.extend(fifo.samples_before_active.to_be_bytes());
        output.extend([
            u8::from(fifo.interrupt),
            u8::from(fifo.delayed_carry)
                | (u8::from(fifo.paused) << 1)
                | (u8::from(fifo.phase.is_some()) << 2),
            u8::from(fifo.queued.is_some()),
            fifo.half_period.unwrap_or(0),
        ]);
        if let Some(buffer) = &fifo.queued {
            output.extend((buffer.start as u32).to_be_bytes());
            output.extend((buffer.end as u32).to_be_bytes());
        }
        if let Some(kept) = fifo.phase {
            output.extend(kept.frame.to_be_bytes());
            output.extend(kept.ticks.to_be_bytes());
        }
    }

    pub(super) fn encode_output(&self, output: &mut Vec<u8>) {
        debug_assert!(self.output.len() <= 1, "the M1 profile keeps one batch");
        let Some(batch) = self.output.first() else {
            output.extend(0u32.to_be_bytes());
            return;
        };
        output.extend((batch.samples.len() as u32).to_be_bytes());
        output.extend(batch.clocks_per_sample.to_be_bytes());
        output.push(u8::from(batch.incomplete));
        for [left, right] in &batch.samples {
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
                || end > crate::Machine::BASE_RDRAM_BYTES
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
        if count > MAX_DMA_BYTES / 4 {
            return None;
        }
        let output = if count == 0 {
            Vec::new()
        } else {
            let clocks_per_sample = reader.u16()?;
            if !(1..=0x4000).contains(&clocks_per_sample) {
                return None;
            }
            let incomplete = reader.flag()?;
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
            vec![AudioBatch {
                clock_hz: NTSC_VIDEO_HZ as u32,
                clocks_per_sample,
                samples,
                incomplete,
            }]
        };
        Some(Self {
            dram,
            enabled,
            dac_rate,
            transfer,
            output,
            cartridge: None,
            deadline: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Ai, MAX_DMA_BYTES, RdramMap};

    /// A PAL cartridge keeps the deadline in progress at a rate change, on
    /// the PAL video clock, and the fingerprint records the kept phase.
    #[test]
    fn a_pal_rate_change_keeps_its_deadline_and_is_fingerprinted() {
        let ram = vec![0x22; 0x2000];
        let layout = RdramMap::Linear(ram.len());
        let start = |ai: &mut Ai| {
            assert!(ai.write(0x10, 7, 0, layout));
            assert!(ai.write(0, 0x1000, 0, layout));
            assert!(ai.write(4, 16, 0, layout)); // four frames
            assert!(ai.write(8, 1, 0, layout)); // starts at tick 1
        };
        let mut kept = Ai::cartridge(crate::Television::Pal);
        start(&mut kept);
        let mut plain = Ai::cartridge(crate::Television::Pal);
        start(&mut plain);
        // ceil(n * 8 * 93,750,000 / 49,656,530) = 16, 31 ticks after the start.
        assert!(kept.write(0x10, 3, 5, layout));
        assert!(plain.write(0x10, 7, 5, layout));
        let fingerprint = |ai: &Ai| {
            let mut bytes = Vec::new();
            ai.encode_cartridge(&mut bytes);
            bytes
        };
        let (with, without) = (fingerprint(&kept), fingerprint(&plain));
        assert_eq!(with.len(), without.len() + 16);
        // Frame 1 of the chain, kept 16 ticks after its start.
        let kept_phase: Vec<u8> = [1u64, 16].iter().flat_map(|v| v.to_be_bytes()).collect();
        assert_eq!(with[without.len()..], kept_phase[..]);
        let mut sampled = Vec::new();
        for tick in 6..60 {
            let before = kept.output.iter().map(|b| b.samples.len()).sum::<usize>();
            kept.advance(tick, &ram, layout);
            let after = kept.output.iter().map(|b| b.samples.len()).sum::<usize>();
            if after > before {
                sampled.push(tick);
            }
        }
        // The kept deadline 1 + 16 = 17, then ceil(n * 4 * 93,750,000 /
        // 49,656,530) = 8, 16, 23 ticks after it.
        assert_eq!(sampled, [17, 25, 33, 40]);
    }

    /// The memoized deadline agrees with a fresh derivation, and `due` is
    /// true exactly at the ticks where `advance` changes the encoded state.
    /// The schedule pauses and resumes the first buffer and then the promoted
    /// queued buffer while each plays, changes the rate between transfers and
    /// queues a zero-length entry.
    #[test]
    fn due_matches_state_changes_and_a_fresh_deadline() {
        let ram = vec![0x11; 0x4000];
        let layout = RdramMap::Linear(ram.len());
        let mut ai = Ai::cartridge(crate::Television::Ntsc);
        let encoded = |ai: &Ai| {
            let mut bytes = Vec::new();
            ai.encode_cartridge(&mut bytes);
            (bytes, ai.output.clone())
        };
        // About 19 CPU ticks per sample at 10 clocks per sample.
        assert!(ai.write(0x10, 9, 0, layout));
        assert!(ai.write(0, 0x1000, 0, layout));
        assert!(ai.write(4, 64, 0, layout));
        assert!(ai.write(0, 0x1800, 0, layout));
        assert!(ai.write(4, 256, 0, layout));
        assert!(ai.write(8, 1, 0, layout));
        let mut changes = 0;
        let mut paused = false;
        for tick in 1..8_000 {
            // A store retires at the tick before the one the devices advance to.
            let store = tick - 1;
            match tick {
                // Mid-buffer, then again while the second buffer plays.
                100 | 900 => {
                    assert!(ai.transfer.is_some(), "pause at {tick} hits a buffer");
                    assert!(ai.write(8, 0, store, layout));
                    paused = true;
                }
                400 | 1_200 => {
                    assert!(ai.write(8, 1, store, layout));
                    paused = false;
                }
                3_000 => {
                    assert!(ai.transfer.is_none(), "rate changes between transfers");
                    assert!(ai.write(0x10, 14, store, layout));
                }
                4_000 => {
                    assert!(ai.write(0, 0x2000, store, layout));
                    assert!(ai.write(4, 128, store, layout));
                    assert!(ai.write(4, 0, store, layout));
                }
                _ => {}
            }
            let mut fresh = ai.clone();
            fresh.deadline = None;
            let due = ai.due(tick);
            assert_eq!(due, fresh.due(tick), "memo disagrees at tick {tick}");
            let before = encoded(&ai);
            ai.advance(tick, &ram, layout);
            let changed = encoded(&ai) != before;
            assert_eq!(due, changed, "due disagrees with advance at tick {tick}");
            assert!(
                !(paused && changed),
                "a paused buffer changed at tick {tick}"
            );
            changes += usize::from(changed);
        }
        assert!(ai.transfer.is_none(), "the schedule drains every buffer");
        assert!(changes > 100, "the schedule exercised {changes} changes");
    }

    #[test]
    fn empty_cartridge_entry_completes_with_dma_gated() {
        let layout = RdramMap::Linear(0);
        let mut ai = Ai::cartridge(crate::Television::Ntsc);
        assert!(ai.write(0, 0x0080_0000, 0, layout));
        assert!(ai.write(4, 0, 0, layout));
        assert_eq!(ai.read(0x0c), Some(0x4110_0000));
        assert!(ai.interrupt_pending());
        assert!(ai.write(0x0c, 0, 1, layout));
        ai.advance(2, &[], layout);
        assert_eq!(ai.read(0x0c), Some(0x4110_0000));
        ai.advance(3, &[], layout);
        assert_eq!(ai.read(0x0c), Some(0x0110_0000));
        assert!(!ai.interrupt_pending());
        assert!(ai.output().is_none());
    }

    #[test]
    fn empty_cartridge_entry_does_not_consume_the_delayed_carry() {
        let mut ram = vec![0; 0x5000];
        ram[0x4400..0x4408].copy_from_slice(&[0, 0x12, 0, 0x34, 0, 0x56, 0, 0x78]);
        let layout = RdramMap::Linear(ram.len());
        let mut ai = Ai::cartridge(crate::Television::Ntsc);
        assert!(ai.write(8, 1, 0, layout));
        assert!(ai.write(0, 0x1ff8, 0, layout));
        assert!(ai.write(4, 8, 0, layout));
        assert!(ai.write(4, 0, 0, layout)); // queue an empty entry behind the crossing buffer
        for tick in 1..=5 {
            ai.advance(tick, &ram, layout);
        }
        assert_eq!(ai.output().unwrap().samples, [[0, 0]; 2]);
        assert!(ai.write(0, 0x2400, 5, layout));
        assert!(ai.write(4, 8, 5, layout)); // the next real read carries to $4400
        for tick in 6..=7 {
            ai.advance(tick, &ram, layout);
        }
        assert_eq!(ai.output().unwrap().samples, [[0, 0]; 2]);
        for tick in 8..=11 {
            ai.advance(tick, &ram, layout);
        }
        assert_eq!(
            ai.output().unwrap().samples,
            [[0, 0], [0, 0], [0x12, 0x34], [0x56, 0x78]]
        );
    }

    #[test]
    fn draining_does_not_change_dma_or_register_behavior() {
        let ram = vec![0; MAX_DMA_BYTES];
        let layout = RdramMap::Linear(ram.len());
        let mut retained = Ai::default();
        assert!(retained.write(8, 1, 0, layout));
        assert!(retained.write(4, MAX_DMA_BYTES as u32, 0, layout));
        let mut tick = 1;
        while retained.transfer.is_some() {
            retained.advance(tick, &ram, layout);
            tick += 1;
        }
        let mut drained = retained.clone();
        assert!(!drained.take_output().unwrap().incomplete);

        for ai in [&mut retained, &mut drained] {
            assert!(ai.write(0x10, 1, tick, layout));
            assert!(ai.write(4, 8, tick, layout));
        }
        for next in tick + 1..tick + 12 {
            retained.advance(next, &ram, layout);
            drained.advance(next, &ram, layout);
            assert_eq!(retained.read(0x0c), drained.read(0x0c));
            assert_eq!(retained.read(4), drained.read(4));
        }
        assert!(retained.transfer.is_none());
        assert!(retained.output().unwrap().incomplete);
        let after_drain = drained.output().unwrap();
        assert!(!after_drain.incomplete);
        assert_eq!(after_drain.clocks_per_sample, 2);
        assert_eq!(after_drain.samples, [[0, 0], [0, 0]]);
    }

    /// Run `ai` until its transfer ends, from `tick`; returns the next tick.
    fn play_out(ai: &mut Ai, ram: &[u8], layout: RdramMap, mut tick: u64) -> u64 {
        while ai.transfer.is_some() {
            tick += 1;
            ai.advance(tick, ram, layout);
            assert!(tick < 100_000, "the buffer never finished");
        }
        tick
    }

    #[test]
    fn a_cartridge_rate_change_starts_a_new_batch_without_loss() {
        let mut ram = vec![0; 0x1000];
        ram[0x400..0x410].copy_from_slice(&[0, 1, 0, 2, 0, 3, 0, 4, 0, 5, 0, 6, 0, 7, 0, 8]);
        let layout = RdramMap::Linear(ram.len());
        let mut ai = Ai::cartridge(crate::Television::Ntsc);
        assert!(ai.write(0x10, 0, 0, layout)); // one VI clock per sample
        assert!(ai.write(8, 1, 0, layout));
        assert!(ai.write(0, 0x400, 0, layout));
        assert!(ai.write(4, 8, 0, layout));
        let tick = play_out(&mut ai, &ram, layout, 0);
        // No transfer is active, so the rate change is accepted.
        assert!(ai.write(0x10, 1, tick, layout));
        assert!(ai.write(0, 0x408, tick, layout));
        assert!(ai.write(4, 8, tick, layout));
        play_out(&mut ai, &ram, layout, tick);
        let first = ai.take_output().unwrap();
        assert_eq!((first.clocks_per_sample, first.incomplete), (1, false));
        assert_eq!(first.samples, [[1, 2], [3, 4]]);
        let second = ai.take_output().unwrap();
        assert_eq!((second.clocks_per_sample, second.incomplete), (2, false));
        assert_eq!(second.samples, [[5, 6], [7, 8]]);
        assert!(ai.take_output().is_none());
    }

    #[test]
    fn the_direct_load_capture_keeps_one_batch_at_a_rate_change() {
        let mut ram = vec![0; 0x1000];
        ram[0x400..0x410].copy_from_slice(&[0, 1, 0, 2, 0, 3, 0, 4, 0, 5, 0, 6, 0, 7, 0, 8]);
        let layout = RdramMap::Linear(ram.len());
        let mut ai = Ai::default();
        assert!(ai.write(0x10, 0, 0, layout));
        assert!(ai.write(8, 1, 0, layout));
        assert!(ai.write(0, 0x400, 0, layout));
        assert!(ai.write(4, 8, 0, layout));
        let tick = play_out(&mut ai, &ram, layout, 0);
        assert!(ai.write(0x10, 1, tick, layout));
        assert!(ai.write(0, 0x408, tick, layout));
        assert!(ai.write(4, 8, tick, layout));
        play_out(&mut ai, &ram, layout, tick);
        // Its snapshot holds one batch, so the new rate's frames are dropped.
        let only = ai.take_output().unwrap();
        assert_eq!(only.samples, [[1, 2], [3, 4]]);
        assert!(only.incomplete);
        assert!(ai.take_output().is_none());
    }
}
