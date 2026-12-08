// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    Access, ExecutionExit, Machine, PhysicalAddress, RunReport, RunRequest, SoftwareException,
    TestLoadError, TlbFault, VirtualAddress,
};

const RESET: u64 = 0xffff_ffff_bfc0_0000;
const ROM_BYTES: usize = 0x7c0;

fn firmware(fragments: &[(usize, &[u32])]) -> Vec<u8> {
    let mut bytes = vec![0; ROM_BYTES];
    for (offset, words) in fragments {
        for (destination, word) in bytes[*offset..]
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(*words)
        {
            *destination = word.to_be_bytes();
        }
    }
    bytes
}

fn run(machine: &mut Machine, budget: u64) -> RunReport {
    machine.run(RunRequest {
        stop_at: None,
        instruction_budget: budget,
        event_at: None,
    })
}

#[test]
fn bootstrap_general_handler_executes_and_can_return_to_the_normal_vector() {
    // NEC Tables 6-3/6-4: BEV selects base BFC0_0200; general adds 0x180.
    let rom = firmware(&[
        (
            0,
            &[
                0x4008_6000, // mfc0 t0, Status at the reset entry
                0x3c09_0040, // lui t1, $0040 (BEV)
                0x4089_6000, // mtc0 t1, Status, clearing ERL
                0,
                0x0000_000c, // syscall, bootstrap vector
                0x3402_1234, // ori v0, zero, $1234, resume after syscall
                0x4080_6000, // mtc0 zero, Status, clear BEV
                0,
                0x0000_000d, // break, normal vector
            ],
        ),
        (
            0x380,
            &[
                0x4010_6800, // mfc0 s0, Cause
                0x4011_7000, // mfc0 s1, EPC
                0x262a_0004, // addiu t2, s1, 4, skip the syscall
                0x408a_7000, // mtc0 t2, EPC
                0,
                0x4200_0018, // eret
            ],
        ),
    ]);
    let mut machine = Machine::load_bootstrap_test_program(&rom).unwrap();
    assert_eq!(machine.observe_cpu().pc, VirtualAddress(RESET));
    for (offset, byte) in 0x3403_5678u32.to_be_bytes().into_iter().enumerate() {
        machine
            .record_test_write(PhysicalAddress(0x180 + offset as u32), byte)
            .unwrap();
    }
    assert_eq!(
        run(&mut machine, 12),
        RunReport {
            exit: ExecutionExit::SoftwareExceptionDelivered {
                exception: SoftwareException::Syscall,
            },
            retired: 4,
        }
    );
    assert_eq!(machine.observe_cpu().register(8), Some(0x0040_0004));
    assert_eq!(machine.observe_cpu().pc, VirtualAddress(RESET + 0x380));
    let snapshot = machine.snapshot();
    let at_vector = machine.state_digest();
    for _ in 0..2 {
        assert_eq!(
            run(&mut machine, 12),
            RunReport {
                exit: ExecutionExit::SoftwareExceptionDelivered {
                    exception: SoftwareException::Breakpoint,
                },
                retired: 9,
            }
        );
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(16), Some(0x20));
        assert_eq!(cpu.register(17), Some(RESET + 0x10));
        assert_eq!(cpu.register(2), Some(0x1234));
        assert_eq!(cpu.pc, VirtualAddress(0xffff_ffff_8000_0180));
        assert_eq!(run(&mut machine, 1).retired, 1);
        assert_eq!(machine.observe_cpu().register(3), Some(0x5678));
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&snapshot);
        assert_eq!(machine.state_digest(), at_vector);
    }
}

#[test]
fn bootstrap_first_tlb_miss_and_nested_miss_execute_distinct_handlers() {
    for (mode, offset) in [(0, 0x200), (0x80, 0x280), (2, 0x380), (0x82, 0x380)] {
        let rom = firmware(&[
            (
                0,
                &[
                    0x3c08_0040,        // lui t0, $0040 (BEV)
                    0x3508_0000 | mode, // ori t0, t0, KX/EXL
                    0x4088_6000,        // mtc0 t0, Status
                    0,
                    0x3c09_0040, // lui t1, $0040, unmapped VA without ERL
                    0x8d22_0000, // lw v0, 0(t1)
                ],
            ),
            (0x200, &[0x3403_0200]), // ori v1, zero, $0200
            (0x280, &[0x3403_0280]), // ori v1, zero, $0280
            (0x380, &[0x3403_0380]), // ori v1, zero, $0380
        ]);
        let mut machine = Machine::load_bootstrap_test_program(&rom).unwrap();
        assert_eq!(
            run(&mut machine, 10),
            RunReport {
                exit: ExecutionExit::TlbFaultDelivered {
                    address: VirtualAddress(0x0040_0000),
                    access: Access::Load,
                    fault: TlbFault::Miss,
                },
                retired: 5,
            }
        );
        assert_eq!(machine.observe_cpu().pc, VirtualAddress(RESET + offset));
        assert_eq!(run(&mut machine, 1).retired, 1);
        assert_eq!(machine.observe_cpu().register(3), Some(offset));
    }
}

#[test]
fn bootstrap_rom_readback_stops_at_the_pif_ram_boundary() {
    // The last ROM word is offset $7bc. PIF RAM starts at $7c0.
    let mut rom = firmware(&[
        (
            0,
            &[
                0x3c08_bfc0, // lui t0, $bfc0
                0x8d02_07bc, // lw v0, $7bc(t0)
                0x8d03_07c0, // lw v1, $7c0(t0), outside the supplied ROM
            ],
        ),
        (0x7bc, &[0x1357_9bdf]),
    ]);
    assert!(matches!(
        Machine::load_bootstrap_test_program(&rom[..ROM_BYTES - 4]),
        Err(TestLoadError::InvalidProgram)
    ));
    let mut machine = Machine::load_bootstrap_test_program(&rom).unwrap();
    rom[ROM_BYTES - 1] ^= 1;
    let other = Machine::load_bootstrap_test_program(&rom).unwrap();
    assert_ne!(machine.state_digest(), other.state_digest());
    assert_eq!(run(&mut machine, 2).retired, 2);
    assert_eq!(machine.observe_cpu().register(2), Some(0x1357_9bdf));
    let digest = machine.state_digest();
    assert_eq!(
        run(&mut machine, 1),
        RunReport {
            exit: ExecutionExit::UnsupportedAddress {
                address: VirtualAddress(RESET + 0x7c0),
                access: Access::Load,
            },
            retired: 0,
        }
    );
    assert_eq!(machine.state_digest(), digest);
}

#[test]
fn bootstrap_interrupt_uses_the_general_vector_before_the_next_instruction() {
    let rom = firmware(&[
        (
            0,
            &[
                0x3c08_0040, // lui t0, $0040 (BEV)
                0x3508_0101, // ori t0, t0, $0101 (IE | IM0)
                0x4088_6000, // mtc0 t0, Status
                0x3409_0100, // ori t1, zero, $0100 (Cause.IP0)
                0x4089_6800, // mtc0 t1, Cause
                0x3402_2468, // ori v0, zero, $2468 (resume after acknowledgment)
            ],
        ),
        (
            0x380,
            &[
                0x400a_7000, // mfc0 t2, EPC
                0x4080_6800, // mtc0 zero, Cause, clear the interrupt
                0,
                0x4200_0018, // eret
            ],
        ),
    ]);
    let mut machine = Machine::load_bootstrap_test_program(&rom).unwrap();
    assert_eq!(
        run(&mut machine, 10),
        RunReport {
            exit: ExecutionExit::InterruptDelivered,
            retired: 5,
        }
    );
    assert_eq!(machine.observe_cpu().pc, VirtualAddress(RESET + 0x380));
    assert_eq!(machine.observe_cpu().register(2), Some(0));
    assert_eq!(run(&mut machine, 5).retired, 5);
    assert_eq!(machine.observe_cpu().register(10), Some(RESET + 0x14));
    assert_eq!(machine.observe_cpu().register(2), Some(0x2468));
}
