// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

const VI: u64 = UNCACHED_CODE + 0x0440_0000;
const MI: u64 = UNCACHED_CODE + 0x0430_0000;
const AI: u64 = UNCACHED_CODE + 0x0450_0000;

#[test]
fn matched_vi_and_mi_reads_keep_both_count_stamps_in_the_console_bands() {
    // Accu64 #1400. Substitute ORI for either LW without moving the
    // stamps or ADDU. Warm all lines and sweep six consecutive openings.
    for (address, value, one, pair) in [
        (VI + 0x10, 0, 10..=12, 21..=22),
        (VI + 8, 320, 10..=12, 21..=22),
        (MI + 4, 0x0202_0102, 5..=6, 11..=12),
    ] {
        for control in [0, 2] {
            for (first, second, adjacent) in [
                (false, false, false),
                (true, false, false),
                (false, true, false),
                (true, true, false),
                (true, true, true),
            ] {
                let mut middle = [0; 6];
                let mut end = [0; 6];
                for skip in 0..6 {
                    let mut code = [0; 19];
                    code[6] = 0xbe74_0020; // Fill I, 32(s3)
                    code[7] = 0xbe74_0040; // Fill I, 64(s3)
                    code[8] = 0x4008_4800; // mfc0 t0, Count
                    code[11] = if first { 0x8c8b_0000 } else { 0x340b_1519 };
                    code[12] = if second { 0x8c8c_0000 } else { 0x340c_1519 };
                    code[if adjacent { 13 } else { 17 }] = 0x016c_6821; // addu t5, t3, t4
                    code[14] = 0x4009_4800; // mfc0 t1, Count
                    code[18] = 0x400a_4800; // mfc0 t2, Count
                    let mut m = stall_probe(CACHED_CODE + 4 * skip, &code);
                    m.cpu.gpr[4] = address;
                    m.cpu.gpr[19] = CACHED_CODE;
                    let vi = m.vi.as_mut().unwrap();
                    vi.write(2, 320);
                    vi.write(6, 525);
                    vi.write(0, control);
                    assert_eq!(run_probe(&mut m, 19 - skip).retired, 19 - skip);
                    let r = &m.cpu.gpr;
                    let a = if first { value } else { 0x1519 };
                    let b = if second { value } else { 0x1519 };
                    assert_eq!((r[11], r[12], r[13]), (a, b, a + b));
                    middle[skip as usize] = (r[9] as u32).wrapping_sub(r[8] as u32);
                    end[skip as usize] = (r[10] as u32).wrapping_sub(r[8] as u32);
                }
                if !first && !second {
                    assert_eq!(middle, [3; 6]);
                    assert_eq!(end, [5; 6]);
                    continue;
                }
                // The console gate scores the median contrast. Compare
                // both central samples to avoid rounding half a Count.
                let band = if first && second { &pair } else { &one };
                for (mut samples, dry) in [(middle, 3), (end, 5)] {
                    samples.sort_unstable();
                    for center in &samples[2..4] {
                        assert!(
                            band.contains(&(center - dry)),
                            "{address:x} {first} {second} {adjacent} {samples:?}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn ai_len_and_status_match_empty_and_running_count_windows() {
    // Accu64 #1401. One intervening Count sample before the consumer.
    for (enabled, active) in [(false, false), (true, false), (true, true)] {
        for skip in 0..6 {
            for (op, value) in [
                (0x340b_1519, 0x1519), // ori t3, zero, marker
                (0x8c8b_0004, if active { 64 } else { 0 }), // lw t3, AI_LEN(a0)
                (0x8c8b_000c, 0x0110_0000 | u64::from(enabled) << 25 | u64::from(active) << 30),
            ] {
                let mut code = [0; 13];
                code[6] = 0xbe74_0020; // Fill I, 32(s3)
                code[8] = 0x4008_4800;
                code[9] = op;
                code[10] = 0x4009_4800;
                code[11] = 0x0165_6021; // addu t4, t3, a1
                code[12] = 0x400a_4800;
                let mut m = stall_probe(CACHED_CODE + 4 * skip, &code);
                m.cpu.gpr[4] = AI;
                m.cpu.gpr[5] = 7;
                m.cpu.gpr[19] = CACHED_CODE;
                let map = m.rdram_map();
                let ai = m.cartridge_ai.as_mut().unwrap();
                assert!(ai.write(0x10, 1103, 0, map));
                assert!(ai.write(0x14, 15, 0, map));
                assert!(ai.write(8, u32::from(enabled), 0, map));
                if active {
                    assert!(ai.write(0, 0x2000, 0, map));
                    assert!(ai.write(4, 64, 0, map));
                }
                assert_eq!(run_probe(&mut m, 13 - skip).retired, 13 - skip);
                let r = &m.cpu.gpr;
                assert_eq!((r[11], r[12]), (value, value + 7));
                let elapsed = (r[9] as u32).wrapping_sub(r[8] as u32);
                if op == 0x340b_1519 {
                    assert_eq!(elapsed, 1);
                } else {
                    assert!((11..=12).contains(&elapsed), "{op:x}: {elapsed}");
                }
                assert_eq!((r[10] as u32).wrapping_sub(r[9] as u32), 1);
            }
        }
    }
}
