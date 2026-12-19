// SPDX-License-Identifier: GPL-3.0-or-later

//! Misses inside native CPU blocks fill their lines as stepping would.

use super::{LOOP_PC, NativeCpu, PhysicalAddress, boot_payload_at, budget, copy};

// Loads walk 16 KiB, twice the D-cache, from physical 1 MiB. Stores go
// 24 KiB higher, to the indices of loads 8 KiB ahead. So loads replace
// clean and dirty lines, and stores replace clean ones.
const LOADS: u32 = 0x0010_0000;
const SETUP: [u32; 8] = [
    0x3c10_8010, // lui s0, 0x8010
    0x0000_5025, // or t2, zero, zero
    0x0000_4825, // or t1, zero, zero
    0x3c11_8000, // lui s1, 0x8000
    0x3631_3000, // ori s1, s1, 0x3000
    0x0000_4025, // or t0, zero, zero
    0,
    0,
];

struct Layout {
    name: &'static str,
    body: [u32; 8],
    // Whether blocks must serve some misses.
    fills: bool,
}

const LAYOUTS: [Layout; 3] = [
    Layout {
        name: "load and store misses",
        body: [
            0x020a_2021, // loop: addu a0, s0, t2
            0x8c88_0000, // lw t0, 0(a0)
            0x0128_4821, // addu t1, t1, t0
            0xac89_6000, // sw t1, 0x6000(a0)
            0x254a_0010, // addiu t2, t2, 16
            0x314a_3ff0, // andi t2, t2, 0x3ff0
            0x1000_fff9, // b loop
            0,
        ],
        fills: true,
    },
    // Accu64 IRB1: stepping charges a refill before an independent SW
    // to another resident line, which a block cannot see beyond the LW.
    Layout {
        name: "load miss before a resident store",
        body: [
            0x020a_2021, // loop: addu a0, s0, t2
            0x8c88_0000, // lw t0, 0(a0)
            0xae29_0000, // sw t1, 0(s1)
            0x0128_4821, // addu t1, t1, t0
            0x254a_0010, // addiu t2, t2, 16
            0x314a_3ff0, // andi t2, t2, 0x3ff0
            0x1000_fff9, // b loop
            0,
        ],
        fills: false,
    },
    // A fill in the final slot is still owed when a run ends after it,
    // and the next pass's first word consumes the loaded byte.
    Layout {
        name: "byte miss in the slot",
        body: [
            0x0128_4821, // loop: addu t1, t1, t0
            0x020a_2021, // addu a0, s0, t2
            0x254a_0010, // addiu t2, t2, 16
            0x314a_3ff0, // andi t2, t2, 0x3ff0
            0xac89_6000, // sw t1, 0x6000(a0)
            0x1000_fffa, // b loop
            0x9088_0000, // lbu t0, 0(a0)
            0,
        ],
        fills: true,
    },
];

#[test]
fn block_misses_fill_lines_with_the_stepping_clocks() {
    for layout in &LAYOUTS {
        let payload: Vec<u32> = SETUP.iter().chain(&layout.body).copied().collect();
        let mut native = boot_payload_at(&payload, LOOP_PC);
        for offset in (0..0x4000).step_by(4) {
            let word = 0x0101_0101_u32.wrapping_mul(offset + 1);
            for (i, byte) in word.to_be_bytes().into_iter().enumerate() {
                native
                    .record_test_write(PhysicalAddress(LOADS + offset + i as u32), byte)
                    .unwrap();
            }
        }
        let mut reference = copy(&native);
        let mut engine = NativeCpu::default();
        // Warm the blocks, end requests at each position of a pass, then
        // compare after several more walks.
        for count in [40_000].into_iter().chain(1..=16).chain([120_000, 3]) {
            let ran = native.run_native(budget(count), &mut engine);
            assert_eq!(reference.run(budget(count)), ran, "{}", layout.name);
            assert_eq!(native.cpu.time, reference.cpu.time, "{}", layout.name);
            assert_eq!(native.cpu_stall, reference.cpu_stall, "{}", layout.name);
            assert_eq!(
                native.state_digest(),
                reference.state_digest(),
                "{}",
                layout.name
            );
        }
        let stats = engine.stats();
        assert!(stats.retired > 100_000, "{}: {stats:?}", layout.name);
        if layout.fills {
            assert!(stats.data_fills > 1_000, "{}: {stats:?}", layout.name);
        }
    }
}
