// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    Access, ExecutionExit, Machine, PhysicalAddress, RunReport, RunRequest, TlbFault,
    VirtualAddress,
};

const ENTRY: u64 = 0xffff_ffff_a000_1000;
const GENERAL: u64 = 0xffff_ffff_8000_0180;
const SIGNED_WORD: u64 = 0xffff_ffff_8142_5364;

// NEC U10504EJ7V0UM00 §§6.3.8, 6.4.3 and 6.4.17. The handler
// inspects exception state, masks the watch, and retries through ERET.
const HANDLER: [u32; 7] = [
    0x4008_6800, // mfc0 t0, Cause
    0x4029_7000, // dmfc0 t1, EPC
    0x400a_6000, // mfc0 t2, Status
    0x402b_4000, // dmfc0 t3, BadVAddr
    0x4080_9000, // mtc0 zero, WatchLo
    0,
    0x4200_0018, // eret
];

fn mtc0(register: u32, value: u32) -> [u32; 5] {
    [
        0x3c0c_0000 | (value >> 16),    // lui t4, upper
        0x358c_0000 | (value & 0xffff), // ori t4, t4, lower
        0x408c_0000 | (register << 11), // mtc0 t4, register
        0,
        0,
    ]
}

fn load(program: &[u32]) -> Machine {
    let mut image = vec![0; 0x4000];
    for (offset, words) in [(0x180, HANDLER.as_slice()), (0x1000, program)] {
        for (dst, word) in image[offset..].as_chunks_mut::<4>().0.iter_mut().zip(words) {
            *dst = word.to_be_bytes();
        }
    }
    image[0x2014..0x2018].copy_from_slice(&0x8142_5364u32.to_be_bytes());
    image[0x3234..0x3238].copy_from_slice(&0x8142_5364u32.to_be_bytes());
    Machine::load_kernel_test_program(PhysicalAddress(0), VirtualAddress(ENTRY), &image).unwrap()
}

fn run(machine: &mut Machine, budget: u64) -> RunReport {
    machine.run(RunRequest {
        stop_at: None,
        instruction_budget: budget,
        event_at: None,
    })
}

fn prime(machine: &mut Machine, setup: &[u32]) -> u64 {
    let retired = setup.len() as u64;
    assert_eq!(
        run(machine, retired),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired,
        }
    );
    ENTRY + 4 * retired
}

fn expect_watch(machine: &mut Machine, address: u64, access: Access) {
    assert_eq!(
        run(machine, 1),
        RunReport {
            exit: ExecutionExit::WatchpointDelivered {
                address: VirtualAddress(address),
                access,
            },
            retired: 0,
        }
    );
    assert_eq!(machine.observe_cpu().pc, VirtualAddress(GENERAL));
    assert_eq!(machine.observe_cpu().delay_slot, None);
}

fn expect_handler(machine: &mut Machine, cause: u64, epc: u64) {
    assert_eq!(run(machine, 7).retired, 7);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(8), Some(cause));
    assert_eq!(cpu.register(9), Some(epc));
    assert_eq!(cpu.register(10), Some(2)); // EXL set
    assert_eq!(cpu.register(11), Some(0)); // Watch leaves BadVAddr alone
    assert_eq!(cpu.pc, VirtualAddress(epc));
}

#[test]
fn watch_reads_the_same_physical_block_through_cached_and_uncached_aliases() {
    for (base, address) in [
        (0x3c04_8000, 0xffff_ffff_8000_2014),
        (0x3c04_a000, 0xffff_ffff_a000_2014),
    ] {
        let setup = [
            mtc0(16, 0x7006_e463).as_slice(), // Config.K0 cached
            &mtc0(18, 0x2016),                // WatchLo $2010, R=1, W=0, bit 2 discarded
            &[base, 0x2402_0063],             // lui a0, segment; addiu v0, zero, $63
        ]
        .concat();
        let mut machine = load(&[setup.as_slice(), &[0x8c82_2014]].concat()); // lw v0, $2014(a0)
        let pc = prime(&mut machine, &setup);
        let before = machine.snapshot();
        for _ in 0..2 {
            expect_watch(&mut machine, address, Access::Load);
            assert_eq!(machine.observe_cpu().register(2), Some(99));
            expect_handler(&mut machine, 23 << 2, pc);
            assert_eq!(run(&mut machine, 1).retired, 1);
            assert_eq!(machine.observe_cpu().register(2), Some(SIGNED_WORD));
            machine.restore(&before);
        }
    }
}

#[test]
fn watch_store_in_a_delay_slot_uses_the_branch_epc_and_leaves_ram_intact() {
    let setup = [
        mtc0(18, 0x2011).as_slice(), // same block, only writes
        &[
            0x3c04_a000, // lui a0, $a000
            0x8c83_2014, // lw v1, $2014(a0), passes the write-only watch
            0x2402_002a, // addiu v0, zero, 42
            0x1000_0001, // beq zero, zero, +1
        ],
    ]
    .concat();
    let mut machine = load(&[setup.as_slice(), &[0xac82_2014, 0]].concat());
    let pc = prime(&mut machine, &setup);
    assert_eq!(machine.observe_cpu().register(3), Some(SIGNED_WORD));
    expect_watch(&mut machine, 0xffff_ffff_a000_2014, Access::Store);
    assert_eq!(
        machine.observe_word(PhysicalAddress(0x2014)),
        Some(0x8142_5364)
    );
    let in_handler = machine.snapshot();
    for _ in 0..2 {
        expect_handler(&mut machine, 0xffff_ffff_8000_005c, pc - 4);
        assert_eq!(run(&mut machine, 2).retired, 2); // both branch and slot retry
        assert_eq!(machine.observe_word(PhysicalAddress(0x2014)), Some(42));
        machine.restore(&in_handler);
    }
}

#[test]
fn data_translation_and_alignment_faults_take_priority_over_watch() {
    // VA $00201234 maps to PA $3234. Clear D in the odd page to cause a
    // modification fault, ahead of the Watch at PA $3230.
    for (odd_page, word, expected) in [
        (0xd6, 0x8c82_0000, None),
        (
            0xd2,
            0xac82_0000,
            Some(ExecutionExit::TlbFaultDelivered {
                address: VirtualAddress(0x0020_1234),
                access: Access::Store,
                fault: TlbFault::Modification,
            }),
        ),
        (
            0xd6,
            0x8c82_0001,
            Some(ExecutionExit::AddressErrorDelivered {
                address: VirtualAddress(0x0020_1235),
                access: Access::Load,
            }),
        ),
    ] {
        let setup = [
            mtc0(10, 0x0020_0000).as_slice(),
            &mtc0(2, 0x96),     // physical page 2, uncached, valid, dirty
            &mtc0(3, odd_page), // physical page 3
            &[
                0x4200_0002, // tlbwi
                0,
                0,
                0x3c04_0020, // lui a0, $0020
                0x3484_1234, // ori a0, a0, $1234
            ],
            &mtc0(18, 0x3233), // physical $3230, both enables
        ]
        .concat();
        let mut machine = load(&[setup.as_slice(), &[word]].concat());
        let pc = prime(&mut machine, &setup);
        if let Some(exit) = expected {
            assert_eq!(run(&mut machine, 1), RunReport { exit, retired: 0 });
        } else {
            expect_watch(&mut machine, 0x0020_1234, Access::Load);
            expect_handler(&mut machine, 23 << 2, pc);
            assert_eq!(run(&mut machine, 1).retired, 1);
            assert_eq!(machine.observe_cpu().register(2), Some(SIGNED_WORD));
        }
    }
}

#[test]
fn fetch_and_cache_ignore_watch_even_with_both_enables() {
    let program = [
        mtc0(16, 0x7006_e463).as_slice(), // Config.K0 cached
        &mtc0(18, 0x1033),                // physical $1030, both enables
        &[
            0x3c04_8000, // lui a0, $8000
            0xbc90_1030, // cache Hit_Invalidate_I, $1030(a0)
            0x2402_002a, // addiu v0, zero, 42 (fetch inside the watched block)
        ],
    ]
    .concat();
    let mut machine = load(&program);
    prime(&mut machine, &program);
    assert_eq!(machine.observe_cpu().register(2), Some(42));
}

#[test]
fn matching_watch_at_exception_level_stops_before_unmodeled_defer() {
    let setup = [
        mtc0(18, 0x2013).as_slice(),
        &mtc0(12, 2), // Status.EXL set
        &[0x3c04_a000, 0x2402_002a],
    ]
    .concat();
    let mut machine = load(&[setup.as_slice(), &[0xac82_2014]].concat());
    prime(&mut machine, &setup);
    let before = machine.state_digest();
    assert_eq!(
        run(&mut machine, 1),
        RunReport {
            exit: ExecutionExit::UnsupportedAddress {
                address: VirtualAddress(0xffff_ffff_a000_2014),
                access: Access::Store,
            },
            retired: 0,
        }
    );
    assert_eq!(machine.state_digest(), before);
}

#[test]
fn store_conditional_matches_only_when_it_would_write_memory() {
    // NEC SC/SCD operation translates the address in either case, but
    // requests a data store only when the link is set.
    let setup = [
        mtc0(16, 0x7006_e463).as_slice(),
        &mtc0(18, 0x2011),
        &[
            0x3c04_8000, // lui a0, $8000
            0x3402_6390, // ori v0, zero, $6390
            0xe082_2014, // sc v0, $2014(a0) (no link)
            0xc083_2014, // ll v1, $2014(a0) (the watch is write-only)
            0x3405_002a, // ori a1, zero, 42
        ],
    ]
    .concat();
    let mut machine = load(&[setup.as_slice(), &[0xe085_2014]].concat());
    let pc = prime(&mut machine, &setup);
    assert_eq!(machine.observe_cpu().register(2), Some(0));
    assert_eq!(machine.observe_cpu().register(3), Some(SIGNED_WORD));
    expect_watch(&mut machine, 0xffff_ffff_8000_2014, Access::Store);
    assert_eq!(machine.observe_cpu().register(5), Some(42));
    expect_handler(&mut machine, 23 << 2, pc);
    assert_eq!(run(&mut machine, 1).retired, 1);
    assert_eq!(machine.observe_cpu().register(5), Some(0)); // ERET cleared the link
    assert_eq!(
        machine.observe_word(PhysicalAddress(0x2014)),
        Some(0x8142_5364)
    );
}

#[test]
fn bootstrap_watch_executes_the_supplied_general_handler() {
    let reset = 0xffff_ffff_bfc0_0000;
    let program: [u32; 7] = [
        0x3c04_a000, // lui a0, $a000
        0x3402_002a, // ori v0, zero, 42
        0x340c_2011, // ori t4, zero, $2011
        0x408c_9000, // mtc0 t4, WatchLo
        0x3c0d_0040, // lui t5, $40
        0x408d_6000, // mtc0 t5, Status (BEV=1, ERL=0)
        0xac82_2014, // sw v0, $2014(a0)
    ];
    let mut rom = vec![0; 0x7c0];
    for (offset, words) in [(0, program.as_slice()), (0x380, HANDLER.as_slice())] {
        for (dst, word) in rom[offset..].as_chunks_mut::<4>().0.iter_mut().zip(words) {
            *dst = word.to_be_bytes();
        }
    }
    let mut machine = Machine::load_bootstrap_test_program(&rom).unwrap();
    assert_eq!(
        run(&mut machine, 7),
        RunReport {
            exit: ExecutionExit::WatchpointDelivered {
                address: VirtualAddress(0xffff_ffff_a000_2014),
                access: Access::Store,
            },
            retired: 6,
        }
    );
    assert_eq!(machine.observe_cpu().pc, VirtualAddress(reset + 0x380));
    assert_eq!(machine.observe_word(PhysicalAddress(0x2014)), Some(0));
    assert_eq!(run(&mut machine, 8).retired, 8); // handler, ERET, then the store
    assert_eq!(machine.observe_cpu().register(8), Some(23 << 2));
    assert_eq!(machine.observe_cpu().register(9), Some(reset + 24));
    assert_eq!(machine.observe_cpu().register(10), Some(0x0040_0002));
    assert_eq!(machine.observe_word(PhysicalAddress(0x2014)), Some(42));
}
