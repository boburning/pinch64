// SPDX-License-Identifier: GPL-3.0-or-later

//! A host code patch in RDRAM, such as a cheat store that no D-cache
//! line holds, reaches running code only when the program next fills
//! the instruction-cache line. Native code and the reference engine run
//! from the I-cache, so they keep the old word until then and must switch to the
//! new one with stepping after.

use super::{LOOP_PC, Machine, NativeCpu, RunRequest, boot_payload_at, budget, copy};
use crate::reference::native::NativeCpuStats;
use crate::{ExecutionExit, VirtualAddress};

// The second word of the loop.
const PATCH_ADDRESS: VirtualAddress = VirtualAddress(LOOP_PC.0 + 4);
const ADD_TWO: u32 = 0x254a_0002; // addiu t2, t2, 2

fn program(third: u32) -> Vec<u32> {
    let mut words = vec![0; 8]; // Warm the line before the loop.
    words.extend([
        0x2529_0001, // loop: addiu t1, t1, 1
        0x254a_0001, // addiu t2, t2, 1, patched to add 2
        third,
        0x018a_6021, // addu t4, t4, t2
        0x000c_68c0, // sll t5, t4, 3
        0x01ab_7023, // subu t6, t5, t3
        0x1700_0003, // bnez t8, refill
        0,
        0x1000_fff7, // b loop
        0,
        // refill:
        0xbdf0_0000, // cache Hit Invalidate I, 0(t7)
        0x0000_c025, // or t8, zero, zero
        0x1000_fff3, // b loop
        0,
    ]);
    words
}

/// Native, reference and stepped integer IR.
struct Engines {
    native: Machine,
    engine: NativeCpu,
    reference: Machine,
    stepped: Machine,
}

impl Engines {
    fn new(third: u32) -> Self {
        let mut native = boot_payload_at(&program(third), LOOP_PC);
        // Counters from zero, and t8 clear so that the loop skips refill.
        native.cpu.gpr[8..16].fill(0);
        native.cpu.gpr[24] = 0;
        Self {
            reference: copy(&native),
            stepped: copy(&native),
            native,
            engine: NativeCpu::default(),
        }
    }

    fn machines(&mut self) -> [&mut Machine; 3] {
        [&mut self.native, &mut self.reference, &mut self.stepped]
    }

    /// Run all three over the same instructions. Return the loop passes,
    /// the change in t2 and the native engine's retirements.
    fn run(&mut self, instructions: u64) -> (u64, u64, u64) {
        let (t1, t2) = (self.native.cpu.gpr[9], self.native.cpu.gpr[10]);
        let native_before = self.engine.stats().retired;
        let mut remaining = instructions;
        while remaining != 0 {
            let request = budget(remaining);
            let report = self.native.run_native(request, &mut self.engine);
            assert_eq!(self.reference.run(request), report);
            assert_eq!(self.stepped.run_integer_ir(request).run, report);
            assert!(matches!(
                report.exit,
                ExecutionExit::BudgetExhausted | ExecutionExit::EventDue { .. }
            ));
            assert_ne!(report.retired, 0);
            remaining -= report.retired;
        }
        let cpu = self.native.observe_cpu();
        assert_eq!(self.reference.observe_cpu(), cpu);
        assert_eq!(self.stepped.observe_cpu(), cpu);
        assert_eq!(self.reference.state_digest(), self.native.state_digest());
        assert_eq!(self.stepped.state_digest(), self.native.state_digest());
        (
            self.native.cpu.gpr[9].wrapping_sub(t1),
            self.native.cpu.gpr[10].wrapping_sub(t2),
            self.engine.stats().retired - native_before,
        )
    }

    // Finish at the loop head so that t1 and t2 count whole passes.
    fn run_to_loop(&mut self) {
        let request = RunRequest {
            stop_at: Some(LOOP_PC),
            ..budget(64)
        };
        let report = self.native.run_native(request, &mut self.engine);
        assert_eq!(report.exit, ExecutionExit::ReachedPc);
        assert_eq!(self.reference.run(request), report);
        assert_eq!(self.stepped.run_integer_ir(request).run, report);
    }
}

/// The native engine's statistics at the refill and at the end.
fn patch_and_refill(third: u32) -> (NativeCpuStats, NativeCpuStats) {
    let mut engines = Engines::new(third);
    // Blocks compile after 4,096 visits to their head.
    let (_, _, native) = engines.run(200_000);
    assert!(native > 50_000, "{native}");
    engines.run_to_loop();
    let patch = PATCH_ADDRESS.direct_physical(true).unwrap();
    for machine in engines.machines() {
        machine
            .store_for_host(patch, &ADD_TWO.to_be_bytes(), true)
            .unwrap();
        // No D-cache line holds code, so RDRAM takes the patch.
        let at = patch.0 as usize;
        assert_eq!(machine.ram[at..at + 4], ADD_TWO.to_be_bytes());
    }
    // The line stays resident, so every engine keeps the old word.
    let (passes, added, native) = engines.run(40_000);
    assert_eq!(added, passes);
    assert!(native > 20_000, "{native}");
    // One pass through the refill path invalidates the line. The next
    // fill fetches the patched word.
    engines.run_to_loop();
    let refill = engines.engine.stats();
    for machine in engines.machines() {
        machine.cpu.gpr[15] = PATCH_ADDRESS.0;
        machine.cpu.gpr[24] = 1;
    }
    engines.run(64);
    engines.run_to_loop();
    // A changed block starts its warmup again.
    let (passes, added, native) = engines.run(200_000);
    assert_eq!(added, 2 * passes);
    assert!(native > 20_000, "{native}");
    let end = engines.engine.stats();
    assert!(end.changed_code > refill.changed_code);
    (refill, end)
}

#[test]
fn a_host_code_patch_reaches_a_loop_region_after_the_line_refills() {
    let (refill, end) = patch_and_refill(0x0169_5826); // xor t3, t3, t1
    assert!(end.iterations > refill.iterations);
}

#[test]
fn a_host_code_patch_reaches_a_block_after_the_line_refills() {
    // Loop regions refuse the Status read, so blocks run the loop. The
    // block follows the jump back and repeats, counting its passes.
    let (refill, end) = patch_and_refill(0x4019_6000); // mfc0 t9, Status
    assert!(end.entries > refill.entries);
    assert!(end.iterations > refill.iterations);
}
