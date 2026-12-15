// SPDX-License-Identifier: GPL-3.0-or-later

use crate::rsp::{NoLocalDpc, Rsp};
use crate::{ExecutionExit, GuestTime, PhysicalAddress};
use sha2::{Digest, Sha256};

const VNOP: u32 = 0x4a00_0037;
const VMUDH: u32 = 0x4a02_08c7; // vmudh v3, v1, v2
const VMADH: u32 = 0x4a02_18cf; // vmadh v3, v3, v2 (destination aliases source)
const VSAW_MID: u32 = 0x4b20_011d; // vsaw v4, ACC_MID
const VSAW_HIGH: u32 = 0x4b00_015d; // vsaw v5, ACC_HI
const VSAW_LOW: u32 = 0x4b40_019d; // vsaw v6, ACC_LO
const CLEAR_SEMAPHORE: u32 = 0x4080_3800; // mtc0 r0, SP_SEMAPHORE
const BREAK: u32 = 0x0000_000d;
const UNKNOWN: u32 = 0xfc00_0000;

fn load(words: &[u32]) -> Rsp {
    let mut rsp = Rsp::default();
    for (index, word) in words.iter().copied().enumerate() {
        let address = PhysicalAddress(0x0400_1000 + 4 * index as u32);
        assert!(rsp.write_local_word(address, word));
    }
    rsp.enable_cpu_clock();
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0010), 1));
    rsp
}

fn operands(rsp: &mut Rsp) {
    rsp.vector.write_scalar(1, 0, 7);
    rsp.vector.write_scalar(1, 2, (-4_i32) as u32);
    rsp.vector.write_scalar(2, 0, (-3_i32) as u32);
    rsp.vector.write_scalar(2, 2, 5);
}

fn lanes(rsp: &Rsp, register: usize) -> [u32; 2] {
    [
        rsp.vector.read_scalar(register, 0),
        rsp.vector.read_scalar(register, 2),
    ]
}

fn digest(rsp: &Rsp) -> [u8; 32] {
    let mut hash = Sha256::new();
    rsp.hash_state(&mut hash);
    hash.finalize().into()
}

fn compare(
    raw: &mut Rsp,
    candidate: &mut Rsp,
    start: u64,
    limit: u64,
    expected: (u64, Option<ExecutionExit>),
) {
    let now = GuestTime::from_ticks(start);
    assert_eq!(
        raw.run_local_clocks_mode::<false>(now, limit, &mut crate::rsp::Blocks::interpreter()),
        expected
    );
    assert_eq!(
        candidate.run_local_clocks(now, limit, &mut Default::default()),
        expected
    );
    assert_eq!(
        digest(raw),
        digest(candidate),
        "start {start}, limit {limit}"
    );
}

#[test]
fn local_vector_run_admits_three_live_words() {
    let mut candidate = load(&[VMUDH, VMADH, VSAW_MID, CLEAR_SEMAPHORE]);
    operands(&mut candidate);
    let mut raw = candidate.clone();
    let mut next = 2;
    let mut step = 1;
    assert_eq!(
        candidate.try_local_vector_run(VMUDH, &mut next, &mut step, 5),
        (3, None)
    );
    assert_eq!((next, step, candidate.pc), (6, 2, 12));
    assert_eq!(lanes(&candidate, 4), [42, 0xffff_ff88]);
    assert_eq!(
        raw.run_local_clocks_mode::<false>(
            GuestTime::from_ticks(30),
            5,
            &mut crate::rsp::Blocks::interpreter()
        ),
        (5, None)
    );
    assert_eq!(digest(&raw), digest(&candidate));

    let mut short = load(&[VMUDH, VMADH, CLEAR_SEMAPHORE]);
    operands(&mut short);
    let before = digest(&short);
    let mut next = 2;
    let mut step = 1;
    assert_eq!(
        short.try_local_vector_run(VMUDH, &mut next, &mut step, 5),
        (0, Some(VMUDH))
    );
    assert_eq!((next, step), (2, 1));
    assert_eq!(digest(&short), before);
}

#[test]
fn local_vector_run_preserves_all_clock_phases_and_accumulator_cuts() {
    // A status write still requires a full tick after the vector slice.
    let mut template = load(&[VMUDH, VMADH, VSAW_MID, VSAW_HIGH, VSAW_LOW, 0x4080_2000]);
    operands(&mut template);
    for (start, due, cop0) in [
        (30, [2, 3, 5, 6, 8], 9),
        (31, [1, 2, 4, 5, 7], 8),
        (32, [1, 3, 4, 6, 7], 9),
    ] {
        for limit in 0..=11 {
            let mut raw = template.clone();
            let mut candidate = template.clone();
            compare(
                &mut raw,
                &mut candidate,
                start,
                limit,
                (limit.min(cop0 - 1), None),
            );
            let mut expected_pc = 0;
            for clock in due {
                if clock <= limit {
                    expected_pc += 4;
                }
            }
            assert_eq!(candidate.pc, expected_pc);
            if limit >= due[0] && limit < due[1] {
                // 7 * -3 and -4 * 5 are the first instruction's middle slices.
                assert_eq!(lanes(&candidate, 3), [0xffff_ffeb, 0xffff_ffec]);
            }
            if limit >= due[2] {
                // The aliased second instruction reads -21 and -20 before
                // writing v3. Add (-21 * -3) and (-20 * 5) to those products.
                assert_eq!(lanes(&candidate, 3), [42, 0xffff_ff88]);
                assert_eq!(lanes(&candidate, 4), [42, 0xffff_ff88]);
            }
            if limit >= due[3] {
                assert_eq!(lanes(&candidate, 5), [0, u32::MAX]);
            }
            if limit >= due[4] {
                assert_eq!(lanes(&candidate, 6), [0, 0]);
            }
        }
    }
}

#[test]
fn local_vector_run_can_clear_the_semaphore_before_break() {
    let mut template = load(&[
        VMUDH,
        VMADH,
        VSAW_MID,
        VSAW_HIGH,
        VSAW_LOW,
        CLEAR_SEMAPHORE,
        BREAK,
    ]);
    operands(&mut template);
    template.semaphore = true;
    let mut stepped = template.clone();
    for _ in 0..5 {
        stepped.cpu_clock_tick(&mut NoLocalDpc).unwrap();
    }
    let before = digest(&stepped);
    stepped.cpu_clock_tick(&mut NoLocalDpc).unwrap();
    // The sixth issue clears the semaphore. Leave the seventh to the
    // real clock even when the remaining budget includes BREAK.
    for (start, clear, stop) in [(30, 9, 11), (31, 8, 10), (32, 9, 10)] {
        let mut candidate = template.clone();
        let mut blocks = Default::default();
        assert_eq!(
            candidate.run_local_clocks(GuestTime::from_ticks(start), clear - 1, &mut blocks),
            (clear - 1, None)
        );
        assert!(candidate.semaphore);
        assert_eq!(digest(&candidate), before);
        assert_eq!(
            candidate.run_local_clocks(GuestTime::from_ticks(start + clear - 1), 3, &mut blocks),
            (stop - clear, None)
        );
        assert_eq!(candidate.pc, 24);
        assert!(!candidate.semaphore);
        assert_eq!(digest(&candidate), digest(&stepped));
    }
}

#[test]
fn local_vector_run_leaves_branch_slot_idle_clock_and_break_on_the_raw_path() {
    let mut candidate = load(&[
        0x1000_0002, // beq r0, r0, 12
        VMUDH,       // taken branch slot
        0x2404_0063, // skipped addiu
        VNOP,
        VNOP,
        VNOP,
        BREAK,
    ]);
    operands(&mut candidate);
    let mut raw = candidate.clone();
    compare(&mut raw, &mut candidate, 30, 2, (2, None));
    assert_eq!((candidate.pc, candidate.resume_pc), (4, Some(12)));
    assert!(candidate.taken_slot);

    compare(&mut raw, &mut candidate, 32, 1, (1, None));
    assert_eq!((candidate.pc, candidate.resume_pc), (12, None));
    assert_eq!(lanes(&candidate, 3), [0xffff_ffeb, 0xffff_ffec]);
    compare(&mut raw, &mut candidate, 33, 2, (2, None));
    assert_eq!(candidate.pc, 12); // The taken-slot bubble consumes tick 35.

    compare(&mut raw, &mut candidate, 35, 5, (5, None));
    assert_eq!(candidate.pc, 24); // The local run issues at 36, 38 and 39.
    assert_eq!(candidate.registers[4], 0);
    compare(&mut raw, &mut candidate, 40, 3, (0, None));
    assert!(!candidate.halted);
    assert!(!candidate.broke);
    for rsp in [&mut raw, &mut candidate] {
        assert_eq!(rsp.cpu_clock_tick(&mut NoLocalDpc), Ok(true));
        assert!(rsp.halted);
        assert!(rsp.broke);
    }
    assert_eq!(digest(&raw), digest(&candidate));
}

#[test]
fn local_vector_run_observes_imem_replacement_and_an_owed_retry() {
    let mut candidate = load(&[
        0x8c01_0000, // 32: lw r1, 0(r0)
        0x0021_1021, // 33: first of two clocks waiting for the late result
        VMUDH,       // 38
        VMADH,       // 39
        UNKNOWN,     // 41: raw refusal with the faulting clock still owed
        BREAK,
    ]);
    operands(&mut candidate);
    let mut raw = candidate.clone();
    compare(&mut raw, &mut candidate, 30, 3, (3, None));
    assert_eq!(candidate.pc, 4);
    assert!(!candidate.pipeline.empty_issues_ready());

    // An intervening CPU mirror write changes the word without canceling the
    // second idle clock at 35. At 36 the vector issues with the paid bit set.
    for rsp in [&mut raw, &mut candidate] {
        assert!(rsp.write_local_word(PhysicalAddress(0x0402_1004), VNOP));
    }
    let exit = ExecutionExit::RspUnsupportedInstruction {
        pc: 16,
        word: UNKNOWN,
    };
    compare(&mut raw, &mut candidate, 33, 20, (8, Some(exit)));
    assert_eq!(candidate.pc, 16);
    assert_eq!(lanes(&candidate, 3), [42, 0xffff_ff88]);
    assert!(candidate.cpu_clock_tick_pending());
    assert!(!candidate.local_clock_ready());

    let mut restored = candidate.clone();
    for rsp in [&mut raw, &mut restored] {
        assert_eq!(rsp.cpu_clock_tick(&mut NoLocalDpc), Err(exit));
        assert_eq!(rsp.pc, 16);
        assert!(rsp.cpu_clock_tick_pending());
        assert!(rsp.write_local_word(PhysicalAddress(0x0402_1010), VSAW_MID));
        assert_eq!(rsp.cpu_clock_tick(&mut NoLocalDpc), Ok(true));
        assert_eq!(rsp.pc, 20);
        assert!(!rsp.cpu_clock_tick_pending());
        assert_eq!(lanes(rsp, 4), [42, 0xffff_ff88]);
    }
    assert_eq!(digest(&raw), digest(&restored));
}

#[test]
fn local_vector_run_reads_live_words_across_imem_wrap() {
    let mut candidate = load(&[VMADH, VSAW_MID, BREAK]);
    operands(&mut candidate);
    assert!(candidate.write_local_word(PhysicalAddress(0x0400_1ffc), VMUDH));
    candidate.pc = 0xffc;
    let mut raw = candidate.clone();
    compare(&mut raw, &mut candidate, 30, 12, (5, None));
    assert_eq!(candidate.pc, 8);
    assert_eq!(lanes(&candidate, 4), [42, 0xffff_ff88]);
}

#[test]
fn replacing_a_refused_load_leaves_no_late_result() {
    const REFUSED_LWL: u32 = 0x8801_0000;
    let mut rsp = load(&[REFUSED_LWL, 0x0021_1021]); // addu r2, r1, r1.
    rsp.registers[1] = 13;
    assert_eq!(
        rsp.cpu_clock_tick(&mut NoLocalDpc),
        Err(ExecutionExit::RspUnsupportedInstruction {
            pc: 0,
            word: REFUSED_LWL,
        })
    );
    assert!(rsp.cpu_clock_tick_pending());
    assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000), 0)); // NOP.
    assert_eq!(rsp.cpu_clock_tick(&mut NoLocalDpc), Ok(true));
    assert_eq!(rsp.pc, 4);
    assert_eq!(rsp.cpu_clock_tick(&mut NoLocalDpc), Ok(true));
    assert_eq!(rsp.pc, 8);
    assert_eq!(rsp.registers[2], 26);
}

#[test]
fn local_vector_run_commits_partial_pipeline_history_after_a_paid_wait() {
    use crate::rsp_pipeline::Pipeline;

    let mut entry = Pipeline::default();
    entry = entry.prepare(0x8c01_0000, false).unwrap(); // lw r1, 0(r0)
    assert!(entry.prepare(VNOP, false).is_some()); // Marks the interlock paid.
    assert!(!entry.is_idle());
    for issued in 0..=4 {
        let mut raw = entry.clone();
        let mut candidate = entry.clone();
        for _ in 0..issued {
            raw = raw.prepare(VNOP, false).unwrap();
        }
        candidate.commit_empty_issues(issued);
        assert_eq!(candidate, raw);
        assert_eq!(candidate.is_idle(), issued >= 3);
    }
}
