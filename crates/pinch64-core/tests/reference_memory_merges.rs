// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    Access, ExecutionExit, IntegerIrReport, Machine, PhysicalAddress, RunReport, RunRequest,
    VirtualAddress,
};

const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_a000_1000);
const DATA: PhysicalAddress = PhysicalAddress(0x2000);
const LWL: u32 = 0x8902_0000;
const LWR: u32 = 0x9902_0000;
const LDL: u32 = 0x6902_0000;
const LDR: u32 = 0x6d02_0000;
const SWL: u32 = 0xa902_0000;
const SWR: u32 = 0xb902_0000;
const SDL: u32 = 0xb102_0000;
const SDR: u32 = 0xb502_0000;
const TARGET: u64 = 0x1122_3344_80aa_bbcc;
const DATA0: u64 = 0x8912_fe34_c567_e89a;
const DATA1: u64 = 0xdead_beef_0123_4567;

fn image(instructions: &[u32]) -> Vec<u8> {
    let mut image = vec![0; 0x2018];
    let setup = [
        0x3c08_a000u32, // lui t0, $a000
        0x3508_2000,    // ori t0, t0, $2000
        0xdd02_0010,    // ld v0, $10(t0)
    ];
    for (dst, word) in image[0x1000..]
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(setup.iter().chain(instructions))
    {
        *dst = word.to_be_bytes();
    }
    for (dst, word) in image[0x2000..]
        .as_chunks_mut::<8>()
        .0
        .iter_mut()
        .zip([DATA0, DATA1, TARGET])
    {
        *dst = word.to_be_bytes();
    }
    image
}

fn load(instructions: &[u32]) -> Machine {
    Machine::load_kernel_test_program(PhysicalAddress(0), ENTRY, &image(instructions)).unwrap()
}

fn load_cached(instructions: &[u32]) -> (Machine, u64) {
    const CACHE_SETUP: [u32; 7] = [
        0x4009_8000, // mfc0 t1, Config
        0x3929_0001, // xori t1, t1, 1 (K0=3)
        0x4089_8000, // mtc0 t1, Config
        0,
        0,
        0x3c08_8000, // lui t0, $8000
        0x3508_2000, // ori t0, t0, $2000
    ];
    let program = [CACHE_SETUP.as_slice(), instructions].concat();
    (load(&program), 3 + CACHE_SETUP.len() as u64)
}

fn run(machine: &mut Machine, instruction_budget: u64) -> RunReport {
    machine.run(RunRequest {
        instruction_budget,
        stop_at: None,
        event_at: None,
    })
}

fn complete(machine: &mut Machine, retired: u64) {
    assert_eq!(
        run(machine, retired),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired
        }
    );
}

fn mixed_step(machine: &mut Machine) -> IntegerIrReport {
    machine.run_integer_ir(RunRequest {
        instruction_budget: 1,
        stop_at: None,
        event_at: None,
    })
}

fn check_merge_retirement(reference: &mut Machine) {
    let mut mixed = Machine::new(VirtualAddress(0));
    mixed.restore(&reference.snapshot());
    complete(reference, 1);
    assert_eq!(
        mixed_step(&mut mixed),
        IntegerIrReport {
            run: RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: 1
            },
            ir_retired: 1,
        }
    );
    assert_eq!(mixed.state_digest(), reference.state_digest());
}

fn data(machine: &Machine, offset: u32) -> u64 {
    let bytes = machine
        .observe_bytes(PhysicalAddress(DATA.0 + offset), 8)
        .unwrap();
    u64::from_be_bytes(bytes.try_into().unwrap())
}

#[test]
fn load_merges_cover_every_lane_and_preserve_unselected_register_bits() {
    // NEC VR4300 chapter 16 tables, big-endian memory diagram. The word
    // sign bit is extended when loaded. Partial LWR preserves the upper
    // word as in ares 99a40a48 interpreter-ipu.cpp.
    let word_left = [
        0xffff_ffff_8912_fe34,
        0x12fe_34cc,
        0xffff_ffff_fe34_bbcc,
        0x34aa_bbcc,
    ];
    let word_right = [
        0x1122_3344_80aa_bb89,
        0x1122_3344_80aa_8912,
        0x1122_3344_8089_12fe,
        0xffff_ffff_8912_fe34,
    ];
    let double_left = [
        0x8912_fe34_c567_e89a,
        0x12fe_34c5_67e8_9acc,
        0xfe34_c567_e89a_bbcc,
        0x34c5_67e8_9aaa_bbcc,
        0xc567_e89a_80aa_bbcc,
        0x67e8_9a44_80aa_bbcc,
        0xe89a_3344_80aa_bbcc,
        0x9a22_3344_80aa_bbcc,
    ];
    let double_right = [
        0x1122_3344_80aa_bb89,
        0x1122_3344_80aa_8912,
        0x1122_3344_8089_12fe,
        0x1122_3344_8912_fe34,
        0x1122_3389_12fe_34c5,
        0x1122_8912_fe34_c567,
        0x1189_12fe_34c5_67e8,
        0x8912_fe34_c567_e89a,
    ];
    for (opcode, expected) in [
        (LWL, word_left.as_slice()),
        (LWR, word_right.as_slice()),
        (LDL, double_left.as_slice()),
        (LDR, double_right.as_slice()),
    ] {
        for (offset, value) in expected.iter().enumerate() {
            let word = opcode | offset as u32;
            let mut machine = load(&[word]);
            complete(&mut machine, 3);
            check_merge_retirement(&mut machine);
            assert_eq!(
                machine.observe_cpu().register(2),
                Some(*value),
                "word {word:08x}"
            );
            assert_eq!(data(&machine, 0), DATA0);
            let (mut cached, setup) = load_cached(&[word]);
            complete(&mut cached, setup);
            check_merge_retirement(&mut cached);
            assert_eq!(
                cached.observe_cpu().register(2),
                Some(*value),
                "cached {word:08x}"
            );
            assert_eq!(data(&cached, 0), DATA0);
        }
    }
}

#[test]
fn store_merges_cover_every_lane_and_preserve_neighbor_bytes() {
    let word_left = [
        0x80aa_bbcc_c567_e89a,
        0x8980_aabb_c567_e89a,
        0x8912_80aa_c567_e89a,
        0x8912_fe80_c567_e89a,
    ];
    let word_right = [
        0xcc12_fe34_c567_e89a,
        0xbbcc_fe34_c567_e89a,
        0xaabb_cc34_c567_e89a,
        0x80aa_bbcc_c567_e89a,
    ];
    let double_left = [
        0x1122_3344_80aa_bbcc,
        0x8911_2233_4480_aabb,
        0x8912_1122_3344_80aa,
        0x8912_fe11_2233_4480,
        0x8912_fe34_1122_3344,
        0x8912_fe34_c511_2233,
        0x8912_fe34_c567_1122,
        0x8912_fe34_c567_e811,
    ];
    let double_right = [
        0xcc12_fe34_c567_e89a,
        0xbbcc_fe34_c567_e89a,
        0xaabb_cc34_c567_e89a,
        0x80aa_bbcc_c567_e89a,
        0x4480_aabb_cc67_e89a,
        0x3344_80aa_bbcc_e89a,
        0x2233_4480_aabb_cc9a,
        0x1122_3344_80aa_bbcc,
    ];
    for (opcode, expected) in [
        (SWL, word_left.as_slice()),
        (SWR, word_right.as_slice()),
        (SDL, double_left.as_slice()),
        (SDR, double_right.as_slice()),
    ] {
        for (offset, value) in expected.iter().enumerate() {
            let word = opcode | offset as u32;
            let mut machine = load(&[word]);
            complete(&mut machine, 3);
            check_merge_retirement(&mut machine);
            assert_eq!(data(&machine, 0), *value, "word {word:08x}");
            assert_eq!(data(&machine, 8), DATA1);
            assert_eq!(machine.observe_cpu().register(2), Some(TARGET));

            // As in the pinned Nemu SWL write-back case, dirty merge
            // bytes stay separate from RAM until an explicit writeback.
            let (mut cached, setup) = load_cached(&[
                word,
                0xdd03_0000, // ld v1, 0(t0) (cached read)
                0xbd19_0000, // cache Hit_Write_Back_D, 0(t0)
            ]);
            complete(&mut cached, setup);
            check_merge_retirement(&mut cached);
            complete(&mut cached, 1);
            assert_eq!(
                cached.observe_cpu().register(3),
                Some(*value),
                "cached {word:08x}"
            );
            assert_eq!([data(&cached, 0), data(&cached, 8)], [DATA0, DATA1]);
            complete(&mut cached, 1);
            assert_eq!([data(&cached, 0), data(&cached, 8)], [*value, DATA1]);
        }
    }
}

#[test]
fn paired_memory_merges_resume_across_a_snapshot_in_both_orders() {
    for (pair, expected_gpr, expected_memory) in [
        ([LWL | 2, LWR | 5], 0xffff_ffff_fe34_c567, [DATA0, DATA1]),
        ([LDL | 3, LDR | 10], 0x34c5_67e8_9ade_adbe, [DATA0, DATA1]),
        ([SWL | 2, SWR | 5], TARGET, [0x8912_80aa_bbcc_e89a, DATA1]),
        (
            [SDL | 3, SDR | 10],
            TARGET,
            [0x8912_fe11_2233_4480, 0xaabb_ccef_0123_4567],
        ),
    ] {
        for words in [pair, [pair[1], pair[0]]] {
            let mut machine = load(&words);
            complete(&mut machine, 3);
            check_merge_retirement(&mut machine);
            let snapshot = machine.snapshot();
            let digest = machine.state_digest();
            for _ in 0..2 {
                check_merge_retirement(&mut machine);
                assert_eq!(machine.observe_cpu().register(2), Some(expected_gpr));
                assert_eq!([data(&machine, 0), data(&machine, 8)], expected_memory);
                machine = Machine::new(VirtualAddress(0));
                machine.restore(&snapshot);
                assert_eq!(machine.state_digest(), digest);
            }
        }
    }
}

#[test]
fn left_right_accesses_keep_the_unsupported_bus_and_legacy_profile_exits() {
    for (word, access) in [(LWL | 1, Access::Load), (SDR | 1, Access::Store)] {
        let mut machine = load(&[0x3508_4000, word]); // ori t0, t0, $4000
        complete(&mut machine, 4);
        let before = machine.state_digest();
        assert_eq!(
            run(&mut machine, 1),
            RunReport {
                exit: ExecutionExit::UnsupportedAddress {
                    address: VirtualAddress(0xffff_ffff_a000_6001),
                    access,
                },
                retired: 0,
            }
        );
        let mixed = mixed_step(&mut machine);
        assert_eq!(mixed.ir_retired, 0);
        assert_eq!(
            mixed.run.exit,
            ExecutionExit::UnsupportedAddress {
                address: VirtualAddress(0xffff_ffff_a000_6001),
                access,
            }
        );
        assert_eq!(mixed.run.retired, 0);
        assert_eq!(machine.state_digest(), before);
        let bytes = image(&[word]);
        for mut legacy in [
            Machine::load_test_program(PhysicalAddress(0), ENTRY, &bytes).unwrap(),
            Machine::load_m1_program(PhysicalAddress(0), ENTRY, &bytes).unwrap(),
        ] {
            complete(&mut legacy, 3);
            let before = legacy.state_digest();
            let expected = RunReport {
                exit: ExecutionExit::UnsupportedInstruction { word },
                retired: 0,
            };
            assert_eq!(run(&mut legacy, 1), expected);
            assert_eq!(
                mixed_step(&mut legacy),
                IntegerIrReport {
                    run: expected,
                    ir_retired: 0
                }
            );
            assert_eq!(legacy.state_digest(), before);
        }
    }
}

#[test]
fn a_merge_fault_records_the_original_byte_address_before_bus_access() {
    use pinch64_core::TlbFault;

    for (word, access) in [(LWL | 3, Access::Load), (SDR | 7, Access::Store)] {
        let mut machine = load(&[
            0x3c08_0040, // lui t0, $0040 (unmapped pair)
            0x3508_3000, // ori t0, t0, $3000
            word,
        ]);
        complete(&mut machine, 5);
        let offset = u64::from(word & 7);
        let address = VirtualAddress(0x0040_3000 + offset);
        let before = machine.snapshot();
        let result = run(&mut machine, 1);
        assert_eq!(
            result,
            RunReport {
                exit: ExecutionExit::TlbFaultDelivered {
                    address,
                    access,
                    fault: TlbFault::Miss
                },
                retired: 0,
            }
        );
        assert_eq!(
            machine.observe_cpu().pc,
            VirtualAddress(0xffff_ffff_8000_0000)
        );
        assert_eq!(machine.observe_cpu().register(2), Some(TARGET));
        assert_eq!([data(&machine, 0), data(&machine, 8)], [DATA0, DATA1]);
        let mut mixed = Machine::new(VirtualAddress(0));
        mixed.restore(&before);
        assert_eq!(
            mixed_step(&mut mixed),
            IntegerIrReport {
                run: result,
                ir_retired: 0
            }
        );
        assert_eq!(mixed.state_digest(), machine.state_digest());
    }
}

#[test]
fn cached_merge_pair_replays_two_dirty_lines_before_writeback() {
    // Big-endian SDL/SDR writes the eight bytes across two cache lines.
    // A snapshot after SDL must retain the dirty first set of lanes.
    let (mut machine, setup) = load_cached(&[
        SDL | 13,
        SDR | 20,
        0xbd19_0000, // cache Hit_Write_Back_D, 0(t0)
        0xbd19_0010, // cache Hit_Write_Back_D, $10(t0)
    ]);
    complete(&mut machine, setup);
    check_merge_retirement(&mut machine);
    let snapshot = machine.snapshot();
    let saved = machine.state_digest();
    for _ in 0..2 {
        check_merge_retirement(&mut machine);
        assert_eq!([data(&machine, 8), data(&machine, 16)], [DATA1, TARGET]);
        complete(&mut machine, 2);
        assert_eq!(
            [data(&machine, 8), data(&machine, 16)],
            [0xdead_beef_0111_2233, 0x4480_aabb_ccaa_bbcc]
        );
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&snapshot);
        assert_eq!(machine.state_digest(), saved);
    }
}
