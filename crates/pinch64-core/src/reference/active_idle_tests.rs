// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::{GuestTime, RdpOutput, rsp::Rsp};

const BRANCH_PHYSICAL: PhysicalAddress = PhysicalAddress(0x1000);
const BRANCH: VirtualAddress = VirtualAddress(0xffff_ffff_8000_1000);
const SLOT: VirtualAddress = VirtualAddress(BRANCH.0 + 4);

fn run(machine: &mut Machine, budget: u64) -> RunReport {
    machine.run(RunRequest {
        stop_at: None,
        instruction_budget: budget,
        event_at: None,
    })
}

fn setup(slot: u32, microcode: &[u32]) -> Machine {
    let program: Vec<_> = [IDLE_BRANCH, slot]
        .into_iter()
        .flat_map(u32::to_be_bytes)
        .collect();
    let mut machine = Machine::load_kernel_test_program(BRANCH_PHYSICAL, BRANCH, &program).unwrap();
    machine.cop0.as_mut().unwrap().config |= 1; // Cached KSEG0.
    assert_eq!(run(&mut machine, 2).retired, 2);
    assert_eq!(machine.cpu.pc, BRANCH);
    let mut rsp = Rsp::default();
    rsp.enable_cpu_clock();
    for (index, word) in microcode.iter().copied().enumerate() {
        assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000 + 4 * index as u32), word));
    }
    machine.rsp = Some(rsp);
    machine
}

fn start_rsp(machine: &mut Machine, flags: u32) {
    assert!(
        machine
            .rsp
            .as_mut()
            .unwrap()
            .write_reg(PhysicalAddress(0x0404_0010), 1 | flags)
    );
}

fn variants(snapshot: &crate::Snapshot) -> [Machine; 2] {
    let mut control = Machine::new(BRANCH);
    control.restore(snapshot);
    let mut candidate = Machine::new(BRANCH);
    candidate.restore(snapshot);
    candidate.enable_active_rsp_idle();
    [control, candidate]
}

#[test]
fn active_idle_resumes_odd_budget_and_live_dma_from_a_snapshot() {
    let mut machine = setup(0, &[IDLE_BRANCH, 0]);
    let rsp = machine.rsp.as_mut().unwrap();
    // DMA patches the RDRAM backing the idle loop. The already filled CPU
    // instruction cache keeps the old branch and NOP until invalidation.
    let patched = 0x2402_0037; // addiu v0, zero, 55
    assert!(rsp.write_local_word(PhysicalAddress(0x0400_0000), patched));
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0000), 0));
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0004), BRANCH_PHYSICAL.0));
    assert!(rsp.write_reg(PhysicalAddress(0x0404_000c), 0x0fff));
    start_rsp(&mut machine, 0);
    let start = machine.snapshot();
    let [mut control, mut candidate] = variants(&start);

    for m in [&mut control, &mut candidate] {
        assert_eq!(
            run(m, 33),
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: 33,
            }
        );
        assert_eq!(m.cpu.pc, SLOT);
        assert_eq!(
            m.cpu.delay_slot,
            Some(DelaySlot {
                branch_pc: BRANCH,
                resume_pc: BRANCH,
            })
        );
        assert_eq!(m.observe_word(BRANCH_PHYSICAL), Some(patched));
        assert_eq!(m.cpu.register(2), Some(0));
        assert!(m.rsp.as_ref().unwrap().dma_active());
    }
    assert!(candidate.active_rsp_idle_retired() > 0);
    assert_eq!(candidate.state_digest(), control.state_digest());
    let [mut control, mut candidate] = variants(&candidate.snapshot());
    let at = GuestTime::from_ticks(candidate.cpu.time.ticks() + 7);
    for m in [&mut control, &mut candidate] {
        assert_eq!(
            m.run(RunRequest {
                stop_at: None,
                instruction_budget: 32,
                event_at: Some(at),
            }),
            RunReport {
                exit: ExecutionExit::EventDue { at },
                retired: 7,
            }
        );
        assert_eq!(m.cpu.pc, BRANCH);
        assert!(m.cpu.delay_slot.is_none());
        assert!(m.rsp.as_ref().unwrap().dma_active());
    }
    assert_eq!(candidate.state_digest(), control.state_digest());
    assert_eq!(
        candidate.run(RunRequest {
            stop_at: Some(SLOT),
            instruction_budget: 200,
            event_at: None,
        }),
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: 1,
        }
    );
}

#[test]
fn active_idle_leaves_interrupt_entry_at_the_real_branch_phase() {
    let mut phases = [false; 2];
    for nops in 9..12 {
        let mut microcode = vec![0; nops];
        microcode.push(0x0000_000d); // break
        let mut machine = setup(0, &microcode);
        let mi = machine.mi.get_or_insert_with(Default::default);
        assert!(mi.write_word(PhysicalAddress(0x0430_000c), 2)); // Unmask SP.
        machine.cop0.as_mut().unwrap().status = 0x0401; // IE and IM2.
        start_rsp(&mut machine, 0x100); // Set interrupt on BREAK.
        let start_tick = machine.cpu.time.ticks();
        let break_tick = (start_tick + 1..)
            .filter(|tick| tick % 3 != 1)
            .nth(nops)
            .unwrap();
        let from_branch = break_tick - start_tick;
        phases[(from_branch & 1) as usize] = true;
        let [mut control, mut candidate] = variants(&machine.snapshot());
        for m in [&mut control, &mut candidate] {
            assert_eq!(
                run(m, 200),
                RunReport {
                    exit: ExecutionExit::InterruptDelivered,
                    retired: from_branch,
                }
            );
            let cop0 = m.cop0.as_ref().unwrap();
            assert_eq!(cop0.epc, BRANCH);
            assert_eq!(cop0.cause >> 31, (from_branch & 1) as u32);
            assert_eq!(m.cpu.time.ticks(), break_tick);
            assert!(m.rsp.as_ref().unwrap().interrupt_pending());
        }
        assert!(candidate.active_rsp_idle_retired() > 0);
        assert_eq!(candidate.state_digest(), control.state_digest());
    }
    assert_eq!(phases, [true, true]);
}

#[test]
fn active_idle_yields_at_rsp_draw_publication() {
    let mut microcode = vec![0; 10];
    microcode.extend([
        0x2401_0002,
        0x4081_5800, // DPC_STATUS SET_XBUS.
        0x4080_4000, // DPC_START zero.
        0x2401_0010,
        0x4081_4800, // DPC_END 16.
    ]);
    let mut machine = setup(0, &microcode);
    machine.dp = Some(Default::default());
    assert!(machine.set_rdp_output(RdpOutput::Host));
    let rsp = machine.rsp.as_mut().unwrap();
    let commands = [[0x3605_0028, 0], [0x2900_0000, 0]]; // Draw, then SyncFull.
    for (index, word) in commands.into_iter().flatten().enumerate() {
        assert!(rsp.write_local_word(PhysicalAddress(0x0400_0000 + 4 * index as u32), word));
    }
    start_rsp(&mut machine, 0);
    let [mut control, mut candidate] = variants(&machine.snapshot());
    let expected = run(&mut control, 200);
    assert_eq!(expected.exit, ExecutionExit::RdpOutputPending);
    assert_eq!(run(&mut candidate, 200), expected);
    assert!(candidate.active_rsp_idle_retired() > 0);
    assert_eq!(candidate.state_digest(), control.state_digest());
    assert!(candidate.dp.as_ref().unwrap().interrupt_pending());
    let capture = candidate.take_rdp_commands().unwrap();
    assert!(!capture.incomplete);
    assert_eq!(capture.commands, commands.map(Box::<[u32]>::from));
    assert_eq!(run(&mut candidate, 200).retired, 0);
}

#[test]
fn active_idle_declines_a_real_delay_slot_effect() {
    let mut machine = setup(0x2442_0001, &[IDLE_BRANCH, 0]); // addiu v0, v0, 1
    start_rsp(&mut machine, 0);
    let [mut control, mut candidate] = variants(&machine.snapshot());
    assert_eq!(run(&mut control, 20), run(&mut candidate, 20));
    assert_eq!(candidate.state_digest(), control.state_digest());
    assert_eq!(candidate.cpu.register(2), Some(11));
    assert_eq!(candidate.active_rsp_idle_retired(), 0);
}
