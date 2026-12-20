// SPDX-License-Identifier: GPL-3.0-or-later

//! Optional IS-Viewer 64 development-cartridge text port.
//!
//! The board exposes 64 KiB of RAM in the PI window `0x13FF0000–0x13FFFFFF`.
//! A PI bus halfword at offset `0x16`, such as the low half of a CPU word
//! store to `0x14`, does not reach the RAM. It emits that many bytes from
//! the buffer at offset `0x20`, stopping at the window end. Guest software such as
//! libdragon and nemu64-test writes the text with word stores and then the
//! byte count with a word store to offset `0x14`. Guest-visible state is
//! the RAM; emitted text is a host stream that snapshot restore leaves as it
//! is.

use crate::{Machine, PhysicalAddress};
use sha2::{Digest, Sha256};
use std::fmt;

pub(crate) const BASE: u32 = 0x13ff_0000;
pub(crate) const WINDOW_BYTES: usize = 0x1_0000;
const SEND_HALF: usize = 0x16;
const BUFFER_START: usize = 0x20;

/// Undrained output kept by the core before later bytes are counted as dropped.
pub(crate) const PENDING_OUTPUT_MAX_BYTES: usize = 1 << 20;

/// Text the guest sent through the IS-Viewer since the last drain.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct IsViewerOutput {
    /// Raw guest bytes, in emission order.
    pub bytes: Vec<u8>,
    /// Bytes discarded because the pending output reached its capacity.
    pub dropped: u64,
}

/// Rejection when attaching the IS-Viewer board.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IsViewerAttachError {
    /// The machine has no cartridge profile.
    NoCartridge,
    /// Guest execution already started; the board is a launch choice.
    NotCold,
    /// The ROM image reaches into the IS-Viewer window.
    OverlapsRom,
}

impl fmt::Display for IsViewerAttachError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::NoCartridge => "the machine has no cartridge",
            Self::NotCold => "guest execution has already started",
            Self::OverlapsRom => "the cartridge ROM overlaps the IS-Viewer window",
        })
    }
}

impl std::error::Error for IsViewerAttachError {}

#[derive(Clone)]
pub(crate) struct IsViewer {
    ram: Box<[u8]>,
    output: IsViewerOutput,
}

impl IsViewer {
    pub(crate) fn new() -> Self {
        Self {
            ram: vec![0; WINDOW_BYTES].into_boxed_slice(),
            output: IsViewerOutput::default(),
        }
    }

    /// Whether a ROM image of `rom_bytes` leaves the window unpopulated.
    pub(crate) fn fits_after_rom(rom_bytes: usize) -> bool {
        rom_bytes <= (BASE - 0x1000_0000) as usize
    }

    pub(crate) fn contains(address: PhysicalAddress) -> bool {
        address.0 >> 16 == BASE >> 16
    }

    fn half_offset(address: u32) -> usize {
        (address & 0xffff) as usize
    }

    /// The PI bus word starting at a halfword-aligned window address.
    pub(crate) fn read_word(&self, address: PhysicalAddress) -> Option<u32> {
        if !Self::contains(address) {
            return None;
        }
        let high = self.read_half(address.0);
        let low = self.read_half(address.0.wrapping_add(2));
        Some((u32::from(high) << 16) | u32::from(low))
    }

    fn read_half(&self, address: u32) -> u16 {
        let offset = Self::half_offset(address);
        u16::from_be_bytes([self.ram[offset], self.ram[offset + 1]])
    }

    /// Complete a PI bus word store as two halfword writes.
    pub(crate) fn write_word(&mut self, address: PhysicalAddress, word: u32) {
        self.write_half(address.0, (word >> 16) as u16);
        self.write_half(address.0.wrapping_add(2), word as u16);
    }

    fn write_half(&mut self, address: u32, value: u16) {
        let offset = Self::half_offset(address);
        if offset == SEND_HALF {
            let end = (BUFFER_START + usize::from(value)).min(WINDOW_BYTES);
            self.emit(BUFFER_START..end);
            return;
        }
        self.ram[offset..offset + 2].copy_from_slice(&value.to_be_bytes());
    }

    fn emit(&mut self, range: std::ops::Range<usize>) {
        let room = PENDING_OUTPUT_MAX_BYTES - self.output.bytes.len();
        let kept = range.len().min(room);
        self.output
            .bytes
            .extend_from_slice(&self.ram[range.start..range.start + kept]);
        self.output.dropped += (range.len() - kept) as u64;
    }

    pub(crate) fn take_output(&mut self) -> IsViewerOutput {
        std::mem::take(&mut self.output)
    }

    pub(crate) fn ram(&self) -> &[u8] {
        &self.ram
    }

    pub(crate) fn restore_ram(&mut self, ram: &[u8]) {
        self.ram.copy_from_slice(ram);
    }

    pub(crate) fn hash_state(&self, hash: &mut Sha256) {
        hash.update(b"ISVW\0");
        hash.update(&self.ram);
    }
}

impl crate::CartridgeImage {
    /// Whether the image leaves the IS-Viewer 64 window free, so that a
    /// launch can attach the board.
    pub fn leaves_is_viewer_window(&self) -> bool {
        IsViewer::fits_after_rom(self.bytes().len())
    }
}

impl Machine {
    /// Attach an IS-Viewer 64 board to a cold cartridge launch.
    ///
    /// The window then reads back the board's RAM through the PI instead of
    /// stopping at an unsupported cartridge address. Attach before the first
    /// retired instruction so that every guest observation sees one board.
    pub fn attach_is_viewer(&mut self) -> Result<(), IsViewerAttachError> {
        let cartridge = self
            .cartridge
            .as_ref()
            .ok_or(IsViewerAttachError::NoCartridge)?;
        if !IsViewer::fits_after_rom(cartridge.bytes().len()) {
            return Err(IsViewerAttachError::OverlapsRom);
        }
        if self.cpu.time.ticks() != 0 {
            return Err(IsViewerAttachError::NotCold);
        }
        self.is_viewer.get_or_insert_with(IsViewer::new);
        Ok(())
    }

    /// Drain the text emitted since the last call. Empty without a board.
    pub fn take_is_viewer_output(&mut self) -> IsViewerOutput {
        self.is_viewer
            .as_mut()
            .map(IsViewer::take_output)
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn length_store_emits_the_buffer_without_storing_the_count() {
        let mut viewer = IsViewer::new();
        viewer.write_word(PhysicalAddress(0x13ff_0020), u32::from_be_bytes(*b"ok!\n"));
        viewer.write_word(PhysicalAddress(0x13ff_0014), 3);
        assert_eq!(viewer.take_output().bytes, b"ok!");
        assert_eq!(viewer.read_word(PhysicalAddress(0x13ff_0014)), Some(0));
        assert_eq!(
            viewer.read_word(PhysicalAddress(0x13ff_0022)),
            Some(u32::from_be_bytes(*b"!\n\0\0"))
        );
        assert_eq!(viewer.take_output(), IsViewerOutput::default());
    }

    #[test]
    fn output_beyond_the_pending_capacity_is_counted_as_dropped() {
        let mut viewer = IsViewer::new();
        let sends = PENDING_OUTPUT_MAX_BYTES / 0x1000 + 1;
        for _ in 0..sends {
            viewer.write_word(PhysicalAddress(0x13ff_0014), 0x1000);
        }
        let output = viewer.take_output();
        assert_eq!(output.bytes.len(), PENDING_OUTPUT_MAX_BYTES);
        assert_eq!(output.dropped, 0x1000);
    }

    #[test]
    fn a_count_past_the_window_end_stops_at_the_last_byte() {
        let mut viewer = IsViewer::new();
        viewer.write_word(PhysicalAddress(0x13ff_fffc), 0x4142_4344);
        viewer.write_word(PhysicalAddress(0x13ff_0014), 0xffff);
        let bytes = viewer.take_output().bytes;
        assert_eq!(bytes.len(), WINDOW_BYTES - BUFFER_START);
        assert_eq!(&bytes[bytes.len() - 4..], b"ABCD");
    }
}
