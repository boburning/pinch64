// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    ExecutionExit, Machine, PhysicalAddress, RunReport, RunRequest, VirtualAddress,
};

const ENTRY: u64 = 0xffff_ffff_a000_1000;
const VECTOR: VirtualAddress = VirtualAddress(0xffff_ffff_8000_0180);
const FIRST: u64 = 0x89ab_cdef_0123_4567;
const SECOND: u64 = 0x1357_9bdf_8765_4321;
const PRELOAD: [u32; 3] = [0x3c08_a000, 0xdd01_2000, 0xdd02_2008];

fn load(program: &[u32], handler: &[u32]) -> Machine {
    let mut image = vec![0; 0x2010];
    let mut place = |address: usize, words: &[u32]| {
        for (bytes, word) in image[address..]
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(words)
        {
            *bytes = word.to_be_bytes();
        }
    };
    place(0x180, handler);
    place(0x1000, &PRELOAD);
    place(0x100c, program);
    image[0x2000..0x2008].copy_from_slice(&FIRST.to_be_bytes());
    image[0x2008..0x2010].copy_from_slice(&SECOND.to_be_bytes());
    Machine::load_kernel_test_program(PhysicalAddress(0), VirtualAddress(ENTRY), &image).unwrap()
}

fn run(
    machine: &mut Machine,
    stop_at: Option<VirtualAddress>,
    instruction_budget: u64,
) -> RunReport {
    machine.run(RunRequest {
        stop_at,
        instruction_budget,
        event_at: None,
    })
}

#[test]
fn transfers_preserve_raw_halves_and_fr_changes_only_the_view() {
    // NEC VR4300 §7.2.2 and pinned nemu64-test full_vs_half_mode.
    let prepare = [
        0x3c04_2400, // lui a0, $2400 (CU1 and FR)
        0x4084_6000, // mtc0 a0, Status
        0x44a1_0000, // dmtc1 at, f0
        0x44a2_0800, // dmtc1 v0, f1
        0x44a2_1800, // dmtc1 v0, f3
        0x440a_0800, // mfc1 t2, f1
        0x4481_0800, // mtc1 at, f1 (only low half)
        0x442f_0800, // dmfc1 t7, f1
        0x3c04_2000, // lui a0, $2000 (CU1, FR clear)
        0x4084_6000, // mtc0 a0, Status
        0x442b_0800, // dmfc1 t3, f1 (f0)
        0x440c_0800, // mfc1 t4, f1 (high half of f0)
        0x4482_0800, // mtc1 v0, f1 (high half of f0)
        0x44a1_1800, // dmtc1 at, f3 (f2)
        0x4482_1000, // mtc1 v0, f2 (low half of f2)
    ];
    let verify = [
        0x442d_0000, // dmfc1 t5, f0
        0x442e_1800, // dmfc1 t6, f3 (f2)
        0x3c04_2400, // lui a0, $2400 (CU1 and FR)
        0x4084_6000, // mtc0 a0, Status
        0x4430_0800, // dmfc1 s0, f1
        0x4431_1800, // dmfc1 s1, f3
        0x4400_1800, // mfc1 zero, f3
    ];
    let mut machine = load(&[prepare.as_slice(), &verify].concat(), &[]);
    let before = (PRELOAD.len() + prepare.len()) as u64;
    assert_eq!(
        run(
            &mut machine,
            Some(VirtualAddress(ENTRY + 4 * before)),
            before
        ),
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: before
        }
    );
    let snapshot = machine.snapshot();
    let digest = machine.state_digest();
    for _ in 0..2 {
        let last = ENTRY + 4 * (before + verify.len() as u64);
        assert_eq!(
            run(
                &mut machine,
                Some(VirtualAddress(last)),
                verify.len() as u64
            ),
            RunReport {
                exit: ExecutionExit::ReachedPc,
                retired: verify.len() as u64
            }
        );
        let cpu = machine.observe_cpu();
        for (register, value) in [
            (0, 0),
            (10, 0xffff_ffff_8765_4321),
            (11, FIRST),
            (12, 0xffff_ffff_89ab_cdef),
            (13, 0x8765_4321_0123_4567),
            (14, 0x89ab_cdef_8765_4321),
            (15, 0x1357_9bdf_0123_4567),
            (16, 0x1357_9bdf_0123_4567),
            (17, SECOND),
        ] {
            assert_eq!(cpu.register(register), Some(value), "GPR {register}");
        }
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&snapshot);
        assert_eq!(machine.state_digest(), digest);
    }
}

#[test]
fn disabled_cop1_move_is_precise_in_a_delay_slot_and_retries_after_eret() {
    // NEC VR4300 §6.4.12. CU1 is checked before a move writes the FPR.
    let program = [
        0x3c04_2000, // lui a0, $2000
        0x4084_6000, // mtc0 a0, Status
        0x44a2_0000, // dmtc1 v0, f0
        0x4080_6000, // mtc0 zero, Status
        0x1000_0001, // beq zero, zero, +1
        0x44a1_0000, // dmtc1 at, f0 (delay slot)
        0x4426_0000, // dmfc1 a2, f0
    ];
    let handler = [
        0x4009_6800, // mfc0 t1, Cause
        0x400a_7000, // mfc0 t2, EPC
        0x400b_6000, // mfc0 t3, Status
        0x3c08_2000, // lui t0, $2000
        0x3508_0002, // ori t0, $0002
        0x4088_6000, // mtc0 t0, Status (enable CU1 under EXL)
        0x4427_0000, // dmfc1 a3, f0 (value before retry)
        0x4200_0018, // eret
    ];
    let mut machine = load(&program, &handler);
    assert_eq!(run(&mut machine, None, 8).retired, 8);
    let before = machine.observe_cpu();
    assert_eq!(before.pc.0, ENTRY + 32);
    assert!(before.delay_slot.is_some());
    let result = run(&mut machine, None, 1);
    assert_eq!(
        result,
        RunReport {
            exit: ExecutionExit::Cop1UnusableDelivered,
            retired: 0
        }
    );
    let delivered = machine.observe_cpu();
    assert_eq!(delivered.pc, VECTOR);
    assert_eq!(delivered.time, before.time);
    assert_eq!(delivered.delay_slot, None);
    assert_eq!(delivered.registers(), before.registers());

    let stop = VirtualAddress(ENTRY + 4 * (PRELOAD.len() + program.len()) as u64);
    assert_eq!(
        run(&mut machine, Some(stop), 11),
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: 11
        }
    );
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(9), Some(0xffff_ffff_9000_002c)); // BD, CE=1, CpU=11
    assert_eq!(cpu.register(10), Some(ENTRY + 28)); // Branch, not slot address.
    assert_eq!(cpu.register(11), Some(2)); // EXL set, CU1 clear.
    assert_eq!(cpu.register(7), Some(SECOND));
    assert_eq!(cpu.register(6), Some(FIRST));
}

#[test]
fn unsupported_cop1_work_leaves_legacy_and_enabled_test_state_intact() {
    const ADD_S: u32 = 0x4602_0800;
    const MFC1: u32 = 0x4406_0800;
    let mut machine = Machine::load_test_program(
        PhysicalAddress(0x1000),
        VirtualAddress(ENTRY),
        &MFC1.to_be_bytes(),
    )
    .unwrap();
    let legacy_digest = machine.state_digest();
    assert_eq!(
        run(&mut machine, None, 1),
        RunReport {
            exit: ExecutionExit::UnsupportedInstruction { word: MFC1 },
            retired: 0
        }
    );
    assert_eq!(machine.state_digest(), legacy_digest);

    let mut machine = load(
        &[
            0x3c04_2400, // lui a0, $2400 (CU1 and FR)
            0x4084_6000, // mtc0 a0, Status
            0x44a1_0800, // dmtc1 at, f1
            ADD_S,
        ],
        &[],
    );
    assert_eq!(run(&mut machine, None, 6).retired, 6);
    let digest = machine.state_digest();
    assert_eq!(
        run(&mut machine, None, 1),
        RunReport {
            exit: ExecutionExit::UnsupportedInstruction { word: ADD_S },
            retired: 0
        }
    );
    assert_eq!(machine.state_digest(), digest);
}
