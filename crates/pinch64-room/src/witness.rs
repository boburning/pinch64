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

#[cfg(test)]
mod tests {
    use pinch64_core::{GuestTime, Machine, PhysicalAddress, RunRequest, VirtualAddress};

    use super::*;

    /// The CPU after `addiu $t0, $zero, value`.
    fn cpu(value: u8) -> CpuObservation {
        let entry = VirtualAddress(0xffff_ffff_8000_0400);
        let program = [0x24, 0x08, 0, value, 0, 0, 0, 0];
        let mut machine =
            Machine::load_kernel_test_program(PhysicalAddress(0x400), entry, &program).unwrap();
        machine.run(RunRequest {
            stop_at: None,
            instruction_budget: 1,
            event_at: None,
        });
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(8), Some(value.into()));
        cpu
    }

    fn sound(sample: i16) -> AudioBatch {
        AudioBatch {
            clock_hz: 48_681_812,
            clocks_per_sample: 1521,
            samples: vec![[0, 0], [0, sample]],
            incomplete: false,
        }
    }

    #[test]
    fn whatever_differs_once_stays_different() {
        let base = cpu(1);
        let check = |cpu: &CpuObservation, sound: &[AudioBatch]| {
            let mut witness = Witness::default();
            witness.record(cpu, sound);
            let first = witness.check();
            witness.record(&base, &[self::sound(1)]);
            [first, witness.check()]
        };
        let equal = check(&base, &[sound(1)]);
        assert_eq!(check(&cpu(1), &[sound(1)]), equal);
        let mut elsewhere = base;
        elsewhere.pc.0 += 4;
        let mut later = base;
        later.time = GuestTime::from_ticks(base.time.ticks() + 1);
        let mut faster = sound(1);
        faster.clocks_per_sample -= 1;
        for (cpu, sound) in [
            (cpu(2), vec![sound(1)]),
            (elsewhere, vec![sound(1)]),
            (later, vec![sound(1)]),
            (base, vec![sound(2)]),
            (base, vec![faster]),
            (base, vec![]),
        ] {
            let other = check(&cpu, &sound);
            assert!(other[0] != equal[0] && other[1] != equal[1], "{cpu:?}");
        }
    }
}
