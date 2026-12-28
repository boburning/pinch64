// SPDX-License-Identifier: GPL-3.0-or-later

//! RSP access to the RDP command interface through COP0 $c8–$c15.
//!
//! N64brew "Reality Display Processor/Interface" rev. 5765 maps RSP COP0
//! registers 8–15 to DPC_START, DPC_END, DPC_CURRENT, DPC_STATUS, DPC_CLOCK,
//! DPC_BUF_BUSY, DPC_PIPE_BUSY and DPC_TMEM_BUSY, the CPU's DPC registers in
//! the same order. Their behavior follows the same page: XBUS
//! fetches commands from DMEM, CURRENT equals END after a transfer, and SYNC_FULL
//! raises MI source 5.

use pinch64_core::{
    CartridgeImage, ExecutionExit, Machine, PhysicalAddress, RdpCapture, RdpOutput, RspExit,
    RspRunReport, RunReport, RunRequest, VirtualAddress,
};

const ENTRY: u64 = 0xffff_ffff_b000_1000;
const LOADER_WORDS: u64 = 20;
const BEFORE_READBACK: u64 = ENTRY + 4 * LOADER_WORDS;
/// CPU loads of DMEM words 0 and 4 into a0 and a1 and, after the time that
/// a short command list and its SyncFull drain occupy the DPC (at most 128
/// ticks), MI_INTR into a2.
const READBACK: [u32; 8] = [
    0x8de4_0000,
    0x8de5_0004,
    0x3c18_a430,
    0x2419_002d, // addiu t9, zero, 45
    0x2739_ffff, // wait: addiu t9, t9, -1 (three ticks per pass)
    0x1720_fffe, // bne t9, zero, wait
    0,
    0x8f06_0008,
];
const DONE: u64 = BEFORE_READBACK + 4 * READBACK.len() as u64;

fn mtc0(rt: u32, register: u32) -> u32 {
    0x4080_0000 | rt << 16 | register << 11
}

fn mfc0(rt: u32, register: u32) -> u32 {
    0x4000_0000 | rt << 16 | register << 11
}

/// RSP code that stores `commands` into DMEM at `at` through r1.
fn store_commands(at: u16, commands: &[[u32; 2]]) -> Vec<u32> {
    let mut words = Vec::new();
    for (index, pair) in commands.iter().enumerate() {
        for (half, word) in pair.iter().enumerate() {
            let offset = u32::from(at) + 8 * index as u32 + 4 * half as u32;
            words.extend([
                0x3c01_0000 | word >> 16,      // lui r1
                0x3421_0000 | (word & 0xffff), // ori r1, r1
                0xac01_0000 | offset,          // sw r1, offset(zero)
            ]);
        }
    }
    words
}

/// RSP code that sets r1 to `value` and moves it to COP0 `register`.
fn set(register: u32, value: u32) -> [u32; 3] {
    [
        0x3c01_0000 | value >> 16,
        0x3421_0000 | (value & 0xffff),
        mtc0(1, register),
    ]
}

/// A cartridge test machine whose CPU uploads `microcode` to IMEM, releases the
/// manually clocked RSP and then runs `READBACK`.
fn load(microcode: &[u32]) -> Machine {
    load_until(microcode, BEFORE_READBACK)
}

fn load_until(microcode: &[u32], pc: u64) -> Machine {
    let mut loader = vec![
        0x3c08_b000,                          // lui t0, $b000
        0x3508_1100,                          // ori t0, t0, $1100
        0x3c09_a400,                          // lui t1, $a400
        0x3529_1000,                          // ori t1, t1, $1000
        0x240a_0000 | microcode.len() as u32, // addiu t2, zero, word count
        0x8d0b_0000,                          // lw t3, 0(t0)
        0xad2b_0000,                          // sw t3, 0(t1)
        0x2508_0004,                          // addiu t0, t0, 4
        0x2529_0004,                          // addiu t1, t1, 4
        0x254a_ffff,                          // addiu t2, t2, -1
        0x1540_fffa,                          // bne t2, zero, -6 words
        0,                                    // nop
        0x3c0c_a408,                          // lui t4, $a408
        0xad80_0000,                          // sw zero, 0(t4) (SP_PC)
        0x3c0d_a404,                          // lui t5, $a404
        0x240e_0001,                          // addiu t6, zero, 1
        0xadae_0010,                          // sw t6, $10(t5) (SP_STATUS: CLR_HALT)
        0,
        0,
        0x3c0f_a400, // lui t7, $a400
    ];
    assert_eq!(loader.len() as u64, LOADER_WORDS);
    loader.extend(READBACK);
    loader.push(0);
    assert!(
        microcode.len() <= 0x3c0,
        "microcode fits below the ROM's end"
    );
    let mut rom = vec![0; 0x1100 + 4 * microcode.len()];
    rom[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    for (offset, words) in [(0x1000, loader.as_slice()), (0x1100, microcode)] {
        for (index, word) in words.iter().enumerate() {
            let start = offset + 4 * index;
            rom[start..start + 4].copy_from_slice(&word.to_be_bytes());
        }
    }
    let mut machine = Machine::load_cartridge_test_program(
        CartridgeImage::from_bytes(rom).unwrap(),
        VirtualAddress(ENTRY),
    )
    .unwrap();
    assert_eq!(run_cpu(&mut machine, pc).exit, ExecutionExit::ReachedPc);
    machine
}

fn run_cpu(machine: &mut Machine, pc: u64) -> RunReport {
    machine.run(RunRequest {
        stop_at: Some(VirtualAddress(pc)),
        instruction_budget: 1_000,
        event_at: None,
    })
}

const SET_FILL_COLOR: [u32; 2] = [0x3700_0000, 0x1234_5678];
const FILL_RECTANGLE: [u32; 2] = [0x3605_0028, 0x0000_0000];
const SYNC_FULL: [u32; 2] = [0x2900_0000, 0x0000_0000];

fn command(doubleword: [u32; 2]) -> Box<[u32]> {
    doubleword.into()
}

/// RSP code that submits `commands` over XBUS from DMEM $100 and breaks.
fn xbus_submission(commands: &[[u32; 2]]) -> (Vec<u32>, usize) {
    let mut code = store_commands(0x100, commands);
    code.extend(set(11, 1 << 1)); // DPC_STATUS: SET_XBUS
    code.extend(set(8, 0x100)); // DPC_START
    code.extend(set(9, 0x100 + 8 * commands.len() as u32)); // DPC_END
    let end_store = code.len();
    code.extend([
        mfc0(3, 10), // CURRENT
        0xac03_0000, // sw r3, 0(zero)
        mfc0(4, 11), // STATUS
        0xac04_0004, // sw r4, 4(zero)
        0x0000_000d, // break
    ]);
    (code, end_store)
}

#[test]
fn the_rsp_submits_an_xbus_list_through_its_dpc_registers() {
    let (code, _) = xbus_submission(&[SET_FILL_COLOR, SYNC_FULL]);
    let mut machine = load(&code);
    assert_eq!(
        machine.run_rsp(1_000),
        Some(RspRunReport {
            exit: RspExit::Break,
            retired: code.len() as u64,
        })
    );
    assert_eq!(
        machine.take_rdp_commands(),
        Some(RdpCapture {
            commands: [command(SET_FILL_COLOR), command(SYNC_FULL)]
                .into_iter()
                .collect(),
            submission_boundaries: Vec::new(),
            incomplete: false,
        })
    );
    assert_eq!(run_cpu(&mut machine, DONE).exit, ExecutionExit::ReachedPc);
    let cpu = machine.observe_cpu();
    // The fetch reaches CURRENT 56 ticks after it begins (dp/intake.rs), so
    // the MFC0 right after END still reads START.
    assert_eq!(cpu.register(4), Some(0x100), "CURRENT still at START");
    assert_eq!(
        cpu.register(5),
        Some(0x1a9),
        "the fetch is in flight: DMA_BUSY, CBUF_READY, PIPE_BUSY and START_GCLK"
    );
    assert_eq!(cpu.register(6).unwrap() & 1 << 5, 1 << 5, "MI DP");
}

#[test]
fn the_rsp_reads_status_and_current_while_freeze_holds_an_xbus_command() {
    // Retail microcode polls $c11 and then $c10 here. FREEZE holds one
    // unfetched command. As in the pinned ares RDP, nothing is fetched:
    // CURRENT stays at START and STATUS shows FREEZE and XBUS with no DMA
    // activity. PIPE_BUSY | START_GCLK extrapolate nemu64-test
    // StatusFlagsDuringRun, which runs without FREEZE.
    let mut code = store_commands(0x100, &[SET_FILL_COLOR]);
    code.extend(set(11, 1 << 1 | 1 << 3)); // SET_XBUS, SET_FREEZE
    code.extend(set(8, 0x100));
    code.extend(set(9, 0x108));
    code.extend([
        mfc0(4, 11), // STATUS
        0xac04_0000, // sw r4, 0(zero)
        mfc0(5, 10), // CURRENT
        0xac05_0004, // sw r5, 4(zero)
        0x0000_000d, // break
    ]);
    let mut machine = load(&code);
    assert_eq!(
        machine.run_rsp(1_000),
        Some(RspRunReport {
            exit: RspExit::Break,
            retired: code.len() as u64,
        })
    );
    assert!(machine.take_rdp_commands().unwrap().commands.is_empty());
    assert_eq!(run_cpu(&mut machine, DONE).exit, ExecutionExit::ReachedPc);
    // XBUS | FREEZE | START_GCLK | PIPE_BUSY | CBUF_READY
    assert_eq!(machine.observe_cpu().register(4), Some(0xab));
    assert_eq!(machine.observe_cpu().register(5), Some(0x100));
}

#[test]
fn rsp_activity_counters_sample_the_shared_pipeline_interval() {
    // Submit a non-sync command, then let the CPU retire the three loader
    // instructions after CLR_HALT. Three CPU ticks span exactly two RCP
    // ticks at either phase. No texture upload is submitted here.
    for (register, expected) in [(13, 0), (14, 2), (15, 0)] {
        let (mut code, submitted) = xbus_submission(&[SET_FILL_COLOR]);
        code.truncate(submitted);
        code.extend([mfc0(13, register), 0xac0d_0000]); // sw r13, 0(zero)
        code.extend(set(11, 1 << 7)); // CLR_PIPE_BUSY
        code.extend([mfc0(13, 14), 0xac0d_0004, 0x0000_000d]);

        let mut machine = load_until(&code, BEFORE_READBACK - 12);
        assert_eq!(
            machine.run_rsp(submitted as u64).unwrap().retired,
            submitted as u64
        );
        assert_eq!(
            run_cpu(&mut machine, BEFORE_READBACK).exit,
            ExecutionExit::ReachedPc
        );
        assert_eq!(machine.run_rsp(100).unwrap().exit, RspExit::Break);
        assert_eq!(run_cpu(&mut machine, DONE).exit, ExecutionExit::ReachedPc);
        assert_eq!(
            machine.observe_cpu().register(4),
            Some(expected),
            "c{register}"
        );
        assert_eq!(machine.observe_cpu().register(5), Some(0));
    }
}

#[test]
fn unsupported_rsp_dpc_moves_stop_before_effects() {
    let cases = [
        // The counters are read-only. Clear them through STATUS.
        vec![mtc0(3, 12)],
        vec![mtc0(3, 13)],
        vec![mtc0(3, 14)],
        vec![mtc0(3, 15)],
        // What FLUSH does is not qualified: no START while it is set.
        [set(11, 1 << 5), set(8, 0x100)].concat(),
        // A transfer ending before its start is undocumented.
        [set(8, 0x108), set(9, 0x100)].concat(),
        // An END waiting behind a frozen transfer may already be promoted.
        [
            [
                set(11, 1 << 3),
                set(8, 0x100),
                set(9, 0x108),
                set(8, 0x108),
                set(9, 0x110),
            ]
            .concat(),
            vec![mfc0(3, 10)],
        ]
        .concat(),
        [
            [
                set(11, 1 << 3),
                set(8, 0x100),
                set(9, 0x108),
                set(8, 0x108),
                set(9, 0x110),
            ]
            .concat(),
            vec![mfc0(3, 11)],
        ]
        .concat(),
    ];
    for code in cases {
        let mut machine = load(&code);
        let faulting = code.len() - 1;
        if faulting > 0 {
            assert_eq!(
                machine.run_rsp(faulting as u64).unwrap().retired,
                faulting as u64
            );
        }
        let digest = machine.state_digest();
        let word = *code.last().unwrap();
        assert_eq!(
            machine.run_rsp(1),
            Some(RspRunReport {
                exit: RspExit::UnsupportedInstruction {
                    pc: 4 * faulting as u16,
                    word,
                },
                retired: 0,
            }),
            "{word:#010x}"
        );
        assert_eq!(machine.state_digest(), digest, "{word:#010x}");
    }
}

#[test]
fn an_rsp_submitted_fill_needs_a_renderer_and_holds_until_completion() {
    let (code, end_store) = xbus_submission(&[SET_FILL_COLOR, FILL_RECTANGLE]);

    // Without a renderer the END move stops before any effect.
    let mut unrendered = load(&code);
    assert_eq!(
        unrendered.run_rsp(end_store as u64 - 1).unwrap().retired,
        end_store as u64 - 1
    );
    let digest = unrendered.state_digest();
    assert_eq!(
        unrendered.run_rsp(1).unwrap().exit,
        RspExit::UnsupportedInstruction {
            pc: 4 * (end_store as u16 - 1),
            word: mtc0(1, 9),
        }
    );
    assert_eq!(unrendered.state_digest(), digest);

    let mut machine = load(&code);
    assert!(machine.set_rdp_output(RdpOutput::Host));
    assert_eq!(
        machine.run_rsp(1_000),
        Some(RspRunReport {
            exit: RspExit::RdpOutputPending,
            retired: end_store as u64,
        })
    );
    assert!(machine.rdp_output_pending());
    assert_eq!(machine.run_rsp(1), None, "the RSP waits for the renderer");
    assert_eq!(
        run_cpu(&mut machine, DONE),
        RunReport {
            exit: ExecutionExit::RdpOutputPending,
            retired: 0,
        }
    );
    assert_eq!(machine.take_rdp_commands().unwrap().commands.len(), 2);
    machine.complete_rdp(&[]).unwrap();
    // An RSP move is the last work of its tick, so nothing is owed: host input
    // is accepted at once.
    let before = machine.observe_cpu().time;
    assert!(
        machine
            .record_test_write(PhysicalAddress(0x3000), 1)
            .is_ok()
    );
    assert_eq!(
        machine.run_rsp(1_000),
        Some(RspRunReport {
            exit: RspExit::Break,
            retired: (code.len() - end_store) as u64,
        })
    );
    assert_eq!(machine.observe_cpu().time, before);
    assert_eq!(run_cpu(&mut machine, DONE).exit, ExecutionExit::ReachedPc);
    assert_eq!(machine.observe_cpu().register(4), Some(0x100));
}
