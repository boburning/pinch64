// SPDX-License-Identifier: GPL-3.0-or-later

//! SP DMA start and row timing against Accu64's console fixtures. Each
//! case runs an RSP program from IMEM while the CPU spins in a cached
//! loop, at several CPU phases.

use super::*;

const SOURCE: usize = 0x2_0000;
const LUI_SOURCE: u32 = 0x3c02_0002; // lui $2, 2
const BREAK: u32 = 0x0000_000d;

/// Release `program` after `phase` spin iterations. Return the CPU ticks
/// from release until the CPU first sees BROKE, and the machine.
fn release(program: &[u32], dmem: &[(u32, u32)], phase: u64) -> (u64, Machine) {
    let mut m = stall_probe(CACHED_CODE, &[0x1000_ffff, 0]); // b .; nop
    for (i, byte) in m.ram[SOURCE..SOURCE + 0x1000].iter_mut().enumerate() {
        *byte = i as u8 ^ 0x5a;
    }
    let rsp = m.rsp.as_mut().unwrap();
    for &(address, word) in dmem {
        assert!(rsp.write_local_word(PhysicalAddress(0x0400_0000 + address), word));
    }
    for (i, &word) in program.iter().enumerate() {
        assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000 + 4 * i as u32), word));
    }
    assert_eq!(run_probe(&mut m, 2 + phase).retired, 2 + phase);
    let start = m.cpu.time.ticks();
    assert!(
        m.rsp
            .as_mut()
            .unwrap()
            .write_reg(PhysicalAddress(0x0404_0010), 1)
    );
    for _ in 0..10_000 {
        assert_eq!(run_probe(&mut m, 1).retired, 1);
        let status = m
            .rsp
            .as_mut()
            .unwrap()
            .read_reg(PhysicalAddress(0x0404_0010));
        if status.unwrap() & 2 != 0 {
            return (m.cpu.time.ticks() - start, m);
        }
    }
    panic!("the RSP did not break");
}

#[test]
fn the_rsp_sees_an_eight_byte_read_at_the_sbr1_gap() {
    // Accu64 SBR1 with VI format disabled: after an adjacent DRAM_ADDR
    // and RD_LEN, the RSP's DMEM load at gap 15 still returns the old
    // word and at gap 16 the new one. Gap zero is the first instruction
    // after RD_LEN. The console targets DMEM 0xd00 as here.
    const OLD: u32 = 0x1111_1111;
    for phase in 0..6 {
        let observed = [15, 16].map(|gap| {
            let mut program = vec![
                0x3401_0d00, // ori $1, $0, 0xd00
                LUI_SOURCE,
                0x3403_0007, // ori $3, $0, 7
                0x4081_0000, // mtc0 $1, SP_MEM_ADDR
                0x4082_0800, // mtc0 $2, SP_DRAM_ADDR
                0x4083_1000, // mtc0 $3, SP_RD_LEN
            ];
            program.extend(std::iter::repeat_n(0, gap));
            program.extend([0x8c04_0d00, 0xac04_0010, BREAK, 0]); // lw, sw, break
            let (_, m) = release(&program, &[(0xd00, OLD)], phase);
            m.rsp
                .as_ref()
                .unwrap()
                .read_local_word(PhysicalAddress(0x0400_0010))
                .unwrap()
        });
        let new = u32::from_be_bytes(std::array::from_fn(|i| i as u8 ^ 0x5a));
        assert_eq!(observed, [OLD, new], "phase {phase}");
    }
}

/// Release to BREAK for `rows` rows of `bytes` into DMEM, polling
/// DMA_BUSY. `None` replaces the length write with a NOP.
fn transfer(geometry: Option<(u32, u32)>, phase: u64) -> u64 {
    let length = geometry.map_or(0, |(rows, bytes)| (rows - 1) << 12 | (bytes - 1));
    let program = [
        0x3401_0000, // ori $1, $0, 0
        LUI_SOURCE,
        0x3c03_0000 | length >> 16,
        0x3463_0000 | (length & 0xffff),
        0x4081_0000,                                      // mtc0 $1, SP_MEM_ADDR
        0x4082_0800,                                      // mtc0 $2, SP_DRAM_ADDR
        if geometry.is_some() { 0x4083_1000 } else { 0 }, // mtc0 $3, SP_RD_LEN
        0x4005_3000,                                      // mfc0 $5, DMA_BUSY
        0x14a0_fffe,                                      // bne $5, $0, -2
        0,
        BREAK,
        0,
    ];
    release(&program, &[], phase).0
}

#[test]
fn row_geometry_and_length_contrasts_match_the_console() {
    // Contrasts in Count (two CPU ticks per Count). Accu64 fixed-address
    // row geometry, release to IP2 for 2,048 bytes into IMEM (DMEM here;
    // the model does not distinguish): 256 x 8 minus 1 x 2,048 is
    // +2,013..+2,355 across queue and observer choices, Cause-only 32 x 64
    // minus 1 x 2,048 is +6..+110, and 4 x 512 overlaps 1 x 2,048 (the
    // +-20 bound is ours). #1038's totals over 1,024 rounds give about 71.4
    // Count per drained 512-byte in-page read. Our BUSY poll lap is six RSP
    // cycles (MFC0, a two-cycle interlock, BNE, its delay slot and the idle
    // cycle after a taken branch), nine ticks or 4.5 Count, so the read is
    // quantized to laps. Allow one lap
    // either side of 71.4. This rejects two ticks per beat (77) but not
    // nearby rates; sp_dma.rs pins the beat schedule itself.
    for phase in 0..6 {
        let one = transfer(Some((1, 2048)), phase);
        let count = |rows, bytes| (transfer(Some((rows, bytes)), phase) as i64 - one as i64) / 2;
        let at = format!("phase {phase}");
        assert!(
            (2013..=2355).contains(&count(256, 8)),
            "{at}: {}",
            count(256, 8)
        );
        assert!(
            (6..=110).contains(&count(32, 64)),
            "{at}: {}",
            count(32, 64)
        );
        assert!(
            (-20..=20).contains(&count(4, 512)),
            "{at}: {}",
            count(4, 512)
        );
        let read = (transfer(Some((1, 512)), phase) - transfer(None, phase)) / 2;
        assert!((67..=76).contains(&read), "{at}: {read}");
    }
}
