// SPDX-License-Identifier: GPL-3.0-or-later

//! CPU reads from the SP. The six-phase contrasts follow Accu64 SPR1
//! and RSD1. See the hardware evidence in docs/ARCHITECTURE.md.

use super::*;

const STATUS: u32 = 0x0404_0010;
const BUSY: u32 = 0x0404_0018;
const DMEM: u32 = 0x0400_0000;
const IMEM: u32 = 0x0400_1000;
const LW: u32 = 0x8d0a_0000; // lw t2,0(t0)

struct Reading {
    count: u32,
    clocks: u32,
    half: u32,
    residue: u32,
    data: u32,
}

// Warm all issuer lines, write Count and move the opening by 0..5
// CPU clocks. Recover the two half clocks from a stamp five clocks
// before the opening and one clock after the close.
fn measure(address: u32, body: &[u32], value: u32, phase: usize, running: bool) -> Reading {
    let mut code = vec![0; 16];
    for (i, word) in code[..15].iter_mut().enumerate() {
        *word = 0xbe74_0000 + 32 * (i as u32 + 1); // Fill I using s3
    }
    code[15] = 0x408f_4800; // mtc0 t7,Count
    code.extend(std::iter::repeat_n(0, phase + 1));
    code.extend([0x400d_4800, 0, 0, 0, 0]); // mfc0 t5,Count
    let open = code.len();
    code.push(0x4009_4800); // mfc0 t1,Count
    code.extend_from_slice(body);
    code.extend([0x400c_4800, 0x400e_4800]); // mfc0 t4,Count / mfc0 t6,Count
    assert!(code.len() <= 16 * 8);
    let mut m = stall_probe(CACHED_CODE, &code);
    let base = UNCACHED_CODE + u64::from(address);
    m.cpu.gpr[8] = base;
    m.cpu.gpr[10] = 0;
    m.cpu.gpr[11] = base;
    m.cpu.gpr[15] = u64::from(value);
    m.cpu.gpr[19] = CACHED_CODE;
    let rsp = m.rsp.as_mut().unwrap();
    if matches!(address, DMEM | IMEM) {
        for offset in (0..128).step_by(4) {
            assert!(rsp.write_local_word(PhysicalAddress(address + offset), offset + 4));
        }
    }
    if running {
        assert!(rsp.write_local_word(PhysicalAddress(IMEM), 0x1000_ffff));
        assert!(rsp.write_local_word(PhysicalAddress(IMEM + 4), 0));
        assert!(rsp.write_reg(PhysicalAddress(STATUS), 5));
    }
    assert_eq!(run_probe(&mut m, open as u64).retired, open as u64);
    let start = m.cpu.time.ticks();
    let words = (code.len() - open) as u64;
    assert_eq!(run_probe(&mut m, words).retired, words);

    let reg = |n: usize| m.cpu.gpr[n] as u32;
    let count = reg(12).wrapping_sub(reg(9));
    let half = 3 - reg(9).wrapping_sub(reg(13));
    let clocks = 2 * count + reg(14).wrapping_sub(reg(12)) - half;
    assert!(half <= 1);
    assert_eq!(u64::from(clocks), m.cpu.time.ticks() - start - 2);
    Reading {
        count,
        clocks,
        half,
        residue: (2 * (reg(9) % 3) + half) % 3,
        data: reg(10),
    }
}

#[test]
fn the_two_registers_and_both_banks_share_one_slow_phase() {
    let isolated = [0, LW, 0x0140_5026]; // nop / lw / xor t2,t2,zero
    let mut slow = Vec::new();
    for value in [0x4400, 0x4401] {
        let mut visits = [[None; 3]; 2];
        let mut long = None;
        for phase in 0..6 {
            let anchor = measure(BUSY, &isolated, value, phase, false);
            assert_eq!(anchor.data, 0);
            assert!(matches!(anchor.clocks, 26 | 27));
            let index = &mut visits[anchor.half as usize][anchor.residue as usize];
            assert!(index.replace(anchor.clocks).is_none());
            let extra = anchor.clocks - 26;
            if extra != 0 {
                assert_eq!(*long.get_or_insert(anchor.residue), anchor.residue);
            }
            let check = |address, body: &[u32], data, cycles| {
                let x = measure(address, body, value, phase, false);
                assert_eq!((x.half, x.residue), (anchor.half, anchor.residue));
                assert_eq!(
                    (x.data, x.clocks),
                    (data, cycles),
                    "{address:x} phase {phase}"
                );
            };
            check(STATUS, &isolated, 1, 26 + extra);
            for bank in [DMEM, IMEM] {
                check(bank, &isolated, 4, 32 + extra);
                // A dependent address every three words. The first
                // long response changes the next load to a short phase.
                for (n, sham, minimum) in [(2, 8, 62), (32, 98, 962)] {
                    let train = |item| {
                        let mut body = vec![0];
                        for _ in 0..n {
                            body.extend([item, 0, 0x016a_4021]); // nop / addu t0,t3,t2
                        }
                        body
                    };
                    check(bank, &train(0x254a_0004), 4 * n, sham); // addiu t2,t2,4
                    check(bank, &train(LW), 4 * n, minimum + extra);
                }
            }
        }
        let residue = long.unwrap();
        let mut expected = [Some(26); 3];
        expected[residue as usize] = Some(27);
        assert_eq!(visits, [expected; 2]);
        slow.push(residue);
    }
    // Count labels can change while the RCP clock keeps running.
    assert_eq!(slow[1], (slow[0] + 2) % 3);
}

#[test]
fn status_read_before_and_through_the_first_use() {
    for running in [false, true] {
        for phase in 0..6 {
            let read = |body: &[u32]| {
                let x = measure(STATUS, body, 0x180, phase, running);
                assert_eq!(x.data, u32::from(!running));
                x.count
            };
            let dependent = 0x3144_00ff; // andi a0,t2,255
            let independent = 0x3164_00ff; // andi a0,t3,255
            assert!((11..=12).contains(&read(&[LW])));
            let adjacent = read(&[LW, dependent]);
            let other = read(&[LW, independent]);
            let spaced = read(&[LW, independent, dependent]);
            for count in [adjacent, other, spaced] {
                assert!((12..=13).contains(&count));
            }
            assert!(matches!(adjacent.checked_sub(other), Some(0 | 1)));
        }
    }
}

#[test]
fn the_register_service_does_not_spread_to_other_sp_accesses() {
    // Issue at clock 46, the long phase. No adjacent GPR consumer.
    for (address, word, wait) in [
        (STATUS, LW, 22),
        (STATUS + 0x3_ffe0, 0x9d0a_0000, 22), // LWU of a mirror
        (BUSY, 0xc50a_0000, 22),              // LWC1
        (BUSY + 0x3_ffe0, LW, 22),
        (STATUS, 0x910a_0000, 38),      // LBU
        (STATUS, 0xad00_0000, 0),       // SW
        (STATUS, 0xa100_0000, 38),      // SB
        (STATUS, 0xa500_0000, 38),      // SH
        (STATUS, 0xfd00_0000, 38),      // SD
        (0x0404_001c, 0xad00_0000, 38), // SW to SP_SEMAPHORE
        (0x0404_0004, LW, 38),          // SP_DRAM_ADDR
        (0x0404_0014, LW, 38),          // SP_DMA_FULL
        (0x0404_001c, LW, 38),          // SP_SEMAPHORE
        (0x0408_0000, LW, 38),          // SP_PC
    ] {
        let mut m = stall_probe(CACHED_CODE, &[0, 0, word, 0]);
        m.cpu.gpr[8] = UNCACHED_CODE + u64::from(address);
        m.cop0.as_mut().unwrap().status |= 1 << 29;
        assert_eq!(run_probe(&mut m, 3).retired, 3);
        assert_eq!(pending_stall(&m), wait, "{address:x} {word:x}");
    }
}
