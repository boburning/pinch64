// SPDX-License-Identifier: GPL-3.0-or-later

use super::{
    ExecutionExit, HANDLER, Machine, NativeCpu, PhysicalAddress, RECEIVE, RECEIVE_WORDS, RunReport,
    RunRequest, VirtualAddress, request, substitute_empty_receive,
};

const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_a000_1200);
const FIRST_RETURN: VirtualAddress = VirtualAddress(ENTRY.0 + 16 * 4);
const SECOND_RETURN: VirtualAddress = VirtualAddress(ENTRY.0 + 24 * 4);
const CALLBACK: VirtualAddress = VirtualAddress(0xffff_ffff_8000_2600);
const FINISH: VirtualAddress = VirtualAddress(ENTRY.0 + 32 * 4);

const CALLER: [u32; 33] = [
    0x400c_8000, // mfc0 t4, Config
    0x358c_0001, // ori t4, t4, 1 (cached KSEG0)
    0x408c_8000, // mtc0 t4, Config
    0,
    0,
    0x3c10_a000, // lui s0, $a000
    0x3610_3000, // ori s0, s0, $3000
    0x2604_0000, // addiu a0, s0, 0
    0x240c_000d, // addiu t4, zero, 13
    0xae0c_0008, // sw t4, 8(s0)
    0x240c_0001, // addiu t4, zero, 1
    0xae0c_0004, // sw t4, 4(s0) (publish first word)
    0x3c19_8000, // lui t9, $8000
    0x3739_2000, // ori t9, t9, $2000
    0x0320_f809, // jalr t9 (ready receive)
    0,
    0xae02_0020, // sw v0, $20(s0)
    0x240c_0081, // addiu t4, zero, 129
    0x408c_5800, // mtc0 t4, Compare
    0x340c_8001, // ori t4, zero, $8001
    0x408c_6000, // mtc0 t4, Status
    0,
    0x0320_f809, // jalr t9 (empty receive)
    0,
    0xae02_0024, // sw v0, $24(s0)
    0x2444_0000, // addiu a0, v0, 0
    0x8e05_0020, // lw a1, $20(s0)
    0x3c19_8000, // lui t9, $8000
    0x3739_2600, // ori t9, t9, $2600
    0x0320_f809, // jalr t9 (compute ordered result)
    0,
    0xae02_0028, // sw v0, $28(s0)
    0,
];

const TIMER: [u32; 6] = [
    0x241a_0004, // addiu k0, zero, 4
    0xae1a_000c, // sw k0, 12(s0) (write next word)
    0x241b_0002, // addiu k1, zero, 2
    0xae1b_0004, // sw k1, 4(s0) (publish second word)
    0x4080_5800, // mtc0 zero, Compare
    0x4200_0018, // eret
];

// The callback weights the first dequeued word by five, then adds the second.
const CALLBACK_WORDS: [u32; 8] = [
    0x0080_1021, // addu v0, a0, zero
    0x2408_0005, // addiu t0, zero, 5
    0x0045_1021, // addu v0, v0, a1
    0x2508_ffff, // addiu t0, t0, -1
    0x1500_fffd, // bne t0, zero, loop
    0,
    0x03e0_0008, // jr ra
    0,
];

fn second_guest() -> Machine {
    let mut image = vec![0; 0x2620];
    for (start, block) in [
        (0x180, TIMER.as_slice()),
        (0x1200, CALLER.as_slice()),
        (0x2000, RECEIVE_WORDS.as_slice()),
        (0x2600, CALLBACK_WORDS.as_slice()),
    ] {
        for (index, word) in block.iter().enumerate() {
            let offset = start + 4 * index;
            image[offset..offset + 4].copy_from_slice(&word.to_be_bytes());
        }
    }
    Machine::load_kernel_test_program(PhysicalAddress(0), ENTRY, &image).unwrap()
}

fn words<const N: usize>(machine: &Machine, start: u32) -> [u32; N] {
    std::array::from_fn(|index| {
        machine
            .observe_word(PhysicalAddress(start + 4 * index as u32))
            .unwrap()
    })
}

#[test]
fn a_second_guest_receives_ready_then_timer_published_words_in_order() {
    let mut machine = second_guest();
    assert_eq!(
        machine.run(request(Some(RECEIVE))).exit,
        ExecutionExit::ReachedPc
    );
    assert_eq!(words::<4>(&machine, 0x3000), [0, 1, 13, 0]);
    assert_eq!(substitute_empty_receive(&mut machine, request(None)), None);
    assert_eq!(
        machine.run(request(Some(FIRST_RETURN))),
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: 11,
        }
    );
    assert_eq!(machine.observe_cpu().register(2), Some(13));

    assert_eq!(
        machine.run(request(Some(RECEIVE))).exit,
        ExecutionExit::ReachedPc
    );
    assert_eq!(machine.observe_cpu().time.ticks(), 35);
    assert_eq!(words::<4>(&machine, 0x3000), [1, 1, 13, 0]);
    assert_eq!(
        machine.run(RunRequest {
            instruction_budget: 4,
            ..request(None)
        }),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: 4,
        }
    );
    let mut ordinary = Machine::new(ENTRY);
    ordinary.restore(&machine.snapshot());

    let run = request(None);
    assert_eq!(substitute_empty_receive(&mut machine, run), Some(216));
    let mut resumed = Machine::new(ENTRY);
    resumed.restore(&machine.snapshot());
    assert_eq!(
        resumed.run(RunRequest {
            instruction_budget: run.instruction_budget - 216,
            ..run
        }),
        RunReport {
            exit: ExecutionExit::InterruptDelivered,
            retired: 3,
        }
    );
    assert_eq!(
        ordinary.run_integer_ir(run).run,
        RunReport {
            exit: ExecutionExit::InterruptDelivered,
            retired: 219,
        }
    );
    assert_eq!(resumed.state_digest(), ordinary.state_digest());

    // Compare=129 interrupts the branch's delay slot, before the handler
    // has written either the second payload or its publication counter.
    assert_eq!(resumed.observe_cpu().time.ticks(), 258);
    assert_eq!(resumed.observe_cpu().pc, HANDLER);
    let cop0 = resumed.cop0.as_ref().unwrap();
    assert_eq!(cop0.epc, VirtualAddress(RECEIVE.0 + 8));
    assert_ne!(cop0.cause & (1 << 31), 0);
    assert_eq!(words::<4>(&resumed, 0x3000), [1, 1, 13, 0]);

    for (stop, tick) in [(SECOND_RETURN, 277), (CALLBACK, 284)] {
        let run = request(Some(stop));
        assert_eq!(resumed.run(run), ordinary.run_integer_ir(run).run);
        assert_eq!(resumed.observe_cpu().pc, stop);
        assert_eq!(resumed.observe_cpu().time.ticks(), tick);
        assert_eq!(words::<4>(&resumed, 0x3000), [2, 2, 13, 4]);
        assert_eq!(resumed.state_digest(), ordinary.state_digest());
    }

    let mut native = NativeCpu::default();
    let run = request(Some(FINISH));
    assert_eq!(
        resumed.run_native(run, &mut native),
        ordinary.run_integer_ir(run).run
    );
    assert!(native.stats().retired > 0, "{:?}", native.stats());
    assert_eq!(resumed.observe_cpu().time.ticks(), 309);
    assert_eq!(words::<3>(&resumed, 0x3020), [13, 4, 69]);
    assert_eq!(resumed.state_digest(), ordinary.state_digest());
}
