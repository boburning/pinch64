// SPDX-License-Identifier: GPL-3.0-or-later

//! CPU and device order at the boundary of a live cartridge burst.
//! Use the ordinary fast engine in one request as a second control for
//! the guest's clocks, pending lines, exception state and complete digest.

use super::{
    CODE, CartridgeCpu, ExecutionExit, GuestTime, RunReport, RunRequest, STOP, VirtualAddress,
    boot, budget, cartridge, exact, payload, rsp, stopped, until,
};

const IP7: u32 = 1 << 15;
const IP2: u32 = 1 << 10;
const BD: u32 = 1 << 31;
const HANDLER: u64 = 0xffff_ffff_8000_0180;

pub(super) fn advance(c: &mut CartridgeCpu, count: u64) {
    assert_eq!(
        c.run(budget(count)),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: count,
        }
    );
}

pub(super) fn interrupt(retired: u64) -> RunReport {
    RunReport {
        exit: ExecutionExit::InterruptDelivered,
        retired,
    }
}

fn delivered(c: &CartridgeCpu, epc: u64, cause: u32) {
    let exception = c.exception_registers();
    assert_eq!(c.observe_cpu().pc.0, HANDLER);
    assert_eq!(exception.epc.0, epc);
    assert_eq!(exception.cause & (BD | IP7 | IP2 | 0x7c), cause);
    assert_eq!(c.debug_registers().status.unwrap() & 2, 2); // EXL
}

fn ordinary(words: &[u32], retired: u64) -> [u8; 32] {
    let mut m = exact::Machine::start_cartridge_ipl3(
        exact::CartridgeImage::from_bytes(cartridge(words)).unwrap(),
    )
    .unwrap();
    let run = |instruction_budget, stop_at| exact::RunRequest {
        instruction_budget,
        stop_at,
        event_at: None,
    };
    assert_eq!(
        m.run(run(10_000_000, Some(exact::VirtualAddress(CODE))))
            .exit,
        exact::ExecutionExit::ReachedPc
    );
    m.set_engine(exact::Engine::Fast);
    let r = m.run(run(10_000, None));
    assert_eq!(
        (r.exit, r.retired),
        (exact::ExecutionExit::InterruptDelivered, retired)
    );
    m.state_digest()
}

// In the first (already fetched) instruction line, issue MTC0 Count
// at T. The cold cartridge divider first increments at T+4. MTC0
// Compare starts at T+1 and takes two ticks, leaving exactly one tick.
const TIMER: [u32; 6] = [
    0x3408_8001, // ORI t0, zero, IM7 | IE
    0x4088_6000, // MTC0 t0, Status
    0x2409_0001, // ADDIU t1, zero, 1
    0x2410_0011, // marker in s0
    0x4080_4800, // MTC0 zero, Count
    0x4089_5800, // MTC0 t1, Compare
];

#[test]
fn a_timer_match_keeps_caller_stops_ahead_of_delivery() {
    let mut cpu = TIMER.to_vec();
    cpu.extend([0x2610_0001, 0x2410_dead, STOP]); // increment, poison
    let mut c = payload(&cpu);
    advance(&mut c, 4);
    let at = GuestTime::from_ticks(c.observe_cpu().time.ticks() + 4);
    let pc = CODE + 28;
    let due = c.run(RunRequest {
        instruction_budget: 3,
        event_at: Some(at),
        stop_at: Some(VirtualAddress(pc)),
    });
    assert_eq!(
        due,
        RunReport {
            exit: ExecutionExit::EventDue { at },
            retired: 3
        }
    );
    assert_eq!(c.observe_cpu().time, at);
    assert_eq!(c.observe_cpu().register(16), Some(0x12));
    assert_eq!(c.stats().retired, 4);
    assert_eq!(c.debug_registers().cause.unwrap() & IP7, IP7);
    let snapshot = c.snapshot_bytes().unwrap();
    let expected = ordinary(&cpu, 7);
    for restore in [false, true] {
        if restore {
            c.restore(&snapshot).unwrap();
        }
        assert_eq!(
            c.run(RunRequest {
                instruction_budget: 0,
                ..until(pc)
            })
            .exit,
            ExecutionExit::ReachedPc
        );
        advance(&mut c, 0);
        assert_eq!(c.run(budget(1)), interrupt(0));
        delivered(&c, pc, IP7);
        assert_eq!(c.exception_registers().time, at);
        assert_eq!(c.state_digest(), expected);
    }
}

#[test]
fn an_idle_wait_reaches_the_timer_edge_before_reporting_an_inner_event() {
    let mut cpu = TIMER.to_vec();
    cpu[2] = 0x2409_001f; // Compare = 31, match at T + 64
    cpu.extend([0x1000_ffff, 0]); // BEQ zero,zero,self and an empty slot
    let mut c = payload(&cpu);
    advance(&mut c, 4);
    let start = c.observe_cpu().time.ticks();
    advance(&mut c, 2);
    assert_eq!(c.observe_cpu().time.ticks(), start + 3);
    let stats = c.stats();
    let at = GuestTime::from_ticks(start + 4);
    let due = c.run(RunRequest {
        event_at: Some(at),
        ..budget(1)
    });
    // Waiting can consume the request but retires no C instruction.
    assert_eq!(
        due,
        RunReport {
            exit: ExecutionExit::EventDue { at },
            retired: 1
        }
    );
    assert_eq!(c.observe_cpu().time.ticks(), start + 64);
    assert_eq!(c.stats(), stats);
    assert_eq!(c.position(), super::position::at(6, 0));
    assert_eq!(c.run(budget(1)), interrupt(0));
    assert_eq!(c.position(), super::position::at(6, 0));
    delivered(&c, CODE + 24, IP7);
    // Without the cut the wait consumes one budget unit for each tick.
    assert_eq!(c.state_digest(), ordinary(&cpu, 6 + 61));
}

#[test]
fn a_timer_at_a_call_distinguishes_a_c_slot_from_a_reference_slot() {
    // A supported slot finishes with its branch even across the slice
    // end. A refused MFC0 still needs to issue at the interrupt boundary.
    for (slot, completed) in [(0x2410_002a, true), (0x4010_7800, false)] {
        let mut cpu = TIMER.to_vec();
        cpu.extend([0x0c00_4009, slot, 0x2410_dead, STOP]); // JAL entry + 36
        let mut c = payload(&cpu);
        advance(&mut c, 4);
        let start = c.observe_cpu().time.ticks();
        let issued = u64::from(completed);
        assert_eq!(
            c.run(budget(3)),
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: 3 + issued,
            }
        );
        let state = c.observe_cpu();
        assert_eq!(state.time.ticks(), start + 4 + issued);
        assert_eq!(state.register(31), Some(CODE + 32));
        assert_eq!(state.register(16), Some(if completed { 42 } else { 17 }));
        assert_eq!(state.delay_slot.is_some(), !completed);
        assert_eq!(c.stats().retired, 4 + issued);
        assert_eq!(c.run(budget(1)), interrupt(0));
        if completed {
            delivered(&c, CODE + 36, IP7);
        } else {
            delivered(&c, CODE + 24, BD | IP7);
        }
        assert_eq!(c.state_digest(), ordinary(&cpu, 7 + issued));
    }
}

#[test]
fn unmasking_a_latched_timer_allows_one_instruction_after_restore() {
    let mut cpu = TIMER.to_vec();
    cpu[1] = 0x4080_6000; // keep interrupts off
    cpu.extend([
        0,           // first increment latches IP7
        0x4088_6000, // MTC0 t0, Status
        0x0c00_400b, // JAL entry + 44
        0x2410_dead, // its slot must not retire
        0,
        STOP,
    ]);
    let mut c = payload(&cpu);
    advance(&mut c, 8);
    assert_eq!(c.debug_registers().cause.unwrap() & IP7, IP7);
    let saved = c.snapshot_bytes().unwrap();
    let expected = ordinary(&cpu, 9);
    for restore in [false, true] {
        if restore {
            c.restore(&saved).unwrap();
        }
        assert_eq!(c.run(budget(10)), interrupt(1));
        delivered(&c, CODE + 32, BD | IP7);
        assert_eq!(c.observe_cpu().register(16), Some(17));
        assert_eq!(c.observe_cpu().register(31), Some(CODE + 40));
        assert_eq!(c.state_digest(), expected);
    }
    // Clearing the line in that same opportunity cancels delivery.
    cpu[8] = 0x4080_5800; // MTC0 zero, Compare
    cpu[9] = 0x2410_002a;
    let mut clear = payload(&cpu);
    assert_eq!(clear.run(budget(100)), stopped(11));
    assert_eq!(clear.observe_cpu().register(16), Some(42));
    assert_eq!(clear.debug_registers().cause.unwrap() & IP7, 0);
}

// RSP writes 42 to DMEM, then BREAK raises MI.SP. The CPU interrupt
// handler reads the semaphore twice before acknowledging the source.
// A read that happened too early would leave the first value set.
fn sp_setup(masked: bool) -> Vec<u32> {
    let mut cpu = rsp::setup(&[0x2401_002a, 0xac01_0080, 0x0000_000d]);
    cpu.push(0x3c0e_8000);
    rsp::write(
        &mut cpu,
        14,
        0x180,
        &[
            0x8d32_001c, // LW s2, SP_SEMAPHORE
            0x8d33_001c, // LW s3, SP_SEMAPHORE
            0x240c_0008,
            0xad2c_0010, // CLR_INTR
            0x4200_0018, // ERET
        ],
    );
    cpu.extend([
        0x3c0d_a430, // MI
        if masked { 0x240e_0555 } else { 0x240e_0556 },
        0xadae_000c, // clear all masks or enable only SP
        0x240e_0401,
        0x408e_6000, // Status.IM2 | IE
        0x2410_0011, // s0 = 17
        0x2411_0000, // s1 = 0
    ]);
    cpu
}

fn start_with_break_interrupt(cpu: &mut Vec<u32>) -> u64 {
    // The launch and the following CPU work fit the line fetched for t4.
    while !cpu.len().is_multiple_of(8) {
        cpu.push(0);
    }
    cpu.push(0x240c_012d);
    cpu.push(0xad2c_0010); // CLR_HALT with interrupt-on-break
    cpu.len() as u64 - 1
}

fn sp_guest(masked: bool) -> (Vec<u32>, u64) {
    let mut cpu = sp_setup(masked);
    let launch = start_with_break_interrupt(&mut cpu);
    cpu.extend([0x2631_0001; 5]); // ADDIU s1, s1, 1
    if masked {
        cpu.extend([
            0x8db4_0008, // LW s4, MI_INTR brings SP up to date
            0x240e_0002,
            0xadae_000c, // set SP mask
            0x2410_dead, // must not issue before delivery
        ]);
    }
    cpu.extend([
        0x8d30_001c, // LW s0, SP_SEMAPHORE
        0x8d15_0080, // LW s5, DMEM + 0x80
        STOP,
    ]);
    (cpu, launch)
}

fn sp_cartridge(cpu: &[u32]) -> CartridgeCpu {
    let mut m = boot(cpu);
    assert_eq!(m.run(until(CODE)).exit, ExecutionExit::ReachedPc);
    CartridgeCpu::request_with_rsp(m).unwrap()
}

fn check_sp(c: &mut CartridgeCpu, cpu: &[u32], next: u64, words: (u64, u64)) {
    delivered(c, CODE + 4 * next, IP2);
    // The two local words precede BREAK, which steps in the reference.
    assert_eq!(c.rsp_retired(), Some(words.0));
    assert_eq!(c.rsp_region_words(), Some(words.1));
    assert_eq!(&c.observe_cpu().registers()[16..=17], &[17, 5]);
    assert_eq!(c.state_digest(), ordinary(cpu, next));
    // Five instructions in the handler and the interrupted tail up to STOP.
    assert_eq!(c.run(budget(100)), stopped(5 + cpu.len() as u64 - 1 - next));
    let regs = c.observe_cpu();
    assert_eq!(&regs.registers()[16..=19], &[1, 5, 0, 1]);
    assert_eq!(regs.register(21), Some(42));
    assert_eq!(c.debug_registers().cause.unwrap() & IP2, 0);
}

#[test]
fn an_sp_interrupt_precedes_the_device_read_that_discovers_it() {
    let (cpu, launch) = sp_guest(false);
    let mut c = sp_cartridge(&cpu);
    advance(&mut c, launch);
    let at = c.observe_cpu().time.ticks();
    // Six ticks have room for the SP's three words. It is still behind
    // until the semaphore read, even if the host pauses here.
    advance(&mut c, 6);
    assert_eq!(c.observe_cpu().time.ticks(), at + 6);
    assert_eq!(c.rsp_retired(), Some(0));
    let saved = c.snapshot_bytes().unwrap();
    let read = launch + 6;
    for restore in [false, true] {
        if restore {
            c.restore(&saved).unwrap();
        }
        assert_eq!(c.run(budget(1)), interrupt(0));
        assert_eq!(c.exception_registers().time.ticks(), at + 6);
        check_sp(&mut c, &cpu, read, (2, 0));
    }
    // Deliver compiled code after the CPU cut and before the device
    // access brings the RSP up to date. The read must still wait.
    c.restore(&saved).unwrap();
    let code = pinch64_hybrid::rsp::Prepared::compile(c.rsp_imem().unwrap(), &[0]).unwrap();
    assert!(c.set_rsp_region(Some(code)));
    assert_eq!(c.run(budget(1)), interrupt(0));
    assert_eq!(c.exception_registers().time.ticks(), at + 6);
    check_sp(&mut c, &cpu, read, (0, 2));
}

#[test]
fn unmasking_mi_ends_the_slice_without_a_cop0_delay() {
    let (cpu, launch) = sp_guest(true);
    let marker = launch + 9;
    let mut c = sp_cartridge(&cpu);
    advance(&mut c, marker - 1);
    assert_eq!(c.observe_cpu().register(20).unwrap() & 1, 1);
    assert_eq!(c.debug_registers().cause.unwrap() & IP2, 0);
    assert_eq!(c.run(budget(10)), interrupt(1));
    check_sp(&mut c, &cpu, marker, (2, 0));
}

fn busy_cpu(clocks: u32) -> u64 {
    let mut cpu = sp_setup(false);
    // Start a fresh line of known length before the SP task.
    cpu.extend([
        0x3c0a_a440, // VI
        0xad40_0000, // blank
        0x240c_0000 | (clocks - 1),
        0xad4c_001c, // VI_H_SYNC
        0x240c_0002,
    ]);
    let enable = cpu.len() as u64;
    cpu.push(0xad4c_0000); // VI_CTRL
    start_with_break_interrupt(&mut cpu);
    let first = cpu.len() as u64;
    // ADDIU s1, s1, 1 then BEQ zero,zero,loop with a NOP slot. None
    // needs the RSP or another line fill. Each turn takes three ticks.
    cpu.extend([0x2631_0001, 0x1000_fffe, 0]);
    let mut c = sp_cartridge(&cpu);
    advance(&mut c, enable);
    // NTSC video clocks at the enable store. Round the next line's
    // cumulative clock up to the first CPU tick that reaches it.
    let origin = c.observe_cpu().time.ticks() * 48_681_818 / 93_750_000;
    let next = ((origin + u64::from(clocks)) * 93_750_000).div_ceil(48_681_818);
    advance(&mut c, first - enable);
    let start = c.observe_cpu().time.ticks();
    let retired = c.stats().retired;
    let limit = (next - start).min(3072);
    // Stop just before the last lap. A branch always finishes its slot.
    let cut = (limit - 1) / 3 * 3;
    advance(&mut c, cut);
    assert_eq!(c.observe_cpu().register(17), Some(cut / 3));
    assert_eq!(c.rsp_retired(), Some(0));
    let tail = if limit - cut == 1 { 1 } else { 3 };
    assert_eq!(c.run(budget(10)), interrupt(tail));
    delivered(&c, CODE + 4 * (first + tail % 3), IP2);
    assert_eq!(c.exception_registers().time.ticks(), start + cut + tail);
    assert_eq!(c.stats().retired - retired, cut + tail);
    assert_eq!(c.rsp_retired(), Some(2));
    assert_eq!(c.state_digest(), ordinary(&cpu, first + cut + tail));
    limit
}

#[test]
fn a_busy_cpu_samples_sp_at_the_next_video_line_or_slice_limit() {
    assert!(busy_cpu(1024) < 3072);
    assert_eq!(busy_cpu(2048), 3072);
}

#[test]
fn bus_inputs_precede_cop0_effects_and_the_timer_vector() {
    use super::{bus, position::at};
    use pinch64_hybrid_machine::BusEvent;
    let mut cpu = TIMER.to_vec();
    cpu.extend([0x2610_0001, 0x2410_dead, STOP]);
    let mut c = payload(&cpu);
    let sink = bus::record(&mut c);
    advance(&mut c, 4);
    let t = c.observe_cpu().time.ticks();
    assert_eq!(c.run(budget(100)), interrupt(3));
    delivered(&c, CODE + 28, IP7);
    assert_eq!(c.observe_cpu().time.ticks(), t + 4);
    let (id, _, trace) = bus::finish(&mut c, sink);
    assert_eq!(id.at, at(7, 0));
    assert_eq!(trace.len(), 4);
    for ((segment, pos, event), (n, source)) in trace[..3].iter().zip([(1, 0x8001), (4, 0), (5, 1)])
    {
        assert_eq!((*segment, *pos), (1, at(n, 0)));
        let BusEvent::Cop0 {
            pc,
            time,
            lines,
            value,
            ..
        } = event
        else {
            panic!("{event:?}")
        };
        assert_eq!((*pc, *lines, *value), (CODE + 4 * n, 0, Some(source)));
        if n != 1 {
            assert_eq!(*time, t + (n - 4));
        }
    }
    assert_eq!(trace[3], (1, at(7, 0), BusEvent::Interrupt { lines: IP7 }));
}

#[test]
fn bus_orders_the_sp_interrupt_before_the_semaphore_read() {
    use super::{bus, position::at};
    use pinch64_hybrid_machine::BusEvent;
    let (cpu, launch) = sp_guest(false);
    let mut c = sp_cartridge(&cpu);
    advance(&mut c, launch + 6);
    let read = launch + 6;
    let sink = bus::record(&mut c);
    assert_eq!(c.run(budget(1)), interrupt(0));
    check_sp(&mut c, &cpu, read, (2, 0));
    let (_, _, trace) = bus::finish(&mut c, sink);
    assert_eq!(
        trace[0],
        (1, at(read, 0), BusEvent::Interrupt { lines: IP2 })
    );
    for i in 0..2 {
        assert_eq!(
            trace[1 + i],
            (
                1,
                at(read + i as u64, 0),
                BusEvent::Load {
                    pc: HANDLER + 4 * i as u64,
                    physical: 0x0404_001c,
                    bytes: (i as u32).to_be_bytes().to_vec(),
                }
            )
        );
    }
}

#[test]
fn fallback_record_separates_idle_time_from_budget_and_retirements() {
    let mut words = TIMER.to_vec();
    words[2] = 0x2409_001f; // T+64
    words.extend([0x1000_ffff, 0]);
    let mut c = payload(&words);
    let code = super::functions::prepare(super::LOAD, &words[..6]);
    assert!(c.start_fallback_record(code, 10));
    advance(&mut c, 4);
    let start = c.observe_cpu().time.ticks();
    advance(&mut c, 2);
    // The arm consumed three ticks. Charge just one budget unit for
    // the remaining 61 ticks. The unmapped idle pair does not retire.
    advance(&mut c, 1);
    assert_eq!(c.observe_cpu().time.ticks(), start + 64);
    assert_eq!(c.run(budget(1)), interrupt(0));
    assert_eq!(c.position(), super::position::at(6, 0));
    super::functions::share(&c, [3, 0, 3, 0]);
    let record = c.finish_fallback_record().unwrap();
    assert_eq!((record.idle_ticks, record.idle_budget), (61, 1));
    assert_eq!(record.words.len(), 3);
    for i in [1, 4, 5] {
        // only the MTC0s
        let pair = (super::LOAD + 4 * i as u32, words[i]);
        assert_eq!(record.words[&pair].stepped_inside, 1);
    }
}
