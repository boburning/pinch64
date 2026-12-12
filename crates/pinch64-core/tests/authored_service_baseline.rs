// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    ExecutionExit, Machine, PhysicalAddress, RunReport, RunRequest, VirtualAddress,
};

const ENTRY: u64 = 0xffff_ffff_a000_1000;
const HANDLER: u64 = 0xffff_ffff_8000_0180;
const RETURN_FROM_INTERRUPT: u64 = HANDLER + 15 * 4;
const RECEIVE_WAIT: u64 = ENTRY + 10 * 4;
const RECEIVE_BRANCH: u64 = RECEIVE_WAIT + 4;
const SECOND_RECEIVE: u64 = ENTRY + 19 * 4;
const FINISH: u64 = ENTRY + 25 * 4;
const CALLBACK: u64 = 0xffff_ffff_a000_2000;
const CALLBACK_RETURN: u64 = CALLBACK + 8;
const QUEUE: u32 = 0x3000;

// Word layout at 0x3000: tail, two messages, head, two callback results.
// The timer handler appends messages 0x40 and 0x41. The receiver waits for
// both before consuming them. The callback adds 0x100 to its argument and
// increments a count that exposes repeated execution after a stop.
const MAIN: [u32; 26] = [
    0x3c10_a000, // lui s0, $a000
    0x3610_3000, // ori s0, s0, $3000 (uncached FIFO)
    0x3c19_a000, // lui t9, $a000
    0x3739_2000, // ori t9, t9, $2000 (callback)
    0x3411_0002, // ori s1, zero, 2 (message count)
    0x3409_8001, // ori t1, zero, $8001 (IP7 mask and IE)
    0x4089_6000, // mtc0 t1, Status
    0x4008_4800, // mfc0 t0, Count
    0x2508_0012, // addiu t0, t0, 18
    0x4088_5800, // mtc0 t0, Compare (first expiry)
    0x8e09_0000, // receive_wait: lw t1, 0(s0)
    0x1531_fffe, // bne t1, s1, receive_wait
    0,           // nop
    0x8e04_0004, // lw a0, 4(s0) (consume first message)
    0x3409_0001, // ori t1, zero, 1
    0xae09_000c, // sw t1, 12(s0) (commit head)
    0x0320_f809, // jalr t9
    0,           // nop
    0xae02_0010, // sw v0, 16(s0) (first result)
    0x8e04_0008, // second_receive: lw a0, 8(s0)
    0x3409_0002, // ori t1, zero, 2
    0xae09_000c, // sw t1, 12(s0) (commit head)
    0x0320_f809, // jalr t9
    0,           // nop
    0xae02_0014, // sw v0, 20(s0) (second result)
    0,           // finish
];

const TIMER_HANDLER: [u32; 16] = [
    0x8e1b_0000, // lw k1, 0(s0) (tail)
    0x001b_d080, // sll k0, k1, 2
    0x0350_d021, // addu k0, k0, s0
    0x3761_0040, // ori at, k1, $40
    0xaf41_0004, // sw at, 4(k0) (append)
    0x277b_0001, // addiu k1, k1, 1
    0xae1b_0000, // sw k1, 0(s0) (commit tail)
    0x1371_0006, // beq k1, s1, acknowledge_last
    0,           // nop
    0x401b_4800, // mfc0 k1, Count
    0x277b_0012, // addiu k1, k1, 18
    0x409b_5800, // mtc0 k1, Compare (acknowledge and arm next expiry)
    0x1000_0002, // b return_from_interrupt
    0,           // nop
    0x4080_5800, // acknowledge_last: mtc0 zero, Compare
    0x4200_0018, // return_from_interrupt: eret
];

fn load_guest() -> Machine {
    let mut image = vec![0; 0x2010];
    for (address, words) in [
        (0x180, TIMER_HANDLER.as_slice()),
        (0x1000, MAIN.as_slice()),
        (0x2000, &[0x2482_0100, 0x2652_0001, 0x03e0_0008, 0]), // addiu v0, a0, $100; addiu s2, s2, 1; jr ra; nop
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
    Machine::load_kernel_test_program(PhysicalAddress(0), VirtualAddress(ENTRY), &image).unwrap()
}

fn request(stop: Option<u64>) -> RunRequest {
    RunRequest {
        stop_at: stop.map(VirtualAddress),
        instruction_budget: 128,
        event_at: None,
    }
}

fn queue(machine: &Machine) -> [u32; 6] {
    std::array::from_fn(|index| {
        machine
            .observe_word(PhysicalAddress(QUEUE + index as u32 * 4))
            .unwrap()
    })
}

#[test]
fn timer_fifo_and_indirect_callback_survive_ordinary_continuation() {
    let mut reference = load_guest();
    assert_eq!(
        reference.run(request(Some(RECEIVE_WAIT))).exit,
        ExecutionExit::ReachedPc
    );
    assert_eq!(queue(&reference), [0, 0, 0, 0, 0, 0]);
    assert_eq!(
        reference.run(request(None)).exit,
        ExecutionExit::InterruptDelivered
    );
    // The direct test clock advances Count every two retired instructions.
    // Main reads Count=3 at tick 7 and programs Compare=21. The first handler
    // reads Count=25 at tick 51 and programs Compare=43 for the second expiry.
    assert_eq!(reference.observe_cpu().time.ticks(), 42);
    assert_eq!(reference.observe_cpu().pc, VirtualAddress(HANDLER));
    assert_eq!(
        reference.run(request(Some(RETURN_FROM_INTERRUPT))).exit,
        ExecutionExit::ReachedPc
    );
    assert_eq!(queue(&reference), [1, 0x40, 0, 0, 0, 0]);

    // The first message is committed, the next expiry is scheduled, and
    // kernel exception return has yet to resume the blocked receiver.
    let mut ir = Machine::new(VirtualAddress(0));
    ir.restore(&reference.snapshot());
    for (stop, exit, expected) in [
        (
            Some(RECEIVE_BRANCH),
            ExecutionExit::ReachedPc,
            [1, 0x40, 0, 0, 0, 0],
        ),
        (
            None,
            ExecutionExit::InterruptDelivered,
            [1, 0x40, 0, 0, 0, 0],
        ),
        (
            Some(RETURN_FROM_INTERRUPT),
            ExecutionExit::ReachedPc,
            [2, 0x40, 0x41, 0, 0, 0],
        ),
        (
            Some(RECEIVE_WAIT),
            ExecutionExit::ReachedPc,
            [2, 0x40, 0x41, 0, 0, 0],
        ),
        (
            Some(CALLBACK),
            ExecutionExit::ReachedPc,
            [2, 0x40, 0x41, 1, 0, 0],
        ),
        (
            Some(CALLBACK_RETURN),
            ExecutionExit::ReachedPc,
            [2, 0x40, 0x41, 1, 0, 0],
        ),
        (
            Some(SECOND_RECEIVE),
            ExecutionExit::ReachedPc,
            [2, 0x40, 0x41, 1, 0x140, 0],
        ),
        (
            Some(CALLBACK),
            ExecutionExit::ReachedPc,
            [2, 0x40, 0x41, 2, 0x140, 0],
        ),
        (
            Some(FINISH),
            ExecutionExit::ReachedPc,
            [2, 0x40, 0x41, 2, 0x140, 0x141],
        ),
    ] {
        let request = request(stop);
        let ordinary: RunReport = reference.run(request);
        let translated = ir.run_integer_ir(request);
        assert_eq!(ordinary.exit, exit);
        assert_eq!(translated.run, ordinary);
        assert_eq!(queue(&reference), expected);
        assert_eq!(ir.state_digest(), reference.state_digest());
        match stop {
            Some(RECEIVE_BRANCH | RECEIVE_WAIT) => {
                // The first interrupt preempts the branch delay slot; the second
                // preempts the load. ERET must reach the corresponding PC directly.
                assert_eq!(ordinary.retired, 1);
            }
            None => {
                assert_eq!(reference.observe_cpu().time.ticks(), 86);
                assert_eq!(reference.observe_cpu().pc, VirtualAddress(HANDLER));
            }
            Some(CALLBACK) => {
                let argument = if expected[3] == 1 { 0x40 } else { 0x41 };
                assert_eq!(reference.observe_cpu().register(4), Some(argument));
            }
            Some(CALLBACK_RETURN) => {
                assert_eq!(reference.observe_cpu().register(2), Some(0x140));
                assert_eq!(reference.observe_cpu().register(18), Some(1));
                assert_eq!(translated.ir_retired, 2);
                // Resume after the count changed, with the guest return address live.
                let snapshot = reference.snapshot();
                reference = Machine::new(VirtualAddress(0));
                reference.restore(&snapshot);
            }
            _ => {}
        }
    }
    assert_eq!(reference.observe_cpu().register(18), Some(2));
}
