// SPDX-License-Identifier: GPL-3.0-or-later

use super::NativeCpu;
use crate::cop0::OperatingMode;
use crate::{
    Access, DelaySlot, ExecutionExit, GuestTime, Machine, PhysicalAddress, RunReport, RunRequest,
    VirtualAddress,
};

#[path = "receive_service_tests/second_guest.rs"]
mod second_guest;

const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_a000_1000);
const HANDLER: VirtualAddress = VirtualAddress(0xffff_ffff_8000_0180);
const RECEIVE: VirtualAddress = VirtualAddress(0xffff_ffff_8000_2000);
const CALLBACK: VirtualAddress = VirtualAddress(0xffff_ffff_8000_2400);
const FINISH: VirtualAddress = VirtualAddress(ENTRY.0 + 22 * 4);
const QUEUE: PhysicalAddress = PhysicalAddress(0x3000);
const QUEUE_ADDRESS: u64 = 0xffff_ffff_a000_3000;

const CALLER: [u32; 23] = [
    0x4008_8000, // mfc0 t0, Config
    0x3508_0001, // ori t0, t0, 1 (cached KSEG0)
    0x4088_8000, // mtc0 t0, Config
    0,
    0,
    0x3c04_a000, // lui a0, $a000
    0x3484_3000, // ori a0, a0, $3000
    0x3c19_8000, // lui t9, $8000
    0x3739_2000, // ori t9, t9, $2000
    0x3408_0080, // ori t0, zero, 128
    0x4088_5800, // mtc0 t0, Compare
    0x3408_8001, // ori t0, zero, $8001
    0x4088_6000, // mtc0 t0, Status
    0x0320_f809, // jalr t9 (receive)
    0,
    0x0040_2021, // addu a0, v0, zero
    0x3c19_8000, // lui t9, $8000
    0x3739_2400, // ori t9, t9, $2400
    0x0320_f809, // jalr t9 (callback)
    0,
    0x3c10_a000, // lui s0, $a000
    0xae02_3020, // sw v0, $3020(s0)
    0,
];

// a0 points to an uncached queue. The two counters publish which words are
// ready. Receive waits while head equals tail and returns one word in v0.
const RECEIVE_WORDS: [u32; 11] = [
    0x8c88_0000, // lw t0, 0(a0)
    0x8c89_0004, // lw t1, 4(a0)
    0x1109_fffd, // beq t0, t1, receive
    0,
    0x0008_5080, // sll t2, t0, 2
    0x0144_5021, // addu t2, t2, a0
    0x8d42_0008, // lw v0, 8(t2)
    0x2508_0001, // addiu t0, t0, 1
    0xac88_0000, // sw t0, 0(a0)
    0x03e0_0008, // jr ra
    0,
];

const TIMER_HANDLER: [u32; 6] = [
    0x341a_0009, // ori k0, zero, 9
    0xac9a_0008, // sw k0, 8(a0) (payload)
    0x341a_0001, // ori k0, zero, 1
    0xac9a_0004, // sw k0, 4(a0) (publish tail)
    0x4080_5800, // mtc0 zero, Compare
    0x4200_0018, // eret
];

const CALLBACK_WORDS: [u32; 8] = [
    0x3408_0010, // ori t0, zero, 16
    0x3402_0000, // ori v0, zero, 0
    0x0044_1021, // addu v0, v0, a0
    0x2508_ffff, // addiu t0, t0, -1
    0x1500_fffd, // bne t0, zero, callback loop
    0,
    0x03e0_0008, // jr ra
    0,
];

fn guest() -> Machine {
    let mut image = vec![0; 0x2420];
    for (address, words) in [
        (0x180, TIMER_HANDLER.as_slice()),
        (0x1000, CALLER.as_slice()),
        (0x2000, RECEIVE_WORDS.as_slice()),
        (0x2400, CALLBACK_WORDS.as_slice()),
    ] {
        for (bytes, word) in image[address..]
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(words)
        {
            *bytes = word.to_be_bytes();
        }
    }
    Machine::load_kernel_test_program(PhysicalAddress(0), ENTRY, &image).unwrap()
}

fn request(stop: Option<VirtualAddress>) -> RunRequest {
    RunRequest {
        stop_at: stop,
        instruction_budget: 1_024,
        event_at: None,
    }
}

fn queue(machine: &Machine) -> [u32; 3] {
    std::array::from_fn(|index| {
        machine
            .observe_word(PhysicalAddress(QUEUE.0 + index as u32 * 4))
            .unwrap()
    })
}

#[test]
fn authored_receive_wait_preserves_pending_publication_and_generated_callback() {
    let mut machine = guest();
    assert_eq!(
        machine.run(request(Some(RECEIVE))).exit,
        ExecutionExit::ReachedPc
    );
    assert_eq!(machine.observe_cpu().time.ticks(), 15);
    assert_eq!(machine.observe_cpu().register(4), Some(QUEUE_ADDRESS));
    assert_eq!(queue(&machine), [0, 0, 0]);

    assert_eq!(
        machine.run(request(None)).exit,
        ExecutionExit::InterruptDelivered
    );
    assert_eq!(machine.observe_cpu().time.ticks(), 256);
    // Count ticks on every second retirement. 241 retirements in the
    // 4-instruction poll leave the interrupted second load pending.
    assert_eq!(
        machine.cop0.as_ref().unwrap().epc,
        VirtualAddress(RECEIVE.0 + 4)
    );
    assert_eq!(machine.observe_cpu().pc, HANDLER);

    assert_eq!(
        machine
            .run(request(Some(VirtualAddress(HANDLER.0 + 8))))
            .exit,
        ExecutionExit::ReachedPc
    );
    assert_eq!(queue(&machine), [0, 0, 9]);

    let mut ordinary = Machine::new(ENTRY);
    ordinary.restore(&machine.snapshot());
    let mut native = NativeCpu::default();
    assert_eq!(
        machine.run(request(Some(CALLBACK))),
        ordinary.run_integer_ir(request(Some(CALLBACK))).run
    );
    assert_eq!(machine.observe_cpu().register(4), Some(9));
    assert_eq!(
        machine.run_native(request(Some(FINISH)), &mut native),
        ordinary.run_integer_ir(request(Some(FINISH))).run
    );
    assert!(native.stats().retired > 0, "{:?}", native.stats());
    assert_eq!(queue(&machine), [1, 1, 9]);
    assert_eq!(machine.observe_word(PhysicalAddress(0x3020)), Some(144));
    assert_eq!(machine.state_digest(), ordinary.state_digest());
}

// The pilot recognizes a warmed receive loop in the direct-kernel profile.
// The ordinary guest keeps ownership of both counters and the pending timer.
fn substitute_empty_receive(machine: &mut Machine, run: RunRequest) -> Option<u64> {
    let pc = machine.cpu.pc;
    if pc != RECEIVE
        || machine.cpu.delay_slot.is_some()
        || machine.cpu.gpr[4] != QUEUE_ADDRESS
        || machine.cpu_stall.is_some()
        || machine.cartridge.is_some()
        || machine.pif_rom.is_some()
        || machine.ri.is_some()
        || machine.mi.is_some()
        || machine.devices.is_some()
        || machine.rsp.is_some()
        || machine.dp.is_some()
        || run
            .stop_at
            .is_some_and(|stop| (RECEIVE.0..RECEIVE.0 + 16).contains(&stop.0))
    {
        return None;
    }

    let cop0 = machine.cop0.as_ref()?;
    if cop0.address_mode().0 != OperatingMode::Kernel
        || cop0.tlb_shut_down()
        || cop0.watch_lo & 3 != 0
        || cop0.interrupt_ready(false)
    {
        return None;
    }
    let cache = machine.icache.as_ref()?;
    for (index, word) in RECEIVE_WORDS[..4].iter().enumerate() {
        let address = VirtualAddress(pc.0 + 4 * index as u64);
        let physical = Machine::cached_kernel_physical(cop0, address, Access::Fetch)?;
        if cache.read(address, physical) != Some(*word) {
            return None;
        }
    }
    let head = machine.observe_word(QUEUE)?;
    let tail = machine.observe_word(PhysicalAddress(QUEUE.0 + 4))?;
    if head != tail
        || machine.cpu.gpr[8] != head as i32 as i64 as u64
        || machine.cpu.gpr[9] != tail as i32 as i64 as u64
    {
        return None;
    }

    let now = machine.cpu.time;
    let mut deadline = machine.device_deadlines.next.min(cop0.next_timer_tick(now));
    if let Some(at) = run.event_at {
        deadline = deadline.min(at.ticks());
    }
    // A whole iteration leaves both GPRs and PC unchanged. Leave the
    // limiting tick and any partial iteration for the ordinary runner.
    let available = deadline
        .saturating_sub(now.ticks().saturating_add(1))
        .min(run.instruction_budget);
    let retired = available - available % 4;
    if retired == 0 {
        return None;
    }
    machine.cop0.as_mut()?.advance_without_timer(now, retired);
    machine.cpu.time = GuestTime::from_ticks(now.ticks() + retired);
    Some(retired)
}

fn warm_empty_receive() -> Machine {
    let mut machine = guest();
    assert_eq!(
        machine.run(request(Some(RECEIVE))).exit,
        ExecutionExit::ReachedPc
    );
    assert_eq!(
        machine.run(RunRequest {
            instruction_budget: 4,
            ..request(None)
        }),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: 4
        }
    );
    assert_eq!(machine.observe_cpu().pc, RECEIVE);
    assert_eq!(machine.observe_cpu().time.ticks(), 19);
    machine
}

#[test]
fn bounded_receive_substitution_leaves_an_ordinary_timer_and_request_continuation() {
    let slot = VirtualAddress(RECEIVE.0 + 12);
    let at = GuestTime::from_ticks(30);
    for (run, expected_skipped, expected_exit, expected_pc, expected_tick) in [
        (
            request(None),
            Some(236),
            ExecutionExit::InterruptDelivered,
            HANDLER,
            256,
        ),
        (
            RunRequest {
                event_at: Some(at),
                ..request(None)
            },
            Some(8),
            ExecutionExit::EventDue { at },
            slot,
            30,
        ),
        (
            RunRequest {
                instruction_budget: 11,
                ..request(None)
            },
            Some(8),
            ExecutionExit::BudgetExhausted,
            slot,
            30,
        ),
        (
            request(Some(slot)),
            None,
            ExecutionExit::ReachedPc,
            slot,
            22,
        ),
    ] {
        let mut machine = warm_empty_receive();
        let mut reference = Machine::new(ENTRY);
        reference.restore(&machine.snapshot());
        let skipped = substitute_empty_receive(&mut machine, run);
        assert_eq!(skipped, expected_skipped);

        // Restore at the exit from the substitution with neither a service
        // object nor generated artifacts. The ordinary machine finishes the
        // exact request, including a partial iteration when necessary.
        let mut resumed = Machine::new(ENTRY);
        resumed.restore(&machine.snapshot());
        let skipped = skipped.unwrap_or(0);
        let continuation = resumed.run(RunRequest {
            instruction_budget: run.instruction_budget - skipped,
            ..run
        });
        let expected = reference.run_integer_ir(run).run;
        assert_eq!(continuation.exit, expected_exit);
        assert_eq!(expected.exit, expected_exit);
        assert_eq!(expected.retired, continuation.retired + skipped);
        assert_eq!(resumed.state_digest(), reference.state_digest());
        assert_eq!(resumed.observe_cpu().time.ticks(), expected_tick);
        assert_eq!(resumed.observe_cpu().pc, expected_pc);
        assert_eq!(
            resumed.observe_cpu().delay_slot,
            (expected_pc == slot).then_some(DelaySlot {
                branch_pc: VirtualAddress(RECEIVE.0 + 8),
                resume_pc: RECEIVE,
            })
        );
        if run == request(None) {
            assert_eq!(continuation.retired, 1);
            assert_eq!(queue(&resumed), [0, 0, 0]);
            assert_eq!(
                resumed.run(request(Some(FINISH))),
                reference.run_integer_ir(request(Some(FINISH))).run
            );
            assert_eq!(queue(&resumed), [1, 1, 9]);
            assert_eq!(resumed.observe_word(PhysicalAddress(0x3020)), Some(144));
            assert_eq!(resumed.state_digest(), reference.state_digest());
        }
    }
}

#[test]
fn receive_substitution_refuses_before_effects_for_changed_queue_or_code() {
    let mut ready = warm_empty_receive();
    ready
        .record_test_write(PhysicalAddress(QUEUE.0 + 7), 1)
        .unwrap();
    let before = ready.state_digest();
    assert_eq!(substitute_empty_receive(&mut ready, request(None)), None);
    assert_eq!(ready.state_digest(), before);

    let mut changed = warm_empty_receive();
    changed
        .record_test_write(PhysicalAddress(0x200f), 0x40)
        .unwrap();
    // Backing RAM edits do not change what the CPU currently executes.
    assert_eq!(
        substitute_empty_receive(&mut changed, request(None)),
        Some(236)
    );

    let mut cold = warm_empty_receive();
    cold.record_test_write(PhysicalAddress(0x200f), 0x40)
        .unwrap();
    cold.icache = None;
    let before = cold.state_digest();
    assert_eq!(substitute_empty_receive(&mut cold, request(None)), None);
    assert_eq!(cold.state_digest(), before);
    cold.run(RunRequest {
        instruction_budget: 4,
        ..request(None)
    });
    assert_eq!(cold.observe_cpu().pc, RECEIVE);
    let before = cold.state_digest();
    assert_eq!(substitute_empty_receive(&mut cold, request(None)), None);
    assert_eq!(cold.state_digest(), before);

    let mut watched = warm_empty_receive();
    watched.cop0.as_mut().unwrap().watch_lo = QUEUE.0 | 2;
    let before = watched.state_digest();
    assert_eq!(substitute_empty_receive(&mut watched, request(None)), None);
    assert_eq!(watched.state_digest(), before);
}
