// SPDX-License-Identifier: GPL-3.0-or-later

//! What a machine did so far, in short, so that two players notice when
//! theirs are no longer the same.
//!
//! It covers what each request leaves in the CPU's general registers,
//! program counter and clock, and the sound it made. That is cheap enough
//! for every request and never waits for a GPU, as reading RDRAM can. Another
//! difference is noticed once it changes any of these.

use pinch64_core::{AudioBatch, CpuObservation};
use sha2::{Digest, Sha256};

#[derive(Default)]
pub struct Witness([u8; 32]);

impl Witness {
    /// Add what a request did. Two that differ once stay different.
    pub fn record(&mut self, cpu: &CpuObservation, sound: &[AudioBatch]) {
        let mut hash = Sha256::new_with_prefix(self.0);
        hash.update(cpu.pc.0.to_le_bytes());
        hash.update(cpu.time.ticks().to_le_bytes());
        for register in cpu.registers() {
            hash.update(register.to_le_bytes());
        }
        for batch in sound {
            hash.update(batch.clock_hz.to_le_bytes());
            hash.update(batch.clocks_per_sample.to_le_bytes());
            hash.update((batch.samples.len() as u64).to_le_bytes());
            let mut bytes = Vec::with_capacity(batch.samples.len() * 4);
            for sample in batch.samples.as_flattened() {
                bytes.extend(sample.to_le_bytes());
            }
            hash.update(bytes);
        }
        self.0 = hash.finalize().into();
    }

    /// What travels of it.
    pub fn check(&self) -> u32 {
        u32::from_le_bytes(self.0[..4].try_into().expect("4 bytes"))
    }
}
