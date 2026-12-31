// SPDX-License-Identifier: GPL-3.0-or-later

//! Compare two schedules of the same Fast guest. A one-instruction request
//! leaves no room to pass loops or keep the RSP ahead. Both schedules still
//! share instruction semantics. This checks equivalence within Fast.

use super::*;
use sha2::{Digest, Sha256};

const IMAGE: u32 = 0x6000;
const OPEN: u32 = IE | 1 << 10 | 1 << 15;

fn guest(seed: u64) -> Machine {
    let mut rng = Rng(seed);
    let mut m = snapshot::console_with(Engine::Fast, vec![0; 4096]);
    m.cop0.as_mut().unwrap().status = OPEN;
    assert!(m.set_rdp_output(crate::RdpOutput::Host));
    m.set_rdp_deferral(true);
    // RGBA16 fill, 16 by 4. The host supplies a recognizable first pixel pair.
    write(
        &mut m.ram,
        0x1000,
        &[
            0x3f10_000f,
            IMAGE,
            0x2d00_0000,
            0x0004_0010,
            0x2f30_0000,
            0,
            0x3603_c00c,
            0,
        ],
    );
    for pair in m.ram[0x2000..0x2400].as_chunks_mut::<4>().0 {
        pair.copy_from_slice(&(rng.next() as u32).to_be_bytes());
    }
    // Run long enough for a background plan to become ready. Hand the
    // result to the CPU via SP DMA, submit the fill, then work until BREAK.
    let mut task = Vec::new();
    for phase in 0..2 {
        task.extend([
            i(ADDIU, 0, 1, 3400 + rng.below(1100)),
            i(ADDIU, 2, 2, 1 + rng.below(4)),
            i(ADDIU, 1, 1, 0xffff),
            i(5, 1, 0, 0xfffd),
            i(43, 0, 2, 0),
        ]);
        if phase == 0 {
            task.extend([
                i(ADDIU, 0, 3, 0x5000),
                0x4083_0800, // SP_DRAM_ADDR
                i(ADDIU, 0, 3, 63),
                0x4083_1800, // SP_WR_LEN
                i(ADDIU, 0, 3, 0x1000),
                0x4083_4000, // DPC_START
                i(ADDIU, 3, 3, 32),
                0x4083_4800, // DPC_END
            ]);
        }
    }
    task.push(13);
    let rsp = m.rsp.as_mut().unwrap();
    rsp.enable_cpu_clock();
    for (at, word) in (0x0400_1000..).step_by(4).zip(task) {
        assert!(rsp.write_local_word(PhysicalAddress(at), word));
    }

    let g = &mut m.cpu.gpr;
    g[10] = 0xffff_ffff_8000_0000;
    g[11] = OPEN.into();
    g[12] = 0xffff_ffff_a430_0000;
    g[13] = 2; // MI mask set SP
    g[14] = 0xffff_ffff_a404_0000;
    g[15] = 8; // clear SP interrupt
    g[16] = 0x7000_0000;
    g[17] = (OPEN | EXL).into();
    // Record Cause and acknowledge just the source that brought us here.
    write(
        &mut m.ram,
        0x180,
        &[
            0x401a_6800, // MFC0 k0, Cause
            r(0x25, 26, 27, 27, 0),
            i(12, 26, 26, 0x8000),
            i(4, 26, 0, 3),
            0,
            0x4090_5800, // MTC0 s0, Compare
            0x4200_0018,
            i(43, 14, 15, 16),
            0x4200_0018,
        ],
    );
    let mut words = Vec::new();
    let mut store = |base, offset, value: u32| {
        words.extend([
            i(15, 0, 8, base),
            i(15, 0, 9, value >> 16),
            i(13, 9, 9, value),
            i(43, 8, 9, offset),
        ]);
    };
    // AI plays the seeded pairs across the waits and yields. VI latches
    // a line interrupt while masked. Only SP and Compare enter the handler.
    store(0xa450, 16, 500 + rng.below(800));
    store(0xa450, 20, 15);
    store(0xa450, 0, 0x2000);
    store(0xa450, 4, 1024);
    store(0xa450, 8, 1);
    store(0xa440, 24, 1023);
    store(0xa440, 28, 300 + rng.below(512));
    store(0xa440, 12, 2 + 2 * rng.below(8));
    store(0xa440, 0, 2);
    store(0xa430, 12, 2);
    // PI brings the cartridge header to the first flag.
    store(0xa460, 0, 0x4000);
    store(0xa460, 4, 0x1000_0000);
    store(0xa460, 12, 511);
    store(0xa404, 16, 0x10d);
    words.extend([
        0x4009_4800,
        0,
        i(ADDIU, 9, 9, 1500 + rng.below(25000)),
        0x4089_5800,
    ]);
    for _ in 0..4 + rng.below(10) {
        words.push(MTC0_STATUS);
        words.extend(vec![0; rng.below(16) as usize]);
        words.push(MTC0_STATUS | 11 << 16);
    }
    // Count laps while waiting for PI, SP and deferred drawing in turn.
    for (reg, flag) in [(20, 0x4000), (21, 0x5000), (22, IMAGE)] {
        words.extend([
            i(35, 10, reg, flag),
            i(4, reg, 0, 0xfffe),
            i(ADDIU, 23, 23, 1),
        ]);
    }
    // Yield to the same thread, including while the task is finishing.
    // Sometimes keep toggling the gate close to BREAK before yielding.
    if rng.below(2) == 0 {
        words.extend([
            i(ADDIU, 0, 24, 3500 + rng.below(2200)),
            MTC0_STATUS,
            MTC0_STATUS | 11 << 16,
            i(ADDIU, 24, 24, 0xffff),
            i(5, 24, 0, 0xfffc),
            0,
        ]);
    }
    m.cpu.gpr[18] = (CODE + 4 * words.len() as u32) as i32 as u64;
    // Save and restore a word that AI may sample between the two stores.
    let save = rng.pick(&[0x7000, 0x2080, 0x2100, 0x2200]);
    words.extend([
        MTC0_STATUS | 17 << 16,
        0x4092_7000, // EPC
        i(35, 10, 25, save),
        i(43, 10, 18, save),
        i(35, 12, 19, 12),
        i(43, 12, 13, 12),
        i(43, 10, 25, save),
        0x4200_0018,
    ]);
    write(&mut m.ram, CODE, &words);
    m
}

fn run(m: &mut Machine, instruction_budget: u64) -> RunReport {
    m.run(RunRequest {
        instruction_budget,
        stop_at: None,
        event_at: None,
    })
}

fn check(seed: u64) {
    let mut rng = Rng(seed);
    let mut fast = guest(seed);
    let mut steps = guest(seed);
    #[cfg(feature = "native-rsp")]
    steps.set_native_rsp(false);
    let mut total = 0;
    for cut in 0..24 {
        let budget = match cut {
            0 => 60 + rng.next() % 80,
            1 => 11500,
            _ => 1500 + rng.next() % 2500,
        };
        let report = run(&mut fast, budget);
        assert_eq!(fast.engine(), Engine::Fast);
        total += report.retired;
        eprintln!("{seed:#x} cut {cut} retired {total} {report:?}");
        // A request can include a final delay slot. Compare the actual
        // counts and the first exit, including a draw or interrupt at zero.
        let mut retired = 0;
        loop {
            let part = run(&mut steps, 1);
            retired += part.retired;
            if part.exit != ExecutionExit::BudgetExhausted || retired >= budget {
                assert_eq!(retired, report.retired);
                assert_eq!(part.exit, report.exit);
                break;
            }
            assert_ne!(part.retired, 0);
        }
        assert_eq!(steps.engine(), Engine::Fast);
        assert_eq!(fast.debug_registers(), steps.debug_registers());
        assert_eq!(fast.observe_cpu(), steps.observe_cpu());
        assert_eq!(fast.mi_interrupt_sources(), steps.mi_interrupt_sources());
        assert_eq!(fast.audio_samples(), steps.audio_samples());
        assert!(fast.ram == steps.ram);
        let rsp = |m: &Machine| {
            let mut hash = Sha256::new();
            m.rsp.as_ref().unwrap().hash_state(&mut hash);
            hash.finalize()
        };
        assert_eq!(rsp(&fast), rsp(&steps));
        match report.exit {
            ExecutionExit::BudgetExhausted | ExecutionExit::InterruptDelivered => {}
            ExecutionExit::RdpOutputPending => {
                for m in [&mut fast, &mut steps] {
                    m.complete_rdp(&[crate::RdpWrite {
                        address: IMAGE,
                        bytes: &[1, 2, 3, 4],
                    }])
                    .unwrap();
                }
            }
            other => panic!("{other:?}"),
        }
        // Let plans arrive freely within requests, then force publication
        // between requests so even a slow worker gets code into the run.
        #[cfg(feature = "native-rsp")]
        if matches!(cut, 1..=6) {
            fast.finish_rsp_compilations();
        }
        if matches!(cut, 1 | 8 | 23) {
            assert!(fast.snapshot_bytes() == steps.snapshot_bytes());
        }
    }
    #[cfg(feature = "native-rsp")]
    assert!(fast.rsp_block_stats().runs > 0);
    let g = fast.cpu.gpr;
    assert_eq!(g[19], 1);
    assert_eq!(g[20] as u32, 0x8037_1240);
    assert_ne!(g[21], 0);
    assert_eq!(g[22], 0x0102_0304);
    assert_eq!(g[27] & 0x8400, 0x8400);
    assert_ne!(fast.mi_interrupt_sources() & 8, 0);
    assert!(!fast.audio_samples().unwrap().samples.is_empty());
}

#[test]
fn mixed_shortcuts() {
    for seed in 0x2642..0x264a {
        check(seed);
    }
}

#[test]
#[ignore = "larger Fast schedule comparison"]
fn more_mixed_shortcuts() {
    for seed in 0x264a..0x26ca {
        check(seed);
    }
}
