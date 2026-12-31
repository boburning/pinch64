// SPDX-License-Identifier: GPL-3.0-or-later

//! Compiled code whose words something outside a burst replaces.

use super::snapshot::console_with;
use super::*;
use crate::{CpuCompilation, ExecutionExit, RdpOutput, RdpWrite, Snapshot};

const FUNCTION: u32 = 0x8002_0000;
const PHYSICAL: u32 = FUNCTION & 0x1fff_ffff;
const COMMANDS: u32 = 0x1000;
/// Adds to r5 and returns.
const FIRST: [u32; 4] = [ADDIU << 26 | 5 << 21 | 5 << 16 | 1, 0x03e0_0008, 0, 0];
const OTHER: [u32; 4] = [FIRST[0] + 1, FIRST[1], 0, 0];

/// Fills a picture at the function. What the host then says it drew is
/// [`OTHER`].
const DRAW: [u32; 10] = [
    0x3f10_000f, // SET_COLOR_IMAGE RGBA 16-bit, width 16
    PHYSICAL,
    0x2d00_0000, // SET_SCISSOR (0, 0) to (16, 4)
    0x0004_0010,
    0x2f30_0000, // SET_OTHER_MODES, FILL cycle
    0,
    0x3603_c00c, // FILL_RECTANGLE
    0,
    0x2900_0000, // SYNC_FULL
    0,
];

#[derive(Clone, Copy, Debug)]
enum Way {
    Store,
    UncachedStore,
    ConditionalStore,
    PiDma,
    SpDma,
    Rdp,
}

fn set(register: u32, value: u32) -> [u32; 2] {
    [
        i(15, 0, register, value >> 16),
        i(13, register, register, value),
    ]
}

/// 600 calls, the change with time for it to happen, and 600 calls more.
fn program(way: Way) -> Vec<u32> {
    let calls = [
        i(ADDIU, 0, 16, 600),
        3 << 26 | (FUNCTION & 0x0fff_ffff) >> 2,
        i(ADDIU, 16, 16, 0xffff),
        i(5, 16, 0, 0xfffd),
        0,
    ];
    let mut words = calls.to_vec();
    let mut store = |at: u32, value: u32| {
        words.extend(set(8, at));
        words.extend(set(9, value));
        words.push(i(0x2b, 8, 9, 0));
    };
    match way {
        Way::Store => store(FUNCTION, OTHER[0]),
        Way::UncachedStore => store(FUNCTION | 0x2000_0000, OTHER[0]),
        Way::ConditionalStore => {
            words.extend(set(8, FUNCTION));
            words.extend(set(9, OTHER[0]));
            words.extend([i(0x30, 8, 10, 0), i(0x38, 8, 9, 0)]);
        }
        Way::PiDma => {
            store(0xa460_0000, PHYSICAL);
            store(0xa460_0004, 0x1000_0100);
            store(0xa460_000c, 15);
        }
        Way::SpDma => {
            store(0xa404_0000, 0);
            store(0xa404_0004, PHYSICAL);
            store(0xa404_000c, 15);
        }
        Way::Rdp => {
            store(0xa410_0000, COMMANDS);
            store(0xa410_0004, COMMANDS + 4 * DRAW.len() as u32);
        }
    }
    words.extend([
        i(ADDIU, 0, 16, 3000),
        i(5, 16, 0, 0xffff),
        i(ADDIU, 16, 16, 0xffff),
    ]);
    words.extend(calls);
    words.extend([i(4, 0, 0, 0xffff), 0]);
    words
}

fn run(machine: &mut Machine) {
    let bytes: Vec<u8> = OTHER.iter().flat_map(|word| word.to_be_bytes()).collect();
    // In requests of a length that no part of the program has.
    for _ in 0..60 {
        let report = machine.run(crate::RunRequest {
            instruction_budget: 401,
            stop_at: None,
            event_at: None,
        });
        let draws = machine.rdp_output_pending();
        assert!(draws || report.exit == ExecutionExit::BudgetExhausted);
        if draws {
            let write = RdpWrite {
                address: PHYSICAL,
                bytes: &bytes,
            };
            machine.complete_rdp(&[write]).unwrap();
        }
    }
}

#[test]
fn code_that_something_else_replaces_is_not_run_again() {
    for way in [
        Way::Store,
        Way::UncachedStore,
        Way::ConditionalStore,
        Way::PiDma,
        Way::SpDma,
        Way::Rdp,
    ] {
        let ends = [CpuCompilation::Off, CpuCompilation::Check].map(|mode| {
            let mut rom = vec![0; 4096];
            write(&mut rom, 0x100, &OTHER);
            let mut machine = console_with(Engine::Fast, rom);
            assert!(machine.set_rdp_output(RdpOutput::Host));
            write(&mut machine.ram, CODE, &program(way));
            write(&mut machine.ram, FUNCTION, &FIRST);
            write(&mut machine.ram, COMMANDS, &DRAW);
            let rsp = machine.rsp.as_mut().unwrap();
            for (at, word) in (0x0400_0000..).step_by(4).zip(OTHER) {
                assert!(rsp.write_local_word(PhysicalAddress(at), word));
            }
            machine.set_cpu_compilation(mode);
            let start = Snapshot::from_bytes(&machine.snapshot_bytes(), &machine).unwrap();
            // A restore puts the first words back.
            [(); 2].map(|()| {
                run(&mut machine);
                let sum = machine.observe_cpu().register(5);
                assert_eq!(sum, Some(600 + 2 * 600), "{way:?} {mode:?}");
                let digest = machine.state_digest();
                machine.restore(&start);
                let compiled = machine.cpu_compilation_stats().unwrap_or_default();
                assert!(mode == CpuCompilation::Off || compiled.instructions > 2000);
                digest
            })
        });
        assert_eq!(ends[0], ends[1], "{way:?}");
    }
}

#[test]
fn more_rdram_after_a_run_starts_the_tables_over() {
    let mut machine = console_with(Engine::Fast, vec![0; 4096]);
    write(&mut machine.ram, CODE, &program(Way::Store));
    write(&mut machine.ram, FUNCTION, &FIRST);
    machine.set_cpu_compilation(CpuCompilation::Check);
    let start = Snapshot::from_bytes(&machine.snapshot_bytes(), &machine).unwrap();
    run(&mut machine);
    machine.restore(&start);
    machine.install_expansion_pak().unwrap();
    run(&mut machine);
    assert_eq!(machine.observe_cpu().register(5), Some(1800));
    let last = machine.ram.len() as u32 - 4;
    let (compiled, _) = machine.compiled_cpu.as_deref().unwrap();
    assert!(!compiled.holds(last));
}
