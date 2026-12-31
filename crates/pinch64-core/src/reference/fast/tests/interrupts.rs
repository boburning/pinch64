// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

const IP2: u32 = 1 << 10;

#[test]
fn status_cannot_hide_an_earlier_break() {
    // Interrupt on BREAK. The first RSP word takes three half ticks.
    for tick in [1, 2, 20] {
        for after in [IE, IP2, IE | IP2 | EXL] {
            let mut m = at_a_word(MTC0_STATUS | 8 << 16, IE | IP2);
            m.set_engine(Engine::Fast);
            m.cpu.gpr[8] = after.into();
            start_break(&mut m, tick);
            let report = m.run(request(1));
            if tick == 1 {
                assert_eq!(report.exit, ExecutionExit::BudgetExhausted);
                assert_eq!(m.cop0.as_ref().unwrap().status, after);
            } else {
                assert_eq!(
                    report.exit,
                    ExecutionExit::InterruptDelivered,
                    "{tick} {after:x}"
                );
                assert_eq!(m.cop0.as_ref().unwrap().epc.0, CODE as i32 as u64);
                assert!(m.rcp_interrupt_requested());
            }
        }
    }
}

fn request(instruction_budget: u64) -> RunRequest {
    RunRequest {
        instruction_budget,
        stop_at: None,
        event_at: None,
    }
}

// VR4300 manual, Status/Cause and Count/Compare. N64brew MI interrupt
// mask and source registers. Even while masked, the source stays latched.
// One tested event, one handler, no request left after acknowledgement.
// The handler records the source before and after the ack.
#[test]
fn completion_across_masks() {
    let mut rng = Rng(0x2619_0004);
    // SP, DP, PI, SI, AI, VI, Count/Compare
    for source in [1u32, 32, 16, 2, 4, 8, 0] {
        for delay in [0, rng.below(24), 32 + rng.below(48), 256] {
            let padding = rng.below(16);
            for engine in [Engine::Exact, Engine::Fast] {
                eprintln!("{engine:?} source {source} delay {delay} padding {padding}");
                let mut m = snapshot::console_with(engine, vec![0; 4096]);
                let timer = source == 0;
                let line = if timer { 1 << 15 } else { IP2 };
                m.cop0.as_mut().unwrap().status = IE | line;
                let mut words = Vec::new();
                let ack = start(&mut m, &mut words, source, line, padding);
                words.extend(vec![0; delay as usize]);
                let mask_pc = CODE + 4 * words.len() as u32;
                let cpu_mask = timer || matches!(delay, 0 | 256);
                words.push(if cpu_mask {
                    MTC0_STATUS
                } else {
                    i(43, 8, 9, 12)
                });
                words.extend(vec![0; padding as usize]);
                let unmask_pc = CODE + 4 * words.len() as u32;
                words.extend([
                    if cpu_mask {
                        MTC0_STATUS | 11 << 16
                    } else {
                        i(43, 8, 10, 12)
                    },
                    0,
                    0,
                    i(ADDIU, 0, 21, 1),
                    i(4, 0, 0, 0xffff),
                    0,
                ]);
                write(&mut m.ram, CODE, &words);
                write(
                    &mut m.ram,
                    0x180,
                    &[
                        0x4010_6800,
                        i(35, 8, 17, 8),
                        ack,
                        i(35, 8, 18, 8),
                        0x4013_6800,
                        i(ADDIU, 20, 20, 1),
                        0x4200_0018,
                    ],
                );
                assert_eq!(
                    m.run(request(10000)).exit,
                    ExecutionExit::InterruptDelivered
                );
                assert_eq!(m.engine(), engine);
                // Entry may move relative to the mask, but never into
                // the masked interval, including before the unmask retires.
                let epc = m.cop0.as_ref().unwrap().epc.0 as u32;
                assert!(epc <= mask_pc || epc > unmask_pc, "EPC {epc:x}");
                assert_eq!(m.run(request(10000)).exit, ExecutionExit::BudgetExhausted);
                let regs = m.cpu.gpr;
                assert_eq!(regs[16] as u32 & 0xff00, line);
                assert_eq!(regs[17], u64::from(source));
                assert_eq!(regs[18], 0);
                // BD can remain set if interrupted in the idle branch slot.
                assert_eq!(regs[19] & 0xff00, 0);
                assert_eq!(&regs[20..22], &[1, 1]);
            }
        }
    }
}

fn start_break(m: &mut Machine, tick: u64) {
    let mut rsp = crate::rsp::Rsp::default();
    rsp.enable_cpu_clock();
    assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000), 13));
    assert!(rsp.write_reg(crate::rsp::Rsp::SP_STATUS, 0x10d));
    m.rsp = Some(rsp);
    m.cpu.time = crate::GuestTime::from_ticks(tick);
}

// Accu64 SYE1: unmasking an already pending MI.SP with MTC0 permits
// one more instruction. ERET admits it immediately.
#[test]
fn opening_ip2_sees_a_pending_break() {
    for eret in [false, true] {
        let word = if eret {
            Cop0::ERET
        } else {
            MTC0_STATUS | 8 << 16
        };
        let mut m = at_a_word(word, if eret { IE | IP2 | EXL } else { IE });
        m.set_engine(Engine::Fast);
        m.cop0.as_mut().unwrap().epc = VirtualAddress(CODE as i32 as u64 + 4);
        m.cpu.gpr[8] = (IE | IP2).into();
        start_break(&mut m, 20);
        assert_eq!(m.run(request(4)).exit, ExecutionExit::InterruptDelivered);
        let offset = if eret { 4 } else { 8 };
        assert_eq!(m.cop0.as_ref().unwrap().epc.0, CODE as i32 as u64 + offset);
    }
}

#[test]
fn unrelated_status_changes_leave_the_rsp_behind() {
    for (before, after, masked) in [
        (IE | IP2, IE | IP2 | PENDING << 1, false),
        (IP2, 0, false),
        (IE | IP2, IE, true),
    ] {
        let mut m = at_a_word(MTC0_STATUS | 8 << 16, before);
        m.set_engine(Engine::Fast);
        m.cpu.gpr[8] = after.into();
        start_break(&mut m, 20);
        if masked {
            m.mi = Some(Default::default());
        }
        assert_eq!(m.run(request(1)).exit, ExecutionExit::BudgetExhausted);
        assert_eq!(m.fast_state().rsp_time, 0);
        assert_eq!(m.cop0.as_ref().unwrap().status, after);
    }
}

// Emit the work and return the handler's acknowledgement instruction.
fn start(m: &mut Machine, words: &mut Vec<u32>, source: u32, line: u32, padding: u32) -> u32 {
    let gpr = &mut m.cpu.gpr;
    gpr[8] = 0xffff_ffff_a430_0000;
    gpr[9] = u64::from(source * source); // clear mask bit 2*n
    gpr[10] = gpr[9] * 2;
    gpr[11] = (IE | line).into();
    words.push(i(43, 8, 10, 12));
    match source {
        1 | 32 => {
            let rsp = m.rsp.as_mut().unwrap();
            rsp.enable_cpu_clock();
            m.ram[0x1000] = 0x29; // SyncFull
            let mut task = vec![0; padding as usize];
            if source == 32 {
                task.extend([
                    i(ADDIU, 0, 1, 0x1000),
                    i(ADDIU, 0, 2, 0x1008),
                    0x4081_4000,
                    0x4082_4800,
                ]); // DPC_START, END
            }
            task.push(13);
            for (at, word) in (0x0400_1000..).step_by(4).zip(task) {
                assert!(rsp.write_local_word(PhysicalAddress(at), word));
            }
            gpr[12] = 0xffff_ffff_a404_0000;
            gpr[13] = if source == 1 { 0x10d } else { 5 };
            words.push(i(43, 12, 13, 16));
            if source == 1 {
                gpr[14] = 8;
                i(43, 12, 14, 16)
            } else {
                gpr[14] = 0x800;
                i(43, 8, 14, 0)
            }
        }
        2 => {
            gpr[12] = 0xffff_ffff_a480_0000;
            gpr[13] = 0x1fc0_07c0;
            words.extend([i(43, 12, 0, 0), i(43, 12, 13, 16)]);
            i(43, 12, 0, 24)
        }
        4 => {
            // Acknowledge the first buffer start with MI masked.
            // Test the queued buffer taking over.
            gpr[12] = 0xffff_ffff_a450_0000;
            gpr[13] = 1103;
            gpr[14] = 8;
            gpr[15] = 1;
            words.extend([
                i(43, 8, 9, 12),
                i(43, 12, 13, 16),
                i(43, 12, 14, 4),
                i(43, 12, 0, 12),
                i(43, 12, 14, 4),
                i(43, 8, 10, 12),
                i(43, 12, 15, 8),
            ]);
            i(43, 12, 0, 12)
        }
        8 => {
            // One line interrupt, with the next field beyond the run.
            gpr[12] = 0xffff_ffff_a440_0000;
            gpr[13] = 1023;
            gpr[14] = 399;
            gpr[15] = 2;
            words.extend([
                i(43, 12, 13, 24),
                i(43, 12, 14, 28),
                i(43, 12, 15, 12),
                i(43, 12, 15, 0),
            ]);
            i(43, 12, 0, 16)
        }
        16 => {
            gpr[12] = 0xffff_ffff_a460_0000;
            gpr[13] = 0x1000_0000;
            gpr[14] = 2;
            gpr[15] = u64::from(8 * (1 + padding) - 1);
            words.extend([i(43, 12, 0, 0), i(43, 12, 13, 4), i(43, 12, 15, 12)]);
            i(43, 12, 14, 16)
        }
        _ => {
            // Sample Count and arm Compare. Ack by moving Compare far away.
            gpr[14] = 0x7000_0000;
            words.extend([0x400d_4800, 0, i(ADDIU, 13, 13, 100 + padding), 0x408d_5800]);
            0x408e_5800
        }
    }
}

#[test]
fn drawing_on_the_last_rsp_word_preserves_interrupt_entry() {
    for defer in [false, true] {
        let mut m = at_a_word(MTC0_STATUS, IE | IP2);
        m.set_engine(Engine::Fast);
        m.dp = Some(Default::default());
        assert!(m.set_rdp_output(crate::RdpOutput::Host));
        m.set_rdp_deferral(defer);
        let commands = [
            0x3f10_000f_0000_2000u64, // color at 0x2000
            0x2d00_0000_0004_0010,
            0x2f30_0000_0000_0000,
            0x3605_0028_0000_0000, // fill
        ];
        for (dest, command) in m.ram.as_chunks_mut::<8>().0.iter_mut().zip(commands) {
            *dest = command.to_be_bytes();
        }
        let mut rsp = crate::rsp::Rsp::default();
        rsp.enable_cpu_clock();
        let task = [
            i(ADDIU, 0, 1, 16),
            0x4081_2000, // SET_INTR
            i(ADDIU, 0, 2, 32),
            0x4082_4800, // DPC_END
        ];
        for (at, word) in (0x0400_1000..).step_by(4).zip(task) {
            assert!(rsp.write_local_word(PhysicalAddress(at), word));
        }
        assert!(rsp.write_reg(crate::rsp::Rsp::SP_STATUS, 5));
        m.rsp = Some(rsp);
        m.cpu.time = crate::GuestTime::from_ticks(6);
        if !defer {
            assert_eq!(m.run(request(1)).exit, ExecutionExit::RdpOutputPending);
            assert_eq!(m.fast_state().rsp_time, 12);
            m.complete_rdp(&[]).unwrap();
        }
        assert_eq!(m.run(request(1)).exit, ExecutionExit::InterruptDelivered);
        assert_eq!(m.cop0.as_ref().unwrap().epc.0, CODE as i32 as u64);
    }
}
