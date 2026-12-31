// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::{CartridgeImage, GuestTime};
use std::sync::Arc;

const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_8000_1000);
const LOOP: VirtualAddress = VirtualAddress(ENTRY.0 + 4);
const POLL_TEST: VirtualAddress = VirtualAddress(LOOP.0 + 4);
const AFTER: VirtualAddress = VirtualAddress(LOOP.0 + 16);
const PI_BASE: u64 = 0xffff_ffff_a460_0000;
const VI_BASE: u64 = 0xffff_ffff_a440_0000;
const DESTINATION: PhysicalAddress = PhysicalAddress(0x3000);
const PAYLOAD: [u8; 8] = [0xf0, 0x19, 0xc8, 0x37, 0xa6, 0x55, 0x84, 0x73];
const RETURN_ADDRESS: u64 = 0x1234_5678_9abc_def0;

fn test_cartridge() -> Arc<CartridgeImage> {
    let mut rom = vec![0; 0x1000 + PAYLOAD.len()];
    rom[..4].copy_from_slice(&CartridgeImage::Z64_SIGNATURE);
    rom[0x1000..].copy_from_slice(&PAYLOAD);
    Arc::new(CartridgeImage::from_bytes(rom).unwrap())
}

fn pi_poll() -> Machine {
    pi_poll_with_slot(0xdfbf_0038, RETURN_ADDRESS)
}

fn pi_poll_with_slot(slot: u32, stack_word: u64) -> Machine {
    let words = [
        0xdfbf_0038u32, // ld ra, 56(sp), warm the stack line
        0x8c62_0010,    // poll: lw v0, PI_STATUS(v1)
        0x3042_0003,    // andi v0, v0, 3
        0x1440_fffd,    // bne v0, zero, poll
        slot,
    ];
    let program: Vec<_> = words.into_iter().flat_map(u32::to_be_bytes).collect();
    let mut machine =
        Machine::load_kernel_test_program(PhysicalAddress(0x1000), ENTRY, &program).unwrap();
    machine.cop0.as_mut().unwrap().config |= 1; // Cached KSEG0.
    machine.cpu.gpr[3] = PI_BASE;
    machine.cpu.gpr[29] = 0xffff_ffff_8000_2000;
    machine.ram[0x2038..0x2040].copy_from_slice(&stack_word.to_be_bytes());
    assert_eq!(machine.run_integer_ir(request(1)).run.retired, 1);
    assert_eq!(machine.cpu.pc, LOOP);
    assert_eq!(machine.cpu.gpr[31], stack_word);
    machine.cpu_stall = Some(Default::default());

    machine.cartridge = Some(test_cartridge());
    machine.pi = Some(Pi::default());
    for (offset, value) in [
        (0x14, 64),            // Domain 1 latency
        (0x18, 18),            // Domain 1 pulse width
        (0x1c, 1),             // Eight-byte PI pages
        (0x20, 3),             // Domain 1 release time
        (0x00, DESTINATION.0), // PI_DRAM_ADDR
        (0x04, 0x1000_1000),   // PI_CART_ADDR
        (0x0c, 7),             // PI_WR_LEN, eight bytes
    ] {
        machine
            .write_word(VirtualAddress(PI_BASE + offset), value)
            .unwrap();
    }
    assert_eq!(pi_status(&machine), 1);
    machine
}

fn pi_status(machine: &Machine) -> u32 {
    machine
        .pi
        .as_ref()
        .unwrap()
        .read_word(PhysicalAddress(0x0460_0010))
        .unwrap()
}

fn vi_poll(target: u16, delay_slot: u32) -> Machine {
    let target = u32::from(target);
    let words = [
        0x3402_0000 | target, // ori v0, zero, target, warm the I-cache line
        0x8c62_0010,          // poll: lw v0, VI_CURRENT(v1)
        0x3842_0000 | target, // xori v0, v0, target
        0x1440_fffd,          // bne v0, zero, poll
        delay_slot,
    ];
    let program: Vec<_> = words.into_iter().flat_map(u32::to_be_bytes).collect();
    let mut machine =
        Machine::load_kernel_test_program(PhysicalAddress(0x1000), ENTRY, &program).unwrap();
    machine.cop0.as_mut().unwrap().config |= 1;
    machine.cpu.gpr[3] = VI_BASE;
    machine.cartridge = Some(test_cartridge()); // Include VI in the state digest.
    let mut vi = crate::vi::Vi::cartridge(crate::Television::Ntsc);
    vi.write(0, 2); // Enable 16-bit output.
    vi.write(6, 2); // Short interlaced field.
    vi.write(7, 1023); // 1024 VI clocks on ordinary lines.
    vi.write(8, 1028); // First active line's horizontal leap.
    machine.vi = Some(vi);
    assert_eq!(machine.run_integer_ir(request(1)).run.retired, 1);
    assert_eq!(machine.cpu.pc, LOOP);
    assert_eq!(machine.cpu.time.ticks(), 1);
    machine.cpu_stall = Some(Default::default());
    machine
}

fn request(instruction_budget: u64) -> RunRequest {
    RunRequest {
        stop_at: None,
        instruction_budget,
        event_at: None,
    }
}

fn check_run(
    candidate: &mut Machine,
    control: &mut Machine,
    request: RunRequest,
    exit: ExecutionExit,
    retired: u64,
) {
    let expected = RunReport { exit, retired };
    assert_eq!(control.run_integer_ir(request).run, expected);
    assert_eq!(candidate.run(request), expected);
    assert_eq!(candidate.state_digest(), control.state_digest());
}

#[test]
fn pi_poll_slot_interlocks_with_both_fields_of_the_next_load() {
    // Even an unchanged value interlocks when the following LW names
    // the register as its base (v1) or destination (v0).
    for (slot, value) in [(0xdfa3_0038, PI_BASE), (0xdfa2_0038, 1)] {
        let mut candidate = pi_poll_with_slot(slot, value);
        let mut control = Machine::new(ENTRY);
        control.restore(&candidate.snapshot());
        let start = candidate.cpu.time.ticks();
        // At tick 1 the first PI load owes 22 service + one use clock.
        // The next LW also interlocks with the slot LD, shifting its
        // issue phase to 2 and reducing its service to 21 clocks. Two
        // laps plus the next LD interlock and LW retirement take 56.
        let expected = RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: 9,
        };
        assert_eq!(control.run_integer_ir(request(9)).run, expected);
        assert_eq!(control.cpu.time.ticks(), start + 56);
        assert_eq!(candidate.run(request(9)), expected);
        assert_eq!(candidate.cpu.time.ticks(), start + 56);
        assert_eq!(candidate.cpu.pc, POLL_TEST);
        assert_eq!(candidate.cpu_stall.unwrap().pending, 22);
        assert_eq!(candidate.state_digest(), control.state_digest());
    }
}

#[test]
fn long_branch_into_pi_poll_preserves_the_slot_load_interlock() {
    let mut candidate = pi_poll_with_slot(0xdfa3_0038, PI_BASE); // ld v1, 56(sp)
    let branch = VirtualAddress(LOOP.0 + 92);
    candidate.ram[0x1060..0x1064].copy_from_slice(&0x1000_ffe8u32.to_be_bytes()); // b poll
    candidate.ram[0x1064..0x1068].copy_from_slice(&0x0120_4825u32.to_be_bytes()); // or t1,t1,zero
    candidate.cpu.pc = branch;
    candidate.cpu.gpr[2] = 1;
    candidate.fetch_instruction(branch).unwrap(); // Warm the incoming edge.
    let mut control = Machine::new(ENTRY);
    control.restore(&candidate.snapshot());
    let start = candidate.cpu.time.ticks();
    check_run(
        &mut candidate,
        &mut control,
        request(7),
        ExecutionExit::BudgetExhausted,
        7,
    );
    // Incoming branch and slot put the first LW at tick 3 (21+1
    // service/use clocks). After one 26-clock lap, the slot LD adds
    // one interlock before the next LW retires at tick 31.
    assert_eq!(candidate.cpu.time.ticks(), start + 30);
    assert_eq!(candidate.cpu_stall.unwrap().pending, 22);
}

#[test]
fn pi_status_poll_preserves_stalls_and_resamples_after_dma_completion() {
    let mut candidate = pi_poll();
    let mut control = Machine::new(ENTRY);
    control.restore(&candidate.snapshot());
    let start = candidate.cpu.time.ticks();

    // Each warm poll issues at phase 1: 4 retirements + 22 service
    // clocks + 1 use wait = 27 clocks. The tenth LW issues at offset
    // 243, the eleventh at 270. The DMA deadline is unchanged: 79 +
    // 4*23 RCP clocks plus setup/writeback = 274 CPU ticks. That LW
    // sampled the busy value before the deadline; the next poll at
    // offset 297 sees the published result, with its service still owed.
    for (offset, retired, stall, status, v0) in
        [(263, 37, 4, 1, 1), (274, 4, 20, 8, 1), (298, 4, 23, 8, 8)]
    {
        let at = GuestTime::from_ticks(start + offset);
        check_run(
            &mut candidate,
            &mut control,
            RunRequest {
                event_at: Some(at),
                ..request(100)
            },
            ExecutionExit::EventDue { at },
            retired,
        );
        assert_eq!(candidate.cpu.time, at);
        assert_eq!(candidate.cpu.pc, POLL_TEST);
        assert_eq!(candidate.cpu.delay_slot, None);
        assert_eq!(candidate.cpu_stall.unwrap().pending, stall);
        assert_eq!(candidate.cpu.gpr[2], v0);
        assert_eq!(candidate.cpu.gpr[31], RETURN_ADDRESS);
        assert_eq!(pi_status(&candidate), status);
        let data = if status == 1 { [0; 8] } else { PAYLOAD };
        assert_eq!(
            candidate.observe_bytes(DESTINATION, data.len()),
            Some(data.as_slice())
        );
    }
    assert!(candidate.idle_ticks_skipped() > 0);
    assert_eq!(control.idle_ticks_skipped(), 0);

    check_run(
        &mut candidate,
        &mut control,
        RunRequest {
            stop_at: Some(AFTER),
            ..request(100)
        },
        ExecutionExit::ReachedPc,
        3,
    );
    assert_eq!(candidate.cpu.time.ticks(), start + 324);
    assert_eq!(candidate.cpu.pc, AFTER);
    assert_eq!(candidate.cpu.gpr[2], 0);
}

#[test]
fn pi_status_poll_delivers_dma_interrupt_after_the_current_stall() {
    let mut candidate = pi_poll();
    let mi = candidate.mi.get_or_insert_with(Default::default);
    assert!(mi.write_word(PhysicalAddress(0x0430_000c), 0x0200)); // Unmask PI.
    candidate.cop0.as_mut().unwrap().status = 0x0401; // IE and IM2.
    let mut control = Machine::new(ENTRY);
    control.restore(&candidate.snapshot());
    let start = candidate.cpu.time.ticks();

    check_run(
        &mut candidate,
        &mut control,
        request(100),
        ExecutionExit::InterruptDelivered,
        41,
    );
    // The eleventh load retires at offset 271 and owes 23 clocks;
    // the DMA interrupt at offset 274 waits for that service.
    assert!(candidate.idle_ticks_skipped() > 0);
    assert_eq!(candidate.cpu.time.ticks(), start + 294);
    assert_eq!(candidate.cpu_stall.unwrap().pending, 0);
    assert_eq!(candidate.cpu.gpr[2], 1);
    assert_eq!(candidate.cpu.pc, VirtualAddress(0xffff_ffff_8000_0180));
    let cop0 = candidate.cop0.as_ref().unwrap();
    assert_eq!(cop0.epc, POLL_TEST);
    assert_eq!(
        cop0.cause(candidate.rcp_interrupt_requested()) & 0x8000_047c,
        0x0400
    ); // BD clear, IP2 set, ExcCode zero.
    assert_eq!(pi_status(&candidate), 8);
}

fn si_poll() -> Machine {
    // Four leading NOPs keep the last busy read at the transfer edge.
    let words = [0, 0, 0, 0, 0x8c62_0018u32, 0x3042_0003, 0x1440_fffd, 0];
    let program: Vec<_> = words.into_iter().flat_map(u32::to_be_bytes).collect();
    let mut candidate =
        Machine::load_kernel_test_program(PhysicalAddress(0x1000), ENTRY, &program).unwrap();
    candidate.cop0.as_mut().unwrap().config |= 1;
    candidate.cpu.gpr[3] = 0xffff_ffff_a480_0000;
    candidate.cpu_stall = Some(Default::default());
    candidate.cartridge = Some(test_cartridge()); // Include SI in the state digest.
    let mut si = Si::cartridge(None);
    assert!(si.write(
        0x10,
        0x1fc0_07c0,
        candidate.cpu.time,
        &candidate.ram,
        candidate.rdram_map(),
        true
    ));
    candidate.cartridge_si = Some(si);
    candidate
}

#[test]
fn si_status_poll_observes_upload_completion_in_a_load_stall() {
    let mut candidate = si_poll();
    let mut control = Machine::new(ENTRY);
    control.restore(&candidate.snapshot());

    // 44 cold fetch ticks, four NOPs and polls of 26 or 27 ticks issue the
    // next LW at tick 4690. The upload clears busy at 4,700 ticks inside
    // its service, and the LW after it sees the result.
    let at = GuestTime::from_ticks(4700);
    check_run(
        &mut candidate,
        &mut control,
        RunRequest {
            event_at: Some(at),
            ..request(1000)
        },
        ExecutionExit::EventDue { at },
        693,
    );
    assert_eq!(candidate.cpu.gpr[2], 1);
    assert_eq!(candidate.cpu_stall.unwrap().pending, 14);
    assert_eq!(
        candidate.cartridge_si.as_ref().unwrap().read(0x18),
        Some(0x1000)
    );
    assert!(candidate.idle_ticks_skipped() > 0);
    check_run(
        &mut candidate,
        &mut control,
        RunRequest {
            stop_at: Some(VirtualAddress(ENTRY.0 + 32)),
            ..request(10)
        },
        ExecutionExit::ReachedPc,
        7,
    );
    assert_eq!(candidate.cpu.time.ticks(), 4744);
    assert_eq!(candidate.cpu.gpr[2], 0);
}

fn poll_len(machine: &Machine, stop_at: Option<VirtualAddress>) -> Option<u64> {
    machine
        .fixed_status_poll_len(
            machine.cop0.as_ref().unwrap(),
            &RunRequest {
                stop_at,
                ..request(100)
            },
        )
        .map(|(width, _)| width)
}

#[test]
fn pi_status_poll_requires_stable_registers_and_unobserved_instructions() {
    let mut machine = pi_poll();
    machine.cpu.gpr[2] = 1;
    assert_eq!(poll_len(&machine, None), Some(4));
    for offset in [0, 4, 8, 12] {
        assert_eq!(
            poll_len(&machine, Some(VirtualAddress(LOOP.0 + offset))),
            None
        );
    }
    machine.cpu.gpr[31] ^= 1;
    assert_eq!(poll_len(&machine, None), None);
    machine.cpu.gpr[31] ^= 1;
    machine.cpu.gpr[29] += 1;
    assert_eq!(poll_len(&machine, None), None);
    machine.cpu.gpr[29] -= 1;
    machine.cpu.gpr[2] = 0;
    assert_eq!(poll_len(&machine, None), None);
    machine.cpu.gpr[2] = 1;
    machine.cop0.as_mut().unwrap().watch_lo = 2;
    assert_eq!(poll_len(&machine, None), None);
}

#[test]
fn vi_current_poll_resamples_after_line_and_field_transitions() {
    let mut candidate = vi_poll(1, 0);
    let mut control = Machine::new(ENTRY);
    control.restore(&candidate.snapshot());

    // The modeled blank interval is 2048 NTSC video clocks. The next line
    // follows the 1028-clock leap and wraps to line zero of the odd field.
    let ticks = |clocks: u64| (clocks * 93_750_000).div_ceil(48_681_818);
    let line = ticks(2048);
    let field = ticks(2048 + 1028);
    // LW issues every 27 ticks from tick 1: four instructions, 22 ticks
    // of VI service at this RCP phase and one for the dependent XORI.
    // LW number 147 samples line zero at tick 3943, one tick before the
    // next line. The odd field starts during an LW stall, after that LW
    // has sampled the old line.
    for (tick, retired, stall, loaded, current) in [
        (line, 585, 23, 0, 2),
        (line + 1, 0, 22, 0, 2),
        (line + 27, 4, 23, 2, 2),
        (field, 288, 14, 2, 1),
        (field + 27, 4, 14, 1, 1),
    ] {
        let at = GuestTime::from_ticks(tick);
        check_run(
            &mut candidate,
            &mut control,
            RunRequest {
                event_at: Some(at),
                ..request(700)
            },
            ExecutionExit::EventDue { at },
            retired,
        );
        assert_eq!(candidate.cpu.time, at);
        assert_eq!(candidate.cpu.pc, POLL_TEST);
        assert_eq!(candidate.cpu.delay_slot, None);
        assert_eq!(candidate.cpu_stall.unwrap().pending, stall);
        assert_eq!(candidate.cpu.gpr[2], loaded);
        let vi = candidate.vi.as_ref().unwrap();
        assert_eq!(vi.read(4), current);
        assert_eq!(vi.field_started_at(field), tick >= field);
    }
    assert!(candidate.idle_ticks_skipped() > 0);
    assert_eq!(control.idle_ticks_skipped(), 0);

    check_run(
        &mut candidate,
        &mut control,
        RunRequest {
            stop_at: Some(AFTER),
            ..request(100)
        },
        ExecutionExit::ReachedPc,
        3,
    );
    assert_eq!(candidate.cpu.time.ticks(), field + 27 + 14 + 3);
    assert_eq!(candidate.cpu.pc, AFTER);
    assert_eq!(candidate.cpu.gpr[2], 0);
}

#[test]
fn vi_current_poll_requires_a_taken_fixed_point_and_nop_slot() {
    let mut machine = vi_poll(1, 0);
    assert_eq!(poll_len(&machine, None), Some(4));
    assert_eq!(poll_len(&machine, Some(VirtualAddress(LOOP.0 + 12))), None);
    assert_eq!(poll_len(&vi_poll(0, 0), None), None); // Target already reached.
    assert_eq!(poll_len(&vi_poll(1, 0x2484_0001), None), None); // addiu a0, a0, 1
    machine.cpu.gpr[2] |= 1 << 32;
    assert_eq!(poll_len(&machine, None), None);
    machine.cpu.gpr[2] = 1;
    machine.cpu.gpr[3] = 0xffff_ffff_8440_0000; // Cached alias of VI_BASE.
    assert_eq!(poll_len(&machine, None), None);
}

fn ai_poll(slot: u32) -> Machine {
    let words = [
        0,           // warm the I-cache line
        0x8c62_000c, // lw v0, AI_STATUS(v1)
        0x0440_fffe, // bltz v0, -2
        slot,
    ];
    let program: Vec<_> = words.into_iter().flat_map(u32::to_be_bytes).collect();
    let mut machine =
        Machine::load_kernel_test_program(PhysicalAddress(0x1000), ENTRY, &program).unwrap();
    machine.cop0.as_mut().unwrap().config |= 1;
    machine.cpu.gpr[3] = 0xffff_ffff_a450_0000;
    machine.cartridge = Some(test_cartridge());
    assert_eq!(machine.run_integer_ir(request(1)).run.retired, 1);
    machine.cpu_stall = Some(Default::default());
    let mut ai = Ai::cartridge(crate::Television::Ntsc);
    for (offset, value) in [(0x10, 511), (0x14, 15), (8, 1), (4, 8), (4, 8)] {
        assert!(ai.write(offset, value, 1, machine.rdram_map()));
    }
    machine.cartridge_ai = Some(ai);
    machine
}

fn start_local_rsp(machine: &mut Machine, words: &[u32]) {
    let mut rsp = crate::rsp::Rsp::default();
    rsp.enable_cpu_clock();
    for (i, &word) in words.iter().enumerate() {
        assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000 + 4 * i as u32), word));
    }
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0010), 1));
    machine.rsp = Some(rsp);
}

// addiu at,at,1; j 0; nop. Count every trip around the loop.
const RSP_COUNTER: [u32; 3] = [0x2421_0001, 0x0800_0000, 0];

#[test]
fn full_ai_poll_resamples_after_the_last_stereo_frame() {
    for running in [false, true] {
        let mut candidate = ai_poll(0);
        if running {
            start_local_rsp(&mut candidate, &RSP_COUNTER);
        }
        let mut control = Machine::new(ENTRY);
        control.restore(&candidate.snapshot());

        // LW issues at tick 1 and then alternately 26 and 25 ticks later,
        // as the AI service takes 22 or 21 ticks at the RCP phase, plus
        // one for the dependent BLTZ. The second stereo frame after 1024
        // NTSC clocks drains the first buffer, nine ticks into LW number
        // 78 at tick 1965.
        let at = GuestTime::from_ticks(2 + (1024_u64 * 93_750_000).div_ceil(48_681_818));
        check_run(
            &mut candidate,
            &mut control,
            RunRequest {
                event_at: Some(at),
                ..request(300)
            },
            ExecutionExit::EventDue { at },
            77 * 3 + 1,
        );
        assert_eq!(candidate.cpu.time, at);
        assert_eq!(candidate.cpu.pc, POLL_TEST);
        assert_eq!(candidate.cpu_stall.unwrap().pending, 14);
        assert_eq!(candidate.cpu.gpr[2], 0xffff_ffff_c310_0001);
        assert_eq!(
            candidate.cartridge_ai.as_ref().unwrap().read(12),
            Some(0x4310_0000)
        );
        check_run(
            &mut candidate,
            &mut control,
            RunRequest {
                stop_at: Some(VirtualAddress(LOOP.0 + 12)),
                ..request(10)
            },
            ExecutionExit::ReachedPc,
            5,
        );
        // BLTZ and NOP, then an LW issued at tick 1990 that owes 22 + 1.
        assert_eq!(candidate.cpu.time.ticks(), at.ticks() + 14 + 2 + 24 + 2);
        assert_eq!(candidate.cpu.gpr[2], 0x4310_0000);
        assert_eq!(control.idle_ticks_skipped(), 0);
        assert!(candidate.idle_ticks_skipped() > 0, "running RSP: {running}");
    }
}

#[test]
fn status_load_stalls_consume_the_local_rsp_lead() {
    // PI includes an unchanged cached load in its slot. SI has four
    // NOPs and 44 cold fetch clocks. Each nominal PI, SI or VI poll
    // costs 4 + 21 or 22 + 1, by phase.
    for (mut candidate, prefix, period, retired, pending) in [
        (pi_poll(), 0, 27, 17, 15),
        (si_poll(), 48, 26, 21, 17),
        (vi_poll(1, 0), 0, 27, 17, 15),
    ] {
        start_local_rsp(&mut candidate, &RSP_COUNTER);
        let mut control = Machine::new(ENTRY);
        control.restore(&candidate.snapshot());
        let at = GuestTime::from_ticks(candidate.cpu.time.ticks() + prefix + 4 * period + 9);
        check_run(
            &mut candidate,
            &mut control,
            RunRequest {
                event_at: Some(at),
                ..request(100)
            },
            ExecutionExit::EventDue { at },
            retired,
        );
        assert!(candidate.idle_ticks_skipped() > 0);
        assert_eq!(candidate.cpu_stall.unwrap().pending, pending);
    }
}

#[test]
fn full_ai_poll_leaves_the_first_external_rsp_issue_to_its_tick() {
    // At CPU tick 135 the RSP issues its 90th instruction, BREAK.
    // LW number six issued at tick 129, sampled the full FIFO and owes
    // 21 + 1 ticks through tick 152.
    let mut microcode = [0; 90];
    microcode[89] = 0x0d;
    for tick in [134, 135, 151] {
        let mut candidate = ai_poll(0);
        start_local_rsp(&mut candidate, &microcode);
        let mut control = Machine::new(ENTRY);
        control.restore(&candidate.snapshot());
        let at = GuestTime::from_ticks(tick);
        check_run(
            &mut candidate,
            &mut control,
            RunRequest {
                event_at: Some(at),
                ..request(40)
            },
            ExecutionExit::EventDue { at },
            16,
        );
        assert!(candidate.idle_ticks_skipped() > 0);
        assert_eq!(candidate.cpu_stall.unwrap().pending, (152 - tick) as u32);
        assert_eq!(
            candidate.rsp.as_ref().unwrap().cpu_clock_idle(),
            tick >= 135
        );
    }
}

#[test]
fn full_ai_poll_requires_the_exact_signed_load_and_unobserved_nop_slot() {
    let mut machine = ai_poll(0);
    // A positive, zero-extended status cannot stand in for LW.
    machine.cpu.gpr[2] = 0xc310_0001;
    assert_eq!(poll_len(&machine, None), None);
    machine.cpu.gpr[2] = 0xffff_ffff_c310_0000; // Stale low bit.
    assert_eq!(poll_len(&machine, None), None);
    machine.cpu.gpr[2] = 0xffff_ffff_c310_0001;
    assert_eq!(poll_len(&machine, None), Some(3));
    for offset in [0, 4, 8] {
        assert_eq!(
            poll_len(&machine, Some(VirtualAddress(LOOP.0 + offset))),
            None
        );
    }
    machine.cpu.gpr[3] = 0xffff_ffff_8450_0000; // Cached alias.
    assert_eq!(poll_len(&machine, None), None);
    let mut changing = ai_poll(0x2484_0001); // addiu a0,a0,1
    changing.cpu.gpr[2] = 0xffff_ffff_c310_0001;
    assert_eq!(poll_len(&changing, None), None);
}
