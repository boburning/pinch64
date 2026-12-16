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

#[derive(Clone, Copy, PartialEq)]
enum Arm {
    Idle,
    Single,
    Chain,
}

struct Sample {
    count: u32,
    before: u32,
    after: u32,
    word: u32,
}

// A fresh launch per word and phase. Follow the register-only #1040
// spacing for the read apertures. The launch, worker, wait loop and
// terminal park are our own controls, not the linked qualification ROM.
fn observe(checkpoint: u32, arm: Arm, offset: u32, phase: u32) -> Sample {
    let mut code = [0; 72];
    for (line, word) in code[..8].iter_mut().enumerate() {
        *word = 0xbef4_0000 + 32 * (line as u32 + 1); // Fill I using s7
    }
    code[8] = 0x4010_4800; // mfc0 s0,Count
    code[10] = 0xade4_0000; // sw a0,0(t7) -- clear HALT
    code[11] = 0x0000_000f; // sync
    code[16..20].copy_from_slice(&[
        0x4013_4800, // mfc0 s3,Count
        0x0270_a023, // subu s4,s3,s0
        0x0296_a82b, // sltu s5,s4,s6
        0x16a0_fffc, // bne s5,zero,16
    ]);
    // STATUS between Count reads, then 18 NOPs up to a line boundary.
    code[27..30].copy_from_slice(&[0x4018_4800, 0x8dee_0000, 0x4019_4800]);
    code[48..52].copy_from_slice(&[
        0x400b_4800, // mfc0 t3,Count
        0x8d09_0000, // lw t1,0(t0)
        0x0120_5025, // or t2,t1,zero
        0x400c_4800, // mfc0 t4,Count
    ]);
    code[67..70].copy_from_slice(&[0x4006_4800, 0x8ded_0000, 0x4007_4800]);
    let mut m = stall_probe(CACHED_CODE, &code);
    m.cpu.gpr[4] = 1;
    m.cpu.gpr[8] = 0xffff_ffff_a400_0000 + u64::from(offset);
    m.cpu.gpr[15] = 0xffff_ffff_a404_0010;
    m.cpu.gpr[22] = u64::from(checkpoint);
    m.cpu.gpr[23] = CACHED_CODE;
    m.ram[SOURCE..SOURCE + 2048].fill(0x18);
    m.ram[0x3_0000..0x3_0200].fill(0x59);
    // Offer one 2 KiB transfer and, for Chain, 256 replacements
    // of its first 512 bytes. Publish offers remaining outside both.
    let worker = [
        0x3401_0400, // ori r1,zero,0x400
        LUI_SOURCE,
        0x3403_07ff, // ori r3,zero,2047
        0x3c04_0003, // lui r4,3
        0x3405_0000 | if arm == Arm::Chain { 256 } else { 0 },
        0x4081_0000,                                    // mtc0 r1,SP_MEM_ADDR
        0x4082_0800,                                    // mtc0 r2,SP_DRAM_ADDR
        if arm == Arm::Idle { 0 } else { 0x4083_1000 }, // SP_RD_LEN
        0x10a0_000a,                                    // beq r5,zero,park
        0x3403_01ff,                                    // ori r3,zero,511
        0x4006_2800,                                    // loop: mfc0 r6,SP_DMA_FULL
        0x14c0_fffe,                                    // bne r6,zero,loop
        0,
        0x4081_0000, // mtc0 r1,SP_MEM_ADDR
        0x4084_0800, // mtc0 r4,SP_DRAM_ADDR
        0x4083_1000, // mtc0 r3,SP_RD_LEN
        0x24a5_ffff, // addiu r5,r5,-1
        0x14a0_fff8, // bne r5,zero,loop
        0xac05_0318, // sw r5,0x318(zero)
        0x1000_ffff, // park: b .
        0,
    ];
    let sp = m.rsp.as_mut().unwrap();
    for (i, word) in worker.into_iter().enumerate() {
        assert!(sp.write_local_word(PhysicalAddress(0x0400_1000 + 4 * i as u32), word));
    }
    for (addr, word) in [(0x318, 0), (0x400, 0x2222), (0xc00, 0x4242_4242)] {
        assert!(sp.write_local_word(PhysicalAddress(0x0400_0000 + addr), word));
    }
    m.cpu_stall.as_mut().unwrap().pending = phase;
    let report = m.run(RunRequest {
        stop_at: Some(VirtualAddress(CACHED_CODE + 4 * 70)),
        event_at: None,
        instruction_budget: 20_000,
    });
    assert_eq!(report.exit, ExecutionExit::ReachedPc);
    let gpr = m.cpu.gpr;
    let elapsed = |end: usize, start: usize| (gpr[end] as u32).wrapping_sub(gpr[start] as u32);
    assert!(elapsed(24, 16) >= checkpoint);
    assert_eq!(gpr[10], gpr[9]);
    Sample {
        count: elapsed(12, 11),
        before: gpr[14] as u32 & 12,
        after: gpr[13] as u32 & 12,
        word: gpr[9] as u32,
    }
}

#[test]
fn a_cpu_dmem_load_waits_for_one_owner_during_a_dma_train() {
    // Accu64 #1040's broad timing and BUSY/FULL checks plus the
    // untouched guard contrast from DLG1. Exact opening times differ.
    for phase in 0..6 {
        for (offset, old, primary, first, late) in [
            (0x318, 0, 0, 255, 223), // offers remaining
            (0x400, 0x2222, 0x1818_1818, 0x1818_1818, 0x5959_5959),
            (0xc00, 0x4242_4242, 0x4242_4242, 0x4242_4242, 0x4242_4242),
        ] {
            let sample = |at, arm| observe(at, arm, offset, phase);
            let idle = |s: Sample, word| {
                assert_eq!((s.before, s.after, s.word), (0, 0, word));
                // Three clocks, 27–28 port clocks and the load-use clock.
                assert!((15..=16).contains(&s.count));
            };
            idle(sample(128, Arm::Idle), old);
            idle(sample(2048, Arm::Idle), old);
            idle(sample(2048, Arm::Single), primary);

            let single = sample(128, Arm::Single);
            assert_eq!((single.before, single.after, single.word), (4, 0, primary));
            assert!((64..=256).contains(&single.count));
            let chain = sample(128, Arm::Chain);
            assert_eq!((chain.before, chain.after, chain.word), (12, 12, first));
            assert!(chain.count.abs_diff(single.count) <= 1);

            let s = sample(2048, Arm::Chain);
            assert_eq!((s.before & s.after & 4, s.before | s.after), (4, 12));
            assert_eq!(s.word, late);
            assert!((24..=160).contains(&s.count));
        }
    }
}
