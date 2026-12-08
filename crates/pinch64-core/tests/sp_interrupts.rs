// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    CartridgeImage, ExecutionExit, Machine, RspExit, RspRunReport, RunReport, RunRequest,
    VirtualAddress,
};

const ENTRY: u64 = 0xffff_ffff_b000_1000;

fn fixture(words: &[u32]) -> Machine {
    let mut image = vec![0; 0x1000];
    image[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    image.extend(words.iter().flat_map(|word| word.to_be_bytes()));
    Machine::load_cartridge_test_program(
        CartridgeImage::from_bytes(image).unwrap(),
        VirtualAddress(ENTRY),
    )
    .unwrap()
}

fn run(machine: &mut Machine, instructions: u64) -> RunReport {
    machine.run(RunRequest {
        stop_at: None,
        instruction_budget: instructions,
        event_at: None,
    })
}

fn retire(machine: &mut Machine, instructions: usize) {
    assert_eq!(
        run(machine, instructions as u64),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: instructions as u64
        }
    );
}

#[test]
fn sp_interrupt_commands_feed_mi_without_bypassing_the_mask() {
    // RSP Interface rev. 5376 and MI rev. 5753: SP is MI source zero.
    // Status commands are pairs; setting and clearing in the same write
    // leaves the existing latch unchanged, as in the pinned ares comparator.
    let words = [
        0x3c08_a404, // t0 = SP registers
        0x3c09_a430, // t1 = MI registers
        0x240a_0010, // SET_INTR
        0xad0a_0010,
        0x8d2b_0008, // MI_INTR sees SP even while masked
        0x400c_6800, // mfc0 t4, Cause: no IP2 yet
        0x240a_0018, // paired SET_INTR | CLR_INTR is inert
        0xad0a_0010,
        0x8d2d_0008,
        0x240a_0002, // unmask the existing level
        0xad2a_000c,
        0x400e_6800, // mfc0 t6, Cause: IP2 now high
        0x240a_0008, // CLR_INTR
        0xad0a_0010,
        0x8d2f_0008,
        0x400b_6800, // mfc0 t3, Cause: IP2 low
        0x240a_0018, // paired command also preserves cleared state
        0xad0a_0010,
        0x8d30_0008,
    ];
    let mut machine = fixture(&words);
    retire(&mut machine, 6);
    let saved = machine.snapshot();
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(11), Some(1));
    assert_eq!(cpu.register(12), Some(0));
    let mut finished = None;
    for _ in 0..2 {
        retire(&mut machine, words.len() - 6);
        let cpu = machine.observe_cpu();
        for (reg, value) in [(11, 0), (13, 1), (14, 0x400), (15, 0), (16, 0)] {
            assert_eq!(cpu.register(reg), Some(value), "r{reg}");
        }
        let end = machine.state_digest();
        assert_eq!(*finished.get_or_insert(end), end);
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&saved);
    }
}

#[test]
fn break_enable_and_latched_interrupt_survive_independent_runners_and_restore() {
    let upload = [
        0x3c08_a404, // t0 = SP registers
        0x3c09_a430, // t1 = MI registers
        0x3c0a_a400, // t2 = SP memory
        0x240b_000d,
        0xad4b_1000, // IMEM[0] = BREAK
        0x240b_0001,
        0xad0b_0010, // release halt, no InterruptOnBreak
    ];
    let arm = [
        0x8d2c_0008, // MI_INTR: BREAK without enable raised nothing
        0x8d0d_0010, // HALT | BROKE
        0x3c0b_a408,
        0xad60_0000, // SP_PC = 0
        0x240b_0105, // CLR_HALT | CLR_BROKE | SET_INTR_BREAK
        0xad0b_0010,
    ];
    let observe = [
        0x8d2e_0008, // MI_INTR: SP now pending
        0x8d0f_0010, // HALT | BROKE | INTR_BREAK
        0x240b_0084, // CLR_BROKE | CLR_INTR_BREAK, no acknowledgment
        0xad0b_0010,
        0x8d30_0008, // MI_INTR: SP still pending
        0x8d11_0010, // HALT only
        0x240b_0002,
        0xad2b_000c, // set MI mask for SP
        0x240b_0401, // Status.IM2 | IE
        0x408b_6000, // mtc0 t3, Status
    ];
    let mut machine = fixture(&[upload.as_slice(), &arm, &observe, &[0x2412_002a]].concat());
    let broke = Some(RspRunReport {
        exit: RspExit::Break,
        retired: 1,
    });
    retire(&mut machine, upload.len());
    assert_eq!(machine.run_rsp(1), broke);
    retire(&mut machine, arm.len());
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(12), Some(0));
    assert_eq!(cpu.register(13), Some(3));
    let armed = machine.snapshot();
    let mut finished = None;
    for _ in 0..2 {
        assert_eq!(machine.run_rsp(1), broke);
        assert_eq!(
            machine.observe_cpu().time.retired(),
            (upload.len() + arm.len()) as u64
        );
        retire(&mut machine, observe.len());
        let before_interrupt = machine.observe_cpu();
        for (reg, value) in [(14, 1), (15, 0x43), (16, 1), (17, 1)] {
            assert_eq!(before_interrupt.register(reg), Some(value), "r{reg}");
        }
        assert_eq!(
            run(&mut machine, 1),
            RunReport {
                exit: ExecutionExit::InterruptDelivered,
                retired: 0
            }
        );
        let delivered = machine.observe_cpu();
        assert_eq!(delivered.pc, VirtualAddress(0xffff_ffff_8000_0180));
        assert_eq!(delivered.time, before_interrupt.time);
        assert_eq!(delivered.register(18), Some(0)); // next CPU instruction did not retire
        let end = machine.state_digest();
        assert_eq!(*finished.get_or_insert(end), end);
        machine.restore(&armed);
    }
}

#[test]
fn rsp_status_writes_can_assert_and_acknowledge_the_cpu_visible_source() {
    let upload = [
        0x3c08_a404, // t0 = SP registers
        0x3c09_a430, // t1 = MI registers
        0x3c0a_a400, // t2 = SP memory
        0x3c0b_2401,
        0x356b_0010,
        0xad4b_1000, // RSP: addiu r1, zero, SET_INTR
        0x3c0b_4081,
        0x356b_2000,
        0xad4b_1004, // RSP: mtc0 r1, c4
        0x3c0b_2401,
        0x356b_0008,
        0xad4b_1008, // RSP: addiu r1, zero, CLR_INTR
        0x3c0b_4081,
        0x356b_2000,
        0xad4b_100c, // RSP: mtc0 r1, c4
        0x240b_0001,
        0xad0b_0010,
    ];
    let mut machine = fixture(&[upload.as_slice(), &[0x8d2c_0008, 0x8d2d_0008]].concat());
    retire(&mut machine, upload.len());
    let rsp_step = Some(RspRunReport {
        exit: RspExit::BudgetExhausted,
        retired: 2,
    });
    assert_eq!(machine.run_rsp(2), rsp_step);
    retire(&mut machine, 1);
    assert_eq!(machine.observe_cpu().register(12), Some(1));
    assert_eq!(machine.run_rsp(2), rsp_step);
    retire(&mut machine, 1);
    assert_eq!(machine.observe_cpu().register(13), Some(0));
}
