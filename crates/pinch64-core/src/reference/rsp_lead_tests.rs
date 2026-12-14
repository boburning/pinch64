// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::{GuestTime, rsp::Rsp};

const LOAD: PhysicalAddress = PhysicalAddress(0x1000);
const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_8000_1000);

/// Counts in DMEM, reads a CPU-written word back and mixes in vector work.
const MICROCODE: [u32; 8] = [
    0x2508_0001, // addiu t0, t0, 1
    0xac08_0000, // sw t0, 0(zero)
    0x8c09_0008, // lw t1, 8(zero)
    0x0149_5021, // addu t2, t2, t1
    0xac0a_0004, // sw t2, 4(zero)
    0x4a02_0850, // vadd v1, v1, v2
    0x0800_0000, // j 0
    0,
];

/// The CPU reads the uncached SP address `observed` after `delay`
/// iterations of a cached loop with stalling loads, and writes what it
/// read to DMEM 8.
fn machine(observed: u32, delay: u16) -> Machine {
    let program: Vec<u8> = [
        0x3c08_a400,                       // lui t0, 0xa400
        0x3c0c_a400 | (observed >> 16),    // lui t4, observed page
        0x3c0e_8000,                       // lui t6, 0x8000
        0x8d89_0000 | (observed & 0xffff), // lw t1, observed(t4)
        0xad09_0008,                       // sw t1, 8(t0)
        0x240b_0000 | u32::from(delay),    // addiu t3, zero, delay
        0x2718_0010,                       // addiu t8, t8, 16
        0x3318_1ff0,                       // andi t8, t8, 0x1ff0
        0x01d8_7821,                       // addu t7, t6, t8
        // Two lines 8 KiB apart share a D-cache index, so both miss.
        0x8ded_0000, // lw t5, 0(t7)
        0x8ded_2000, // lw t5, 0x2000(t7)
        0x256b_ffff, // addiu t3, t3, -1
        0x1560_fff9, // bne t3, zero, -7
        0,           // nop
        0x1000_fff4, // beq zero, zero, -12
        0,           // nop
    ]
    .into_iter()
    .flat_map(u32::to_be_bytes)
    .collect();
    let mut machine = Machine::load_kernel_test_program(LOAD, ENTRY, &program).unwrap();
    machine.cop0.as_mut().unwrap().config |= 1; // Cached KSEG0.
    machine.cpu_stall = Some(Default::default());
    let mut rsp = Rsp::default();
    rsp.enable_cpu_clock();
    for (index, word) in MICROCODE.into_iter().enumerate() {
        assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000 + 4 * index as u32), word));
    }
    // Clear halt and broke.
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0010), 5));
    machine.rsp = Some(rsp);
    machine
}

/// The lockstep integer IR engine is the oracle for the leading reference.
/// Leads run on the CPU's thread and on the worker thread.
const WORKER: [bool; 2] = [false, true];

fn compare(observed: u32, delay: u16) {
    for worker in WORKER {
        compare_with(observed, delay, worker);
    }
}

fn compare_with(observed: u32, delay: u16, worker: bool) {
    let start = machine(observed, delay).snapshot();
    let mut candidate = Machine::new(ENTRY);
    candidate.restore(&start);
    candidate.set_rsp_worker(worker);
    let mut control = Machine::new(ENTRY);
    control.restore(&start);
    for (index, mut request) in requests().into_iter().enumerate() {
        if let Some(at) = request.event_at {
            request.event_at = Some(GuestTime::from_ticks(control.cpu.time.ticks() + at.ticks()));
        }
        let expected = control.run_integer_ir(request).run;
        assert_eq!(
            candidate.run(request),
            expected,
            "worker {worker} request {index}"
        );
        assert_eq!(
            candidate.state_digest(),
            control.state_digest(),
            "worker {worker} request {index}"
        );
    }
    assert!(candidate.rsp_lead_has_led(), "the RSP led the CPU");
    // A CPU that observes every few ticks keeps leads short and on its own
    // thread.
    let posted = candidate.rsp_lead.posts > 0;
    assert!(worker || !posted, "no worker leads unless enabled");
    assert!(posted || !worker || delay < 40, "worker leads ran");
    assert!(!candidate.rsp_lead_ahead_of(GuestTime::from_ticks(0)));
}

fn requests() -> Vec<RunRequest> {
    let mut requests = Vec::new();
    for (budget, event) in [
        (4000, None),
        (1, None),
        (7000, Some(2500)),
        (333, Some(40_000)),
    ] {
        requests.push(RunRequest {
            stop_at: None,
            instruction_budget: budget,
            event_at: event.map(GuestTime::from_ticks),
        });
    }
    requests
}

#[test]
fn cpu_reads_and_writes_of_dmem_see_the_lockstep_rsp() {
    for delay in [1, 3, 40, 700] {
        compare(0, delay);
    }
}

#[test]
fn cpu_reads_of_sp_status_and_pc_see_the_lockstep_rsp() {
    // SP_STATUS in the 0x0404 page and SP_PC in the 0x0408 page.
    for observed in [0x4_0010, 0x8_0000] {
        for delay in [1, 200] {
            compare(observed, delay);
        }
    }
}

/// The CPU idles in a cached `b .` while the RSP starts a DMA into DMEM and
/// keeps counting. A lead can start when the DMA completes inside the active
/// idle window; the window must not project those ticks again.
#[test]
fn a_lead_started_inside_an_active_idle_window_is_not_projected_again() {
    for length in [0x1ff, 0x1f7, 0x1ef, 0x1e7, 0x1df, 0xff, 0xf7, 0xef] {
        let mut microcode = vec![
            0x340a_0000 | length, // ori t2, zero, length
            0x4080_0000,          // mtc0 zero, SP_MEM_ADDR
            0x4080_0800,          // mtc0 zero, SP_DRAM_ADDR
            0x408a_1000,          // mtc0 t2, SP_RD_LEN
        ];
        microcode.extend([0x2508_0001; 24]); // addiu t0, t0, 1
        let lp = microcode.len() as u32;
        microcode.extend([
            0x256b_0001,      // addiu t3, t3, 1
            0xac0b_0100,      // sw t3, 0x100(zero)
            0x0800_0000 | lp, // j loop
            0,
        ]);
        let program: Vec<u8> = [IDLE_BRANCH, 0]
            .into_iter()
            .flat_map(u32::to_be_bytes)
            .collect();
        let mut machine = Machine::load_kernel_test_program(LOAD, ENTRY, &program).unwrap();
        machine.cop0.as_mut().unwrap().config |= 1; // Cached KSEG0.
        let mut rsp = Rsp::default();
        rsp.enable_cpu_clock();
        for (index, word) in microcode.into_iter().enumerate() {
            assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000 + 4 * index as u32), word));
        }
        assert!(rsp.write_reg(PhysicalAddress(0x0404_0010), 5));
        machine.rsp = Some(rsp);
        let start = machine.snapshot();
        for (budget, worker) in [50, 400, 3000, 5000]
            .into_iter()
            .flat_map(|budget| WORKER.map(|worker| (budget, worker)))
        {
            let mut candidate = Machine::new(ENTRY);
            candidate.restore(&start);
            candidate.set_rsp_worker(worker);
            let mut control = Machine::new(ENTRY);
            control.restore(&start);
            for _ in 0..2 {
                let request = RunRequest {
                    stop_at: None,
                    instruction_budget: budget,
                    event_at: None,
                };
                let expected = control.run_integer_ir(request).run;
                assert_eq!(candidate.run(request), expected, "length {length:#x}");
                assert_eq!(
                    candidate.state_digest(),
                    control.state_digest(),
                    "length {length:#x} budget {budget} worker {worker}"
                );
            }
        }
    }
}

/// The CPU submits RDP commands from DMEM over XBUS while the RSP rewrites
/// them; each fetch must see the lockstep DMEM.
#[test]
fn cpu_xbus_submissions_fetch_the_lockstep_dmem() {
    const S3: u32 = 19;
    const S4: u32 = 20;
    let itype =
        |op: u32, rs: u32, rt: u32, imm: u32| op << 26 | rs << 21 | rt << 16 | (imm & 0xffff);
    for delay in [1, 2, 5, 20, 100] {
        let program: Vec<u8> = [
            itype(0x0f, 0, S3, 0xa410),  // lui s3, 0xa410 (DPC)
            itype(0x0f, 0, S4, 0x8000),  // lui s4, 0x8000
            itype(0x09, 0, 24, delay),   // loop: addiu t8, zero, delay
            itype(0x23, S4, 9, 0x100),   // lw t1, 0x100(s4)
            itype(0x23, S4, 9, 0x2100),  // lw t1, 0x2100(s4): both miss
            itype(0x09, 24, 24, 0xffff), // addiu t8, t8, -1
            itype(0x05, 24, 0, 0xfffc),  // bne t8, zero, -4
            0,
            itype(0x0d, 0, 8, 2),      // ori t0, zero, 2
            itype(0x2b, S3, 8, 0x0c),  // DPC_STATUS: set XBUS
            itype(0x2b, S3, 0, 0),     // DPC_START = 0
            itype(0x0d, 0, 8, 8),      // ori t0, zero, 8
            itype(0x2b, S3, 8, 4),     // DPC_END = 8
            itype(0x0d, 0, 8, 1),      // ori t0, zero, 1
            itype(0x2b, S3, 8, 0x0c),  // DPC_STATUS: clear XBUS
            itype(0x04, 0, 0, 0xfff2), // b loop
            0,
        ]
        .into_iter()
        .flat_map(u32::to_be_bytes)
        .collect();
        let mut machine = Machine::load_kernel_test_program(LOAD, ENTRY, &program).unwrap();
        machine.cop0.as_mut().unwrap().config |= 1; // Cached KSEG0.
        machine.cpu_stall = Some(Default::default());
        machine.mi = Some(crate::mi::MipsInterface::default());
        machine.dp = Some(crate::dp::Dpc::default());
        let mut rsp = Rsp::default();
        rsp.enable_cpu_clock();
        let microcode = [
            0x2508_0001, // addiu t0, t0, 1
            0x3c09_2600, // lui t1, 0x2600: a sync-load command
            0x0109_5025, // or t2, t0, t1
            0xac0a_0000, // sw t2, 0(zero)
            0xac08_0004, // sw t0, 4(zero)
            0x0800_0000, // j 0
            0,
        ];
        for (index, word) in microcode.into_iter().enumerate() {
            assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000 + 4 * index as u32), word));
        }
        assert!(rsp.write_local_word(PhysicalAddress(0x0400_0000), 0x2600_0000));
        assert!(rsp.write_reg(PhysicalAddress(0x0404_0010), 5));
        machine.rsp = Some(rsp);
        machine.cpu.time = GuestTime::from_ticks(1);
        let start = machine.snapshot();
        for worker in WORKER {
            let mut candidate = Machine::new(ENTRY);
            candidate.restore(&start);
            candidate.set_rsp_worker(worker);
            let mut control = Machine::new(ENTRY);
            control.restore(&start);
            for index in 0..6 {
                let request = RunRequest {
                    stop_at: None,
                    instruction_budget: 3000,
                    event_at: None,
                };
                let expected = control.run_integer_ir(request).run;
                assert_eq!(
                    candidate.run(request),
                    expected,
                    "delay {delay} worker {worker} request {index}"
                );
                assert_eq!(
                    candidate.take_rdp_commands(),
                    control.take_rdp_commands(),
                    "delay {delay} worker {worker} request {index}"
                );
                assert_eq!(candidate.state_digest(), control.state_digest());
            }
        }
    }
}

/// An unsupported RSP instruction inside a lead stops the request at the
/// same tick, with the same state, as lockstep clocking.
#[test]
fn an_unsupported_rsp_instruction_inside_a_lead_stops_at_the_lockstep_tick() {
    const UNSUPPORTED: u32 = 0xec00_0000;
    for count in [0, 1, 2, 5, 40, 300, 1000, 3000] {
        let mut microcode = vec![0x2508_0001; count]; // addiu t0, t0, 1
        microcode.push(UNSUPPORTED);
        let mut start = machine(0x4_0010, 700);
        let rsp = start.rsp.as_mut().unwrap();
        for (index, word) in microcode.into_iter().enumerate() {
            assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000 + 4 * index as u32), word));
        }
        let start = start.snapshot();
        for worker in WORKER {
            let mut candidate = Machine::new(ENTRY);
            candidate.restore(&start);
            candidate.set_rsp_worker(worker);
            let mut control = Machine::new(ENTRY);
            control.restore(&start);
            let request = RunRequest {
                stop_at: None,
                instruction_budget: 20_000,
                event_at: None,
            };
            let expected = control.run_integer_ir(request).run;
            assert!(
                matches!(
                    expected.exit,
                    ExecutionExit::RspUnsupportedInstruction { .. }
                ),
                "{expected:?}"
            );
            assert_eq!(
                candidate.run(request),
                expected,
                "count {count} worker {worker}"
            );
            assert_eq!(candidate.state_digest(), control.state_digest());
        }
    }
}

/// A worker that stalls (as on an oversubscribed host) has its leads taken
/// back to the CPU's thread with the same results.
#[test]
fn stalled_worker_leads_return_to_the_cpu_thread() {
    for (observed, delay) in [(0, 700), (0x4_0010, 200), (0x8_0000, 40)] {
        let start = machine(observed, delay).snapshot();
        let mut candidate = Machine::new(ENTRY);
        candidate.restore(&start);
        candidate.rsp_lead.slow_worker = true;
        candidate.set_rsp_worker(true);
        let mut control = Machine::new(ENTRY);
        control.restore(&start);
        for (index, mut request) in requests().into_iter().enumerate() {
            if let Some(at) = request.event_at {
                request.event_at =
                    Some(GuestTime::from_ticks(control.cpu.time.ticks() + at.ticks()));
            }
            let expected = control.run_integer_ir(request).run;
            assert_eq!(candidate.run(request), expected, "request {index}");
            assert_eq!(candidate.state_digest(), control.state_digest());
        }
        assert!(
            candidate.rsp_lead.take_backs > 0,
            "a stalled lead was taken back"
        );
    }
}
