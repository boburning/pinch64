// SPDX-License-Identifier: GPL-3.0-or-later

//! Word-budgeted RSP execution from live IMEM. The caller handles
//! devices, single-step mode, timing and instructions that need the core.

#[allow(unsafe_code)]
mod ffi;
mod tables;

pub use ffi::region::{CompileError, Prepared};

/// One budget, split between a prepared region and the interpreter.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Report {
    /// Total words retired, including the interpreter tail.
    pub retired: u32,
    /// Words retired inside the region, including its calls to vector helpers.
    pub region_words: u32,
}

/// Whether the interpreter can run on this host. A cartridge can check
/// before handing over the CPU. Every actual call also checks the host.
pub fn supported() -> bool {
    is_x86_feature_detected!("sse3")
        && is_x86_feature_detected!("ssse3")
        && is_x86_feature_detected!("sse4.1")
}

/// Where to continue once the word at PC has retired. A branch that falls
/// through also has a delay slot.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Slot {
    pub resume: u16,
    pub taken: bool,
}

/// The caller owns the state across bursts. No host pointer is retained.
pub struct Burst<'a> {
    /// DMEM then IMEM, each 4 KiB in guest byte order.
    pub memory: &'a mut [u8; 8192],
    pub registers: &'a mut [u32; 32],
    /// Eight halfword lanes per vector, lane zero first.
    pub vectors: &'a mut [[u16; 8]; 32],
    /// High, middle and low slices of the eight 48-bit accumulators.
    pub accumulator: &'a mut [[u16; 8]; 3],
    pub pc: u16,
    pub slot: Option<Slot>,
    pub vco: u16,
    pub vcc: u16,
    pub vce: u8,
    /// The two reciprocal operations share the pending input and output latch.
    pub pending_high: Option<u16>,
    pub output_high: u16,
    /// Only supply SP register values known to stay constant for this burst.
    /// Reading the semaphore has a side effect and always needs the caller.
    pub cop0: [Option<u32>; 7],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    UnsupportedHost,
    InvalidState,
}

impl Burst<'_> {
    /// Return the exact number of retired words. A short count leaves PC
    /// at the refused word, including a possible pending delay slot.
    /// A malformed PC, resume address or zero register fails before any work.
    pub fn run(&mut self, words: u32) -> Result<u32, Error> {
        ffi::run(self, words, None).map(|report| report.retired)
    }

    /// Enter prepared code only with matching IMEM and no pending slot.
    /// The interpreter takes a short tail, a different entry or a changed
    /// image. A device access or refusal still leaves its word to the caller.
    pub fn run_prepared(&mut self, words: u32, code: &Prepared) -> Result<Report, Error> {
        ffi::run(self, words, Some(code))
    }
}
