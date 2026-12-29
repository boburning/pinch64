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
    with_program(observed, delay, &MICROCODE)
}

fn with_program(observed: u32, delay: u16, words: &[u32]) -> Machine {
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
    scheduled(&program, words)
}

fn scheduled(program: &[u8], words: &[u32]) -> Machine {
    let mut machine = Machine::load_kernel_test_program(LOAD, ENTRY, program).unwrap();
    machine.cop0.as_mut().unwrap().config |= 1; // Cached KSEG0.
    machine.cpu_stall = Some(Default::default());
    let mut rsp = Rsp::default();
    rsp.enable_cpu_clock();
    for (index, word) in words.iter().copied().enumerate() {
        assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000 + 4 * index as u32), word));
    }
    // Clear halt and broke.
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0010), 5));
    machine.rsp = Some(rsp);
    machine
}

#[test]
fn lead_retry_can_extend_past_the_last_guest_tick() {
    let mut candidate = machine(0, 1);
    candidate.dp = Some(crate::dp::Dpc::with_intakes(0, &[(u64::MAX, 0x100, 1)]));
    candidate.cpu.time = GuestTime::from_ticks(u64::MAX - 3);
    candidate.rsp_lead.open(true, None);
    assert!(candidate.start_rsp_lead());
    assert_eq!(candidate.rsp_lead.through(), u64::MAX);
    candidate.catch_up_rsp_lead(true);
    candidate.rsp_lead.close();
}

/// The lockstep integer IR engine is the oracle for the leading reference.
pub(super) fn compare(
    observed: u32,
    delay: u16,
    run: impl FnMut(&mut Machine, RunRequest) -> RunReport,
) {
    compare_from(&machine(observed, delay), run);
}

fn compare_from(guest: &Machine, mut run: impl FnMut(&mut Machine, RunRequest) -> RunReport) {
    let start = guest.snapshot();
    let mut candidate = Machine::new(ENTRY);
    candidate.restore(&start);
    let mut control = Machine::new(ENTRY);
    control.restore(&start);
    for (index, mut request) in requests().into_iter().enumerate() {
        if let Some(at) = request.event_at {
            request.event_at = Some(GuestTime::from_ticks(control.cpu.time.ticks() + at.ticks()));
        }
        let expected = control.run_integer_ir(request).run;
        assert_eq!(run(&mut candidate, request), expected, "request {index}");
        assert_eq!(
            candidate.state_digest(),
            control.state_digest(),
            "request {index}"
        );
    }
    assert!(candidate.rsp_lead.has_led(), "the RSP led the CPU");
    assert!(!candidate.rsp_lead.ahead_of(GuestTime::from_ticks(0)));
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
        compare(0, delay, Machine::run);
    }
}

#[test]
fn cpu_reads_of_sp_status_and_pc_see_the_lockstep_rsp() {
    // SP_STATUS in the 0x0404 page and SP_PC in the 0x0408 page.
    for observed in [0x4_0010, 0x8_0000] {
        for delay in [1, 200] {
            compare(observed, delay, Machine::run);
        }
    }
}

#[test]
fn status_polls_keep_local_ticks_and_see_each_external_issue_on_time() {
    // Set SIG0 at tick 5 or start a DMA. BREAK follows at tick 6.
    for (boundary, bits) in [
        (0x4088_2000, 0x80), // mtc0 t0, SP_STATUS
        (0x4080_1000, 0x04), // mtc0 zero, SP_RD_LEN
    ] {
        let mut guest = with_program(
            0x4_0010,
            1,
            &[
                0x3408_0400, // ori t0, zero, 0x400
                0xac08_0000, // sw t0, 0(zero)
                boundary,
                0x0000_000d, // break
            ],
        );
        // Begin with InterruptOnBreak and SIG7 set.
        assert!(
            guest
                .rsp
                .as_mut()
                .unwrap()
                .write_reg(Rsp::SP_STATUS, 0x0100_0100)
        );
        guest.rsp_lead.open(true, None);
        for tick in 2..=6 {
            guest.cpu.time = GuestTime::from_ticks(tick);
            guest.advance_rsp_clock().unwrap();
            let expected =
                0x4040 | if tick >= 5 { bits } else { 0 } | if tick == 6 { 3 } else { 0 };
            for address in [Rsp::SP_STATUS, PhysicalAddress(0x0407_fff0)] {
                assert_eq!(
                    guest.read_uncached_word(
                        VirtualAddress(0xffff_ffff_a000_0000 | u64::from(address.0)),
                        address,
                        Access::Load
                    ),
                    Ok(expected),
                    "tick {tick}"
                );
                if tick < 4 {
                    assert_eq!(guest.rsp_lead.through(), 4);
                }
            }
            assert_eq!(guest.rsp.as_ref().unwrap().interrupt_pending(), tick == 6);
        }
        guest.catch_up_rsp_lead(false);
        guest.rsp_lead.close();
    }
}

#[test]
fn a_poll_samples_before_break_on_the_same_tick() {
    let program: Vec<u8> = [
        0x8d09_0010u32, // lw t1, SP_STATUS(t0)
        0x312a_0001,    // andi t2, t1, HALT
        0x1140_fffd,    // beq t2, zero, poll
        0,
    ]
    .into_iter()
    .flat_map(u32::to_be_bytes)
    .collect();
    let mut task = [0; 37];
    task[0] = 0x3408_0400; // ori t0, zero, SET_SIG0
    task[35] = 0x4088_2000; // mtc0 t0, SP_STATUS at tick 54
    task[36] = 0x0000_000d; // BREAK at tick 56
    let mut guest = scheduled(&program, &task);
    guest.cpu.time = GuestTime::from_ticks(1);
    guest.cpu.gpr[8] = 0xffff_ffff_a404_0000;
    guest.fetch_instruction(ENTRY).unwrap();
    let mut control = Machine::new(ENTRY);
    control.restore(&guest.snapshot());

    // Four retirements, a long read (22) and immediate use (1) keep
    // each LW at residue 1. The first three samples retire at ticks 2,
    // 29 (inside a lead) and 56. The third sees SIG0 alone. HALT and
    // BROKE reach the fourth at tick 83.
    for (budget, tick, sample) in [(9, 56, 0x80), (4, 83, 0x83)] {
        let request = RunRequest {
            instruction_budget: budget,
            stop_at: None,
            event_at: None,
        };
        let result = guest.run(request);
        assert_eq!(result, control.run_integer_ir(request).run);
        assert_eq!(result.retired, budget);
        assert_eq!(guest.cpu.time.ticks(), tick);
        assert_eq!(guest.cpu.gpr[9], sample);
        assert_eq!(guest.cpu_stall.unwrap().pending, 22 + 1);
        assert_eq!(guest.state_digest(), control.state_digest());
    }
    assert!(guest.rsp_lead.has_led());
}

#[test]
fn a_cpu_status_write_after_a_poll_can_still_halt_before_a_projected_store() {
    let mut guest = machine(0x4_0010, 1);
    #[cfg(feature = "native-rsp")]
    guest.enable_rsp_issue_stats();
    guest.cpu.time = GuestTime::from_ticks(2);
    guest.rsp_lead.open(true, None);
    assert!(guest.start_rsp_lead());
    let address = VirtualAddress(0xffff_ffff_a404_0010);
    assert_eq!(
        guest.read_uncached_word(address, Rsp::SP_STATUS, Access::Load),
        Ok(0)
    );
    assert!(guest.rsp_lead.ahead_of(guest.cpu.time));
    guest
        .write_uncached_word(address, Rsp::SP_STATUS, 2)
        .unwrap();
    guest.rsp_lead.close();
    #[cfg(feature = "native-rsp")]
    {
        // The lead ran whole blocks. Only the initial ADDIU survived.
        assert!(guest.rsp_block_stats().segment_calls > 0);
        assert_eq!(
            guest.rsp_issue_stats(),
            Some(crate::RspIssueStats {
                outside: 1,
                ..Default::default()
            })
        );
    }
    let rsp = guest.rsp.as_mut().unwrap();
    assert_eq!(rsp.read_reg(Rsp::SP_STATUS), Some(1));
    assert_eq!(rsp.read_reg(PhysicalAddress(0x0408_0000)), Some(4));
    assert_eq!(rsp.read_local_word(PhysicalAddress(0x0400_0000)), Some(0));
}

#[cfg(feature = "native-rsp")]
#[test]
fn a_cpu_signal_replaces_the_status_in_a_discarded_block() {
    let mut guest = with_program(
        0,
        1,
        &[
            0x4000_2000, // mfc0 zero, SP_STATUS, outside the block
            0x2408_ffff, // addiu t0, zero, -1
            0x4008_2000, // mfc0 t0, SP_STATUS
            0xac08_0000, // sw t0, 0(zero)
            0x0000_000d, // BREAK
        ],
    );
    let word = PhysicalAddress(0x0400_0000);
    assert!(guest.rsp.as_mut().unwrap().write_local_word(word, 1));
    guest.enable_rsp_issue_stats();
    guest.cpu.time = GuestTime::from_ticks(2);
    guest.rsp_lead.open(true, None);
    assert!(guest.start_rsp_lead());
    assert_eq!(guest.rsp.as_ref().unwrap().read_local_word(word), Some(0));
    assert_eq!(guest.rsp_block_stats().runs, 1);

    // Only the read to r0 was due at tick two. A CPU write of SET_SIG7
    // rolls the entire block back, including its dependent DMEM store.
    guest
        .write_uncached_word(
            VirtualAddress(0xffff_ffff_a404_0010),
            Rsp::SP_STATUS,
            1 << 24,
        )
        .unwrap();
    guest.rsp_lead.close();
    assert_eq!(guest.rsp.as_ref().unwrap().read_local_word(word), Some(1));
    assert_eq!(
        guest.rsp_issue_stats(),
        Some(crate::RspIssueStats {
            outside: 1,
            ..Default::default()
        })
    );

    let mut control = Machine::new(ENTRY);
    control.restore(&guest.snapshot());
    let request = RunRequest {
        instruction_budget: 3,
        stop_at: None,
        event_at: None,
    };
    assert_eq!(guest.run(request), control.run_integer_ir(request).run);
    assert_eq!(guest.state_digest(), control.state_digest());
    assert_eq!(
        guest.rsp.as_ref().unwrap().read_local_word(word),
        Some(0x4000)
    );
    assert_eq!(
        (
            guest.rsp_block_stats().compiled,
            guest.rsp_block_stats().runs
        ),
        // The replay enters after the read to r0.
        (2, 2)
    );
}

#[cfg(feature = "native-rsp")]
#[test]
fn rsp_issue_counts_survive_restore_and_exclude_failed_leads_and_retries() {
    const BAD: u32 = 0xfc00_0000;
    let mut guest = with_program(0, 1, &[0, 0, 0, BAD]);
    let start = guest.snapshot();
    let bytes = guest.snapshot_bytes();
    assert_eq!(guest.rsp_issue_stats(), None);
    guest.enable_rsp_issue_stats();
    assert_eq!(guest.snapshot_bytes(), bytes);
    guest.cpu.time = GuestTime::from_ticks(2);
    guest.rsp_lead.open(true, None);
    assert!(!guest.start_rsp_lead());
    guest.rsp_lead.close();
    assert!(guest.rsp_block_stats().segment_calls > 0);
    assert_eq!(guest.rsp_issue_stats(), Some(Default::default()));

    guest.set_native_rsp(false);
    guest.restore(&start);
    for completed in [3, 6] {
        // Three NOPs succeed. The fourth word fails, including on retry.
        for _ in 0..2 {
            assert_eq!(
                guest.run(requests()[0]).exit,
                ExecutionExit::RspUnsupportedInstruction { pc: 12, word: BAD }
            );
            guest.enable_rsp_issue_stats();
            assert_eq!(
                guest.rsp_issue_stats(),
                Some(crate::RspIssueStats {
                    outside: completed,
                    ..Default::default()
                })
            );
        }
        guest.restore(&start);
        assert_eq!(guest.rsp_issue_stats().unwrap().outside, completed);
        guest.restore_owned(crate::Snapshot::from_bytes(&bytes, &guest).unwrap());
        assert_eq!(guest.rsp_issue_stats().unwrap().outside, completed);
        assert_eq!(guest.snapshot_bytes(), bytes);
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
        for budget in [50, 400, 3000, 5000] {
            let mut candidate = Machine::new(ENTRY);
            candidate.restore(&start);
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
                    "length {length:#x} budget {budget}"
                );
            }
        }
    }
}

/// The CPU submits RDP commands from DMEM over XBUS while the RSP rewrites
/// them; each fetch must see the lockstep DMEM.
#[test]
fn cpu_xbus_submissions_fetch_the_lockstep_dmem() {
    compare_xbus(Machine::run);
}

pub(super) fn compare_xbus(mut run: impl FnMut(&mut Machine, RunRequest) -> RunReport) {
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
        let mut candidate = Machine::new(ENTRY);
        candidate.restore(&start);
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
                run(&mut candidate, request),
                expected,
                "delay {delay} request {index}"
            );
            assert_eq!(
                candidate.take_rdp_commands(),
                control.take_rdp_commands(),
                "delay {delay} request {index}"
            );
            assert_eq!(candidate.state_digest(), control.state_digest());
        }
    }
}

#[test]
fn a_cpu_semaphore_read_precedes_later_local_test_and_set_operations() {
    let mut guest = with_program(
        0x4_001c,
        3,
        &[
            0x4008_2000, // mfc0 t0, SP_STATUS
            0x4009_3800, // mfc0 t1, SP_SEMAPHORE
            0x400a_3800, // mfc0 t2, SP_SEMAPHORE
            0x4080_3800, // mtc0 zero, SP_SEMAPHORE
            0x400b_3800, // mfc0 t3, SP_SEMAPHORE
            0xac09_0000, // sw t1, 0(zero)
            0xac0a_0004, // sw t2, 4(zero)
            0xac0b_0008, // sw t3, 8(zero)
            0x0000_000d, // break
        ],
    );
    let semaphore = PhysicalAddress(0x0404_001c);
    let pc = PhysicalAddress(0x0408_0000);
    guest.cpu.time = GuestTime::from_ticks(2);
    guest.rsp_lead.open(true, None);
    assert!(guest.start_rsp_lead());
    let rsp = guest.rsp.as_mut().unwrap();
    assert_eq!(rsp.read_reg(pc), Some(32));
    for (i, value) in [0, 1, 0].into_iter().enumerate() {
        assert_eq!(
            rsp.read_local_word(PhysicalAddress(0x0400_0000 + 4 * i as u32)),
            Some(value)
        );
    }

    // At tick two only the status read is due. The CPU can still claim
    // the semaphore first. The later stores have not happened.
    assert_eq!(
        guest.read_uncached_word(
            VirtualAddress(0xffff_ffff_a404_001c),
            semaphore,
            Access::Load
        ),
        Ok(0)
    );
    guest.rsp_lead.close();
    let rsp = guest.rsp.as_mut().unwrap();
    assert_eq!(rsp.read_reg(pc), Some(4));
    assert_eq!(rsp.read_local_word(PhysicalAddress(0x0400_0004)), Some(0));
    let report = guest.run(RunRequest {
        stop_at: None,
        instruction_budget: 2,
        event_at: None,
    });
    assert_eq!(report.retired, 2);
    assert_eq!(
        guest
            .rsp
            .as_ref()
            .unwrap()
            .read_local_word(PhysicalAddress(0x0400_0000)),
        Some(1)
    );
}

#[test]
fn local_address_setup_stops_before_dma_status_dpc_or_malformed_moves() {
    let length = PhysicalAddress(0x0404_0008);
    for boundary in [
        0x4080_1000, // mtc0 zero, SP_RD_LEN
        0x4080_1800, // mtc0 zero, SP_WR_LEN
        0x4080_2000, // mtc0 zero, SP_STATUS
        0x4008_4000, // mfc0 t0, DPC_START
        0x4088_4000, // mtc0 t0, DPC_START
        0x4008_3001, // noncanonical mfc0
    ] {
        let mut guest = with_program(
            0x4_001c,
            3,
            &[
                0x3408_0120, // ori t0, zero, 0x120
                0x4088_0000, // mtc0 t0, SP_MEM_ADDR
                0x4088_0800, // mtc0 t0, SP_DRAM_ADDR
                boundary,
            ],
        );
        guest.cpu.time = GuestTime::from_ticks(2);
        guest.rsp_lead.open(true, None);
        assert!(guest.start_rsp_lead());
        let rsp = guest.rsp.as_mut().unwrap();
        assert!(!rsp.dma_active());
        assert_eq!(rsp.read_reg(PhysicalAddress(0x0408_0000)), Some(12));
        assert_eq!(rsp.requested_dma_span(length, 0).unwrap().0, 0x120);

        // A CPU length write arriving before either address setup uses
        // the previous addresses for both SP memory and RDRAM.
        guest
            .write_uncached_word(VirtualAddress(0xffff_ffff_a404_0008), length, 0)
            .unwrap();
        guest.rsp_lead.close();
        let rsp = guest.rsp.as_mut().unwrap();
        assert_eq!(rsp.dma_spans()[0].unwrap().0, 0);
        assert_eq!(rsp.read_reg(PhysicalAddress(0x0404_0000)), Some(0));
        assert!(rsp.dma_active());
        assert!(!rsp.next_issue_local());
    }
}

#[test]
fn repeated_cpu_and_rsp_semaphore_accesses_agree_with_lockstep() {
    let scheduled = with_program(
        0x4_001c,
        3,
        &[
            0x4008_3800, // mfc0 t0, SP_SEMAPHORE
            0x4009_3000, // mfc0 t1, SP_DMA_BUSY
            0x0148_5021, // addu t2, t2, t0
            0xac0a_0000, // sw t2, 0(zero)
            0x400b_2800, // mfc0 t3, SP_DMA_FULL
            0x0800_0000, // j 0
            0x4080_3800, // mtc0 zero, SP_SEMAPHORE
        ],
    );
    compare_from(&scheduled, Machine::run);
}

/// An RSP polls DPC_CURRENT while the CPU submits RDRAM command lists
/// between stalling loads. Leads read CURRENT from a copy taken when they
/// begin. Device ticks retire intakes in between, and a FullSync raises
/// its interrupt, yet every read, including replayed ones, matches lockstep.
#[test]
fn rsp_current_polls_see_the_lockstep_dpc() {
    compare_current_polls(Machine::run);
}

pub(super) fn compare_current_polls(mut run: impl FnMut(&mut Machine, RunRequest) -> RunReport) {
    const S3: u32 = 19;
    const S4: u32 = 20;
    const LIST: u32 = 0x3000;
    const COMMANDS: u32 = 24;
    let itype =
        |op: u32, rs: u32, rt: u32, imm: u32| op << 26 | rs << 21 | rt << 16 | (imm & 0xffff);
    for delay in [1, 3, 12, 60] {
        let program: Vec<u8> = [
            itype(0x0f, 0, S3, 0xa410),  // lui s3, 0xa410 (DPC)
            itype(0x0f, 0, S4, 0x8000),  // lui s4, 0x8000
            itype(0x0d, 0, 8, 1),        // ori t0, zero, 1
            itype(0x2b, S3, 8, 0x0c),    // DPC_STATUS: clear XBUS
            itype(0x09, 0, 24, delay),   // loop: addiu t8, zero, delay
            itype(0x23, S4, 9, 0x100),   // lw t1, 0x100(s4)
            itype(0x23, S4, 9, 0x2100),  // lw t1, 0x2100(s4): both miss
            itype(0x09, 24, 24, 0xffff), // addiu t8, t8, -1
            itype(0x05, 24, 0, 0xfffc),  // bne t8, zero, -4
            0,
            itype(0x0d, 0, 8, LIST),                // ori t0, zero, LIST
            itype(0x2b, S3, 8, 0),                  // DPC_START = LIST
            itype(0x0d, 0, 8, LIST + 8 * COMMANDS), // ori t0, zero, end
            itype(0x2b, S3, 8, 4),                  // DPC_END
            itype(0x04, 0, 0, 0xfff5),              // b loop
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
        // Sync loads, then a FullSync.
        for index in 0..COMMANDS {
            let command: u32 = if index + 1 == COMMANDS {
                0x2900_0000
            } else {
                0x2600_0000
            };
            let at = (LIST + 8 * index) as usize;
            machine.ram[at..at + 4].copy_from_slice(&command.to_be_bytes());
        }
        let mut rsp = Rsp::default();
        rsp.enable_cpu_clock();
        let microcode = [
            0x4008_5000, // poll: mfc0 t0, DPC_CURRENT
            0x8c09_0040, // lw t1, 0x40(zero)
            0x1109_fffd, // beq t0, t1, poll
            0,           // nop
            0xac08_0040, // sw t0, 0x40(zero)
            0x254a_0001, // addiu t2, t2, 1
            0xac0a_0044, // sw t2, 0x44(zero)
            0x4008_5000, // mfc0 t0, DPC_CURRENT
            0x4a02_0850, // vadd v1, v1, v2, paired with the read
            0x0800_0000, // j poll
            0,
        ];
        for (index, word) in microcode.into_iter().enumerate() {
            assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000 + 4 * index as u32), word));
        }
        assert!(rsp.write_reg(PhysicalAddress(0x0404_0010), 5));
        machine.rsp = Some(rsp);
        machine.cpu.time = GuestTime::from_ticks(1);
        let start = machine.snapshot();
        let mut candidate = Machine::new(ENTRY);
        candidate.restore(&start);
        let mut control = Machine::new(ENTRY);
        control.restore(&start);
        for (index, mut request) in requests().into_iter().enumerate() {
            if let Some(at) = request.event_at {
                request.event_at =
                    Some(GuestTime::from_ticks(control.cpu.time.ticks() + at.ticks()));
            }
            let expected = control.run_integer_ir(request).run;
            assert_eq!(
                run(&mut candidate, request),
                expected,
                "delay {delay} request {index}"
            );
            assert_eq!(
                candidate.take_rdp_commands(),
                control.take_rdp_commands(),
                "delay {delay} request {index}"
            );
            assert_eq!(
                candidate.state_digest(),
                control.state_digest(),
                "delay {delay} request {index}"
            );
        }
        assert!(candidate.rsp_lead.has_led(), "delay {delay}: the RSP led");
        let changes = candidate
            .rsp
            .as_ref()
            .unwrap()
            .read_local_word(PhysicalAddress(0x0400_0044))
            .unwrap();
        assert!(
            changes > 4,
            "delay {delay}: CURRENT changed {changes} times"
        );
    }
}

/// A lead continues through DPC_CURRENT reads instead of stopping at the first.
#[test]
fn a_lead_issues_current_reads_from_its_copy() {
    let mut guest = with_program(
        0x4_001c,
        3,
        &[
            0x2529_0001, // addiu t1, t1, 1
            0x4008_5000, // mfc0 t0, DPC_CURRENT
            0xac09_0000, // sw t1, 0(zero)
            0x0800_0000, // j 0
            0,
        ],
    );
    guest.dp = Some(crate::dp::Dpc::default());
    guest.cpu.time = GuestTime::from_ticks(2);
    guest.rsp_lead.open(true, None);
    assert!(guest.start_rsp_lead());
    let laps = guest
        .rsp
        .as_ref()
        .unwrap()
        .read_local_word(PhysicalAddress(0x0400_0000))
        .unwrap();
    assert!(laps > 2, "the lead ran {laps} laps");
    guest.catch_up_rsp_lead(true);
    guest.rsp_lead.close();

    // Without a DPC the lead stops before the read.
    let mut guest = with_program(0x4_001c, 3, &[0x2529_0001, 0x4008_5000, 0x0800_0000, 0]);
    guest.cpu.time = GuestTime::from_ticks(2);
    guest.rsp_lead.open(true, None);
    assert!(guest.start_rsp_lead());
    let rsp = guest.rsp.as_mut().unwrap();
    assert_eq!(rsp.read_reg(PhysicalAddress(0x0408_0000)), Some(4));
    guest.catch_up_rsp_lead(true);
    guest.rsp_lead.close();
}

#[test]
fn current_sees_an_arrival_on_the_last_tick_of_a_lead_or_replay() {
    let read = |guest: &Machine, offset: u32| {
        guest
            .rsp
            .as_ref()
            .unwrap()
            .read_local_word(PhysicalAddress(0x0400_0000 + offset))
    };
    // First run exactly to the second read. Then project past it and
    // replay through it after the DPC has retired both fetches.
    for limit in [9, 14] {
        let mut guest = with_program(
            0x4_001c,
            3,
            &[
                0,           // tick 2
                0x4008_5000, // tick 3: mfc0 t0, DPC_CURRENT
                0,
                0,           // ticks 5, 6: let the result reach the store
                0xac08_0000, // tick 8: sw t0, 0(zero)
                0x4008_5000, // tick 9: mfc0 t0, DPC_CURRENT
                0,
                0,           // ticks 11, 12
                0xac08_0004, // tick 14: sw t0, 4(zero)
            ],
        );
        guest.dp = Some(crate::dp::Dpc::with_intakes(
            0x80,
            &[(3, 0x100, 1), (4, 0x200, 0), (9, 0x300, 1), (10, 0x400, 0)],
        ));
        guest.cpu.time = GuestTime::from_ticks(2);
        guest
            .rsp_lead
            .open(true, Some(GuestTime::from_ticks(limit)));
        assert!(guest.start_rsp_lead());
        assert_eq!(guest.rsp_lead.through(), limit);
        assert_eq!(read(&guest, 4), Some(if limit == 14 { 0x308 } else { 0 }));
        guest.cpu.time = GuestTime::from_ticks(9);
        guest.dp.as_mut().unwrap().advance(guest.cpu.time);
        guest.catch_up_rsp_lead(true);
        guest.rsp_lead.close();
        assert_eq!(read(&guest, 0), Some(0x108));
        assert_eq!(read(&guest, 4), Some(0));
        for tick in [11, 12, 14] {
            guest.cpu.time = GuestTime::from_ticks(tick);
            guest.issue_rsp_tick().unwrap();
        }
        assert_eq!(read(&guest, 4), Some(0x308));
    }
}

/// While FREEZE holds a transfer with an END waiting, CURRENT is unknown.
/// A lead then stops before the read and leaves it to the ordinary tick,
/// which refuses it at the same point as lockstep.
#[test]
fn a_current_read_under_freeze_with_an_end_waiting_stops_as_in_lockstep() {
    const S3: u32 = 19;
    let itype =
        |op: u32, rs: u32, rt: u32, imm: u32| op << 26 | rs << 21 | rt << 16 | (imm & 0xffff);
    let program: Vec<u8> = [
        itype(0x0f, 0, S3, 0xa410), // lui s3, 0xa410 (DPC)
        itype(0x0d, 0, 8, 9),       // ori t0, zero, 9
        itype(0x2b, S3, 8, 0x0c),   // DPC_STATUS: clear XBUS, set FREEZE
        itype(0x0d, 0, 8, 0x3000),  // ori t0, zero, 0x3000
        itype(0x2b, S3, 8, 0),      // DPC_START
        itype(0x0d, 0, 8, 0x3040),  // ori t0, zero, 0x3040
        itype(0x2b, S3, 8, 4),      // DPC_END: held by FREEZE
        itype(0x0d, 0, 8, 0x3040),  // ori t0, zero, 0x3040
        itype(0x2b, S3, 8, 0),      // DPC_START
        itype(0x0d, 0, 8, 0x3080),  // ori t0, zero, 0x3080
        itype(0x2b, S3, 8, 4),      // DPC_END: waits behind the held one
        itype(0x0f, 0, 10, 0xa404), // lui t2, 0xa404 (SP)
        itype(0x0d, 0, 8, 5),       // ori t0, zero, 5
        itype(0x2b, 10, 8, 0x10),   // SP_STATUS: clear halt and broke
        itype(0x04, 0, 0, 0xffff),  // b .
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
    for at in (0x3000..0x3080).step_by(8) {
        machine.ram[at..at + 4].copy_from_slice(&0x2600_0000u32.to_be_bytes());
    }
    let mut rsp = Rsp::default();
    rsp.enable_cpu_clock();
    // The RSP starts after FREEZE. A lead clocks this local work up to
    // the read.
    let mut microcode = vec![0x2529_0001; 24]; // addiu t1, t1, 1
    microcode.extend([
        0xac09_0000, // sw t1, 0(zero)
        0x4008_5000, // mfc0 t0, DPC_CURRENT
        0x0800_0000, // j 0
        0,
    ]);
    for (index, word) in microcode.into_iter().enumerate() {
        assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000 + 4 * index as u32), word));
    }
    machine.rsp = Some(rsp);
    machine.cpu.time = GuestTime::from_ticks(1);
    let start = machine.snapshot();
    let mut candidate = Machine::new(ENTRY);
    candidate.restore(&start);
    let mut control = Machine::new(ENTRY);
    control.restore(&start);
    let request = RunRequest {
        stop_at: None,
        instruction_budget: 4000,
        event_at: None,
    };
    let expected = control.run_integer_ir(request).run;
    assert!(
        matches!(
            expected.exit,
            ExecutionExit::RspUnsupportedInstruction {
                word: 0x4008_5000,
                ..
            }
        ),
        "{expected:?}"
    );
    assert_eq!(candidate.run(request), expected);
    assert_eq!(candidate.state_digest(), control.state_digest());
    assert!(candidate.rsp_lead.has_led(), "the RSP led before FREEZE");
}

/// Either processor's DMA start takes time from the RDP's work in progress.
#[test]
fn sp_dma_from_either_side_delays_the_rdp() {
    const LENGTH: u32 = 0x157; // 344 bytes
    let owed = |cpu: bool, rsp: bool| {
        let program: Vec<u8> = [
            0x3c08_a404,                                 // lui t0, 0xa404
            0x3409_0157,                                 // ori t1, zero, LENGTH
            if cpu { 0xad09_0008 } else { 0x0000_0000 }, // sw t1, SP_RD_LEN
            0x1000_ffff,                                 // beq zero, zero, .
            0,
        ]
        .into_iter()
        .flat_map(u32::to_be_bytes)
        .collect();
        let microcode = [
            0x3408_0157,                                 // ori t0, zero, LENGTH
            if rsp { 0x4088_1000 } else { 0x0000_0000 }, // mtc0 t0, SP_RD_LEN
            0x0800_0002,                                 // j 2
            0,
        ];
        let mut machine = scheduled(&program, &microcode);
        let mut dp = crate::dp::Dpc::default();
        dp.outlast(1 << 40);
        machine.dp = Some(dp);
        machine.run(RunRequest {
            stop_at: None,
            instruction_budget: 400,
            event_at: None,
        });
        machine.dp.as_ref().unwrap().owed()
    };
    let quiet = owed(false, false);
    let cost = crate::dp::contention::sp_dma(LENGTH);
    assert_eq!(owed(true, false), quiet + cost);
    assert_eq!(owed(false, true), quiet + cost);
}
