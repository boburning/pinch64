// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{Access, ExecutionExit, Machine, PhysicalAddress, RunRequest, VirtualAddress};

const ENTRY: u64 = 0xffff_ffff_a000_1000;

fn load(words: &[u32]) -> Machine {
    let bytes: Vec<_> = words.iter().flat_map(|word| word.to_be_bytes()).collect();
    Machine::load_test_program(PhysicalAddress(0x1000), VirtualAddress(ENTRY), &bytes).unwrap()
}

fn run_to(machine: &mut Machine, offset: u64) -> ExecutionExit {
    machine
        .run(RunRequest {
            stop_at: Some(VirtualAddress(ENTRY + offset)),
            instruction_budget: 32,
            event_at: None,
        })
        .exit
}

#[test]
fn aligned_transfers_preserve_width_byte_order_and_extension() {
    // MIPS IV Instruction Set rev. 3.2, LD (A-80), LWU (A-104) and SD
    // (A-126), using their MIPS III rules and big-endian kernel memory.
    let mut machine = load(&[
        0x3c08_a000, // lui t0, $a000
        0x3508_2010, // ori t0, t0, $2010
        0x3c09_89ab, // lui t1, $89ab
        0x3529_cdef, // ori t1, t1, $cdef
        0x3c0a_0123, // lui t2, $0123
        0x354a_4567, // ori t2, t2, $4567
        0xad09_fff0, // sw t1, -16(t0)
        0xad0a_fff4, // sw t2, -12(t0)
        0xdd02_fff0, // ld v0, -16(t0)
        0xfd02_0000, // sd v0, 0(t0)
        0x9d03_0000, // lwu v1, 0(t0)
        0x8d04_0000, // lw a0, 0(t0)
        0x9d05_0004, // lwu a1, 4(t0)
        0xa109_0008, // sb t1, 8(t0)
        0xa50a_000a, // sh t2, 10(t0)
    ]);

    let mut mixed = Machine::new(VirtualAddress(0));
    mixed.restore(&machine.snapshot());
    assert_eq!(run_to(&mut machine, 60), ExecutionExit::ReachedPc);
    let report = mixed.run_integer_ir(RunRequest {
        stop_at: Some(VirtualAddress(ENTRY + 60)),
        instruction_budget: 32,
        event_at: None,
    });
    assert_eq!(report.run.exit, ExecutionExit::ReachedPc);
    let cpu = mixed.observe_cpu();
    assert_eq!(cpu.time.retired(), 15);
    assert_eq!(cpu.register(2), Some(0x89ab_cdef_0123_4567));
    assert_eq!(cpu.register(3), Some(0x0000_0000_89ab_cdef));
    assert_eq!(cpu.register(4), Some(0xffff_ffff_89ab_cdef));
    assert_eq!(cpu.register(5), Some(0x0123_4567));
    assert_eq!(
        mixed.observe_bytes(PhysicalAddress(0x200c), 16),
        Some(
            [
                0, 0, 0, 0, 0x89, 0xab, 0xcd, 0xef, 1, 0x23, 0x45, 0x67, 0xef, 0, 0x45, 0x67
            ]
            .as_slice()
        )
    );
    assert_eq!(mixed.state_digest(), machine.state_digest());
    assert_eq!(report.ir_retired, 15);
}

#[test]
fn faults_leave_the_delay_slot_unretired_and_state_unchanged() {
    for (instruction, access, offset, misaligned) in [
        (0xdd02_0004, Access::Load, 4, true),   // ld v0, 4(t0)
        (0xfd02_0004, Access::Store, 4, true),  // sd v0, 4(t0)
        (0x9d02_0002, Access::Load, 2, true),   // lwu v0, 2(t0)
        (0xdd02_0000, Access::Load, 0, false),  // ld v0, 0(t0)
        (0xfd02_0000, Access::Store, 0, false), // sd v0, 0(t0)
    ] {
        let mut machine = load(&[
            0x3c08_a000, // lui t0, $a000
            0x3508_4000, // ori t0, t0, $4000 (first address beyond test RAM)
            0x2402_002a, // addiu v0, zero, 42
            0x1000_0002, // beq zero, zero, +2
            instruction, // faulting delay slot
        ]);
        assert_eq!(run_to(&mut machine, 16), ExecutionExit::ReachedPc);
        let mut mixed = Machine::new(VirtualAddress(0));
        mixed.restore(&machine.snapshot());
        let before = machine.observe_cpu();
        assert_eq!(
            before.delay_slot.unwrap().branch_pc,
            VirtualAddress(ENTRY + 12)
        );
        let digest = machine.state_digest();
        let address = VirtualAddress(0xffff_ffff_a000_4000 + offset);
        let expected = if misaligned {
            ExecutionExit::AddressError { address, access }
        } else {
            ExecutionExit::UnsupportedAddress { address, access }
        };
        assert_eq!(run_to(&mut machine, 24), expected);
        let report = mixed.run_integer_ir(RunRequest {
            stop_at: Some(VirtualAddress(ENTRY + 24)),
            instruction_budget: 32,
            event_at: None,
        });
        assert_eq!(report.run.exit, expected);
        assert_eq!(report.run.retired, 0);
        assert_eq!(report.ir_retired, 0);
        assert_eq!(mixed.state_digest(), digest);
        assert_eq!(machine.observe_cpu(), before);
        assert_eq!(machine.state_digest(), digest);
    }
}
