// SPDX-License-Identifier: GPL-3.0-or-later

//! Live IMEM and deliberately unaligned banks, as in the interpreter tests.

use super::{Burst, Error, Slot, imem, machine};
use pinch64_hybrid::rsp::{Prepared, Report};

const BREAK: u32 = 0x0000_000d;

fn prepare(b: &Burst<'_>, entries: &[u16]) -> Prepared {
    Prepared::compile(b.memory[4096..].try_into().unwrap(), entries).unwrap()
}

fn ran(retired: u32, region_words: u32) -> Result<Report, Error> {
    Ok(Report {
        retired,
        region_words,
    })
}

fn same(a: &Burst<'_>, b: &Burst<'_>) {
    assert_eq!((a.pc, a.slot), (b.pc, b.slot));
    assert_eq!(a.registers, b.registers);
    assert_eq!(a.vectors, b.vectors);
    assert_eq!(a.accumulator, b.accumulator);
    assert_eq!((a.vco, a.vcc, a.vce), (b.vco, b.vcc, b.vce));
    assert_eq!(
        (a.pending_high, a.output_high),
        (b.pending_high, b.output_high)
    );
    assert_eq!(a.cop0, b.cop0);
    if let Some(i) = a
        .memory
        .iter()
        .zip(b.memory.iter())
        .position(|(a, b)| a != b)
    {
        panic!("SP byte {i:#x} differs");
    }
}

// Use the same image, initial DMEM and word limit in each run. The
// reference test separately checks the final state through SP readback.
pub(super) fn each_budget(b: &mut Burst<'_>, count: u32, label: u32) {
    let code = prepare(b, &[0]);
    for limit in 0..=count {
        machine(|full| {
            full.memory.copy_from_slice(b.memory);
            assert_eq!(full.run(limit), Ok(limit), "case {label:#x}");
            machine(|prepared| {
                prepared.memory.copy_from_slice(b.memory);
                let report = prepared.run_prepared(limit, &code).unwrap();
                assert_eq!(report.retired, limit, "case {label:#x}");
                assert!(report.region_words <= limit);
                same(prepared, full);
            });
        });
    }
    assert_eq!(
        b.run_prepared(count + 1, &code),
        ran(count, count),
        "case {label:#x}"
    );
}

#[test]
fn a_loop_spends_whole_blocks_and_interprets_each_short_tail() {
    let guest = [
        0x2421_0001, // ADDIU r1,r1,1
        0x1422_fffe, // BNE r1,r2,loop
        0x2463_0005, // ADDIU r3,r3,5
        0xac03_ffff, // SW r3,-1(zero)
        BREAK,
    ];
    let code = machine(|b| {
        imem(b, 0, &guest);
        prepare(b, &[0])
    });
    for words in (0..=23).chain([u32::MAX]) {
        machine(|b| {
            imem(b, 0, &guest);
            b.registers[2] = 7;
            let total = words.min(22);
            let generated = if words >= 22 { 22 } else { words / 3 * 3 };
            assert_eq!(b.run_prepared(words, &code), ran(total, generated));
            assert_eq!(b.registers[1], total.min(21).div_ceil(3));
            assert_eq!(b.registers[3], total / 3 * 5);
            if total == 22 {
                assert_eq!((b.pc, b.memory[2]), (16, 35));
            }
            machine(|c| {
                imem(c, 0, &guest);
                c.registers[2] = 7;
                assert_eq!(c.run(words), Ok(total));
                same(b, c);
            });
        });
    }
}

#[test]
fn register_jumps_use_the_old_target_and_preserve_a_refused_slot() {
    let guest = [
        0x0020_0809, // JALR r1,r1
        0x4004_1000, // MFC0 r4,SP_RD_LEN
        0x2404_dead,
        BREAK,
        0x2425_ffff, // ADDIU r5,r1,-1
        BREAK,
    ];
    let code = machine(|b| {
        imem(b, 0, &guest);
        prepare(b, &[16, 0, 16])
    });
    for read in [None, Some(0x81)] {
        for words in (0..=5).chain([u32::MAX]) {
            machine(|b| {
                imem(b, 0, &guest);
                b.registers[1] = 0x2013;
                b.cop0[2] = read;
                let total = words.min(if read.is_some() { 3 } else { 1 });
                // A budget of one runs just the jump in the interpreter.
                assert_eq!(
                    b.run_prepared(words, &code),
                    ran(total, if words < 2 { 0 } else { total })
                );
                machine(|c| {
                    imem(c, 0, &guest);
                    c.registers[1] = 0x2013;
                    c.cop0[2] = read;
                    assert_eq!(c.run(words), Ok(total));
                    same(b, c);
                });
                if total == 1 {
                    assert_eq!(
                        (b.pc, b.slot),
                        (
                            4,
                            Some(Slot {
                                resume: 16,
                                taken: true
                            })
                        )
                    );
                    assert_eq!(&b.registers[1..=5], &[8, 0, 0, 0, 0]);
                    b.cop0[2] = Some(0x81);
                    assert_eq!(b.run_prepared(10, &code), ran(2, 0));
                }
                if total == 1 || total == 3 {
                    assert_eq!((b.pc, b.slot), (20, None));
                    assert_eq!(&b.registers[4..=5], &[0x81, 7]);
                }
            });
        }
    }
}

#[test]
fn each_poll_uses_the_current_sp_input_or_leaves_the_read_pending() {
    machine(|b| {
        imem(
            b,
            0,
            &[
                0x4001_2000, // MFC0 r1, SP_STATUS
                0x1420_fffe, // BNE r1,zero,loop
                0x2442_0001, // ADDIU r2,r2,1
                0x4000_0000, // MFC0 zero, SP_MEM_ADDR
                0x4003_3800, // MFC0 r3, SP_SEMAPHORE (never a stable input)
                0x2403_dead,
                BREAK,
            ],
        );
        let code = prepare(b, &[0, 12, 16]);
        b.cop0[4] = Some(0x8000_0001);
        assert_eq!(b.run_prepared(12, &code), ran(12, 12));
        assert_eq!((b.pc, b.registers[1], b.registers[2]), (0, 0x8000_0001, 4));
        b.cop0[4] = None;
        assert_eq!(b.run_prepared(10, &code), ran(0, 0));
        assert_eq!((b.pc, b.registers[2]), (0, 4));
        b.cop0[4] = Some(0);
        assert_eq!(b.run_prepared(10, &code), ran(3, 3));
        assert_eq!((b.pc, b.registers[1], b.registers[2]), (12, 0, 5));
        b.cop0[0] = Some(u32::MAX);
        assert_eq!(b.run_prepared(10, &code), ran(1, 1));
        assert_eq!(b.run_prepared(10, &code), ran(0, 0));
        assert_eq!((b.pc, b.registers[0], b.registers[3]), (16, 0, 0));
    });
}

#[test]
fn pending_slots_and_changed_imem_cannot_enter_stale_code() {
    machine(|b| {
        b.pc = 0xffc;
        imem(b, 0xffc, &[0x0c00_0002]); // JAL 8 wraps link to 4
        imem(b, 0, &[0x27e2_ffff, BREAK, 0x2403_002a, BREAK]);
        let code = prepare(b, &[0xffc, 0, 8]);
        let saved = *b.memory;
        assert_eq!(b.run_prepared(1, &code), ran(1, 0));
        assert_eq!(
            (b.pc, b.slot, b.registers[31]),
            (
                0,
                Some(Slot {
                    resume: 8,
                    taken: true
                }),
                4
            )
        );
        assert_eq!(b.run_prepared(2, &code), ran(2, 0));
        assert_eq!((b.pc, b.registers[2], b.registers[3]), (12, 3, 42));

        // Keep the same entry and slot but change only the target.
        b.pc = 0xffc;
        imem(b, 8, &[0x2403_0011]);
        assert_eq!(b.run_prepared(8, &code), ran(3, 0));
        assert_eq!((b.pc, b.registers[3]), (12, 17));
        // A restored image matches once more. DMEM is live data.
        *b.memory = saved;
        b.memory[3] = 0x81;
        b.pc = 0xffc;
        assert_eq!(b.run_prepared(8, &code), ran(3, 3));
        assert_eq!((b.pc, b.registers[3], b.memory[3]), (12, 42, 0x81));
    });
}

#[test]
fn a_call_with_an_uncovered_slot_keeps_the_original_decision_and_link() {
    for (input, taken, resume) in [(0x8000_0000, true, 16), (0, false, 8)] {
        for slot in [
            0x4001_2000, // MFC0 with unknown SP_STATUS
            0x4001_3800, // SP_SEMAPHORE
            0x4081_2000, // MTC0
            0x0800_0000, // another transfer in the slot
            0x0020_0800, // malformed SLL
            BREAK,
        ] {
            machine(|b| {
                imem(b, 0, &[0x07f0_0003, slot, BREAK, BREAK, BREAK]); // BLTZAL r31
                let code = prepare(b, &[0]);
                b.registers[31] = input;
                assert_eq!(b.run_prepared(10, &code), ran(1, 1));
                assert_eq!((b.pc, b.slot), (4, Some(Slot { resume, taken })));
                assert_eq!((b.registers[31], b.registers[1]), (8, 0));
                assert_eq!(b.run_prepared(10, &code), ran(0, 0));
                imem(b, 4, &[0x27e1_ffff]); // ADDIU r1,r31,-1
                assert_eq!(b.run_prepared(10, &code), ran(1, 0));
                assert_eq!((b.pc, b.slot, b.registers[1]), (resume, None, 7));
            });
        }
    }
}

#[test]
fn a_mid_block_device_exit_publishes_only_the_retired_prefix() {
    machine(|b| {
        imem(
            b,
            0,
            &[
                0x2401_ffff, // ADDIU r1,zero,-1
                0x48c1_1800, // CTC2 r1,VCE alias
                0x48c1_0000, // CTC2 r1,VCO
                0x4842_0000, // CFC2 r2,VCO
                0x4a00_00d0, // VADD v3,v0,v0 consumes one carry per lane
                0x4004_0000, // unknown SP_MEM_ADDR
                0x48c0_1000, // clear VCE
                0x2402_dead,
                BREAK,
            ],
        );
        let code = prepare(b, &[0]);
        assert_eq!(b.run_prepared(u32::MAX, &code), ran(5, 5));
        assert_eq!((b.pc, b.slot, b.registers[2]), (20, None, u32::MAX));
        assert_eq!((b.vco, b.vce), (0, 0xff));
        assert_eq!(b.vectors[3], [1; 8]);
        assert_eq!(b.accumulator[2], [1; 8]);
        b.cop0[0] = Some(0x80);
        // This interior PC is not an entry. Finish in the interpreter.
        assert_eq!(b.run_prepared(u32::MAX, &code), ran(3, 0));
        assert_eq!((b.pc, b.vce, b.registers[4]), (32, 0, 0x80));
        assert_eq!(b.registers[2], 0xffff_dead);
    });
}

#[test]
fn malformed_entries_and_invalid_state_do_no_work() {
    machine(|b| {
        imem(b, 0, &[0x2401_0042, BREAK]);
        let image = (&b.memory[4096..]).try_into().unwrap();
        for bad in [&[][..], &[1], &[0, 0xffe], &[0x1000], &[0xfffc]] {
            assert!(Prepared::compile(image, bad).is_err());
        }
        let code = prepare(b, &[0]);
        for (pc, slot, zero) in [
            (2, None, 0),
            (0x1000, None, 0),
            (
                0,
                Some(Slot {
                    resume: 0x1000,
                    taken: true,
                }),
                0,
            ),
            (0, None, 1),
        ] {
            b.pc = pc;
            b.slot = slot;
            b.registers[0] = zero;
            for limit in [0, 2] {
                assert_eq!(b.run_prepared(limit, &code), Err(Error::InvalidState));
                assert_eq!(
                    (b.pc, b.slot, b.registers[0], b.registers[1]),
                    (pc, slot, zero, 0)
                );
            }
        }
    });
}

#[test]
fn an_entry_in_a_slot_also_runs_outside_the_call() {
    machine(|b| {
        imem(
            b,
            0,
            &[
                0x0c00_0004, // JAL 16
                0x27e1_0001, // ADDIU r1,r31,1
                0x2422_0002, // ADDIU r2,r1,2
                BREAK,
                0x2423_0003, // ADDIU r3,r1,3
                BREAK,
            ],
        );
        let code = prepare(b, &[0, 4, 8]);
        assert_eq!(b.run_prepared(3, &code), ran(3, 3));
        assert_eq!((b.pc, b.slot, b.registers[31]), (20, None, 8));
        assert_eq!(&b.registers[1..=3], &[9, 0, 12]);
        b.pc = 4;
        b.registers[31] = 20;
        assert_eq!(b.run_prepared(1, &code), ran(1, 1));
        assert_eq!((b.pc, b.slot, b.registers[1]), (8, None, 21));
        assert_eq!(b.run_prepared(10, &code), ran(1, 1));
        assert_eq!((b.pc, b.registers[2]), (12, 23));
    });
}
