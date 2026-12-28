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
fn supplied_pif_rom_byte_and_halfword_loads_use_the_aligned_si_word() {
    let program = [
        0x3c08_bfc0, // lui t0, $bfc0 (supplied PIF ROM)
        0x8102_07bc, // lb v0, first byte of final ROM word
        0x9103_07bd, // lbu v1, second byte
        0x8504_07be, // lh a0, final aligned halfword
        0x9505_07be, // lhu a1, same lane, zero extending
        0x9106_07bf, // lbu a2, final byte
    ];
    let rom = firmware(&[(0, &program), (0x7bc, &[0x8041_dead])]);
    let mut machine = Machine::load_bootstrap_test_program(&rom).unwrap();
    assert_eq!(
        run(&mut machine, program.len() as u64),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: program.len() as u64
        },
    );
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(2), Some(0xffff_ffff_ffff_ff80));
    assert_eq!(cpu.register(3), Some(0x41));
    assert_eq!(cpu.register(4), Some(0xffff_ffff_ffff_dead));
    assert_eq!(cpu.register(5), Some(0xdead));
    assert_eq!(cpu.register(6), Some(0xad));
}

#[test]
fn bootstrap_handler_can_set_and_clear_the_status_reset_indicator() {
    let rom = firmware(&[(
        0,
        &[
            0x3c08_0010, // lui t0, $10 (Status.SR)
            0x4088_6000, // mtc0 t0, Status
            0x4002_6000, // mfc0 v0, Status
            0x4080_6000, // mtc0 zero, Status
            0x4003_6000, // mfc0 v1, Status
        ],
    )]);
    let mut machine = Machine::load_bootstrap_test_program(&rom).unwrap();
    assert_eq!(
        run(&mut machine, 5),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: 5,
        }
    );
    assert_eq!(machine.observe_cpu().register(2), Some(0x0010_0000));
    assert_eq!(machine.observe_cpu().register(3), Some(0));
}

#[test]
fn bootstrap_nmi_executes_the_uncached_handler_and_restarts_at_error_epc() {
    const ENTRY: u64 = 0xffff_ffff_a000_1000;
    let code = [
        0x3403_8321_u32, // ori v1, zero, $8321
        0x1000_0001,     // beq zero, zero, +1
        0x2442_0001,     // addiu v0, v0, 1, executes once after restart
        0x4004_6000,     // mfc0 a0, Status after ERET
    ];
    // NEC §6.4.6 makes NMI independent of IE, EXL and ERL. §6.3.12
    // uses the branch PC if the error interrupted a pending delay slot.
    for status in [0, 6] {
        let rom = firmware(&[
            (
                0,
                &[
                    0x4008_6000,          // mfc0 t0, Status
                    0x3c09_0010,          // lui t1, $10 (SR)
                    0x0109_5024,          // and t2, t0, t1
                    0x1540_001c,          // bnez t2, handler at ROM offset $80
                    0,                    // nop
                    0x340b_0200,          // ori t3, zero, $200 (IP1)
                    0x408b_6800,          // mtc0 t3, Cause
                    0x340b_0000 | status, // ori t3, zero, starting Status
                    0x408b_6000,          // mtc0 t3, Status
                    0x3c0c_a000,          // lui t4, $a000
                    0x358c_1000,          // ori t4, t4, $1000
                    0x0180_0008,          // jr t4
                    0,                    // nop
                ],
            ),
            (
                0x80,
                &[
                    0x4030_f000, // dmfc0 s0, ErrorEPC
                    0x4011_6000, // mfc0 s1, Status
                    0x4012_6800, // mfc0 s2, Cause
                    0x4033_7000, // dmfc0 s3, EPC
                    0x4200_0018, // eret
                ],
            ),
        ]);

        for ticks in [14, 15] {
            let mut machine = Machine::load_bootstrap_test_program(&rom).unwrap();
            for (offset, byte) in code.into_iter().flat_map(u32::to_be_bytes).enumerate() {
                machine
                    .record_test_write(PhysicalAddress(0x1000 + offset as u32), byte)
                    .unwrap();
            }
            assert_eq!(run(&mut machine, ticks).retired, ticks);
            let cpu = machine.observe_cpu();
            assert_eq!(cpu.delay_slot.is_some(), ticks == 15);
            assert_eq!(cpu.pc, VirtualAddress(ENTRY + (ticks - 13) * 4));
            assert!(machine.deliver_bootstrap_nmi());
            let entered = machine.observe_cpu();
            assert_eq!(entered.pc, VirtualAddress(RESET));
            assert_eq!(entered.time, cpu.time);
            assert_eq!(entered.delay_slot, None);
            assert_eq!(entered.registers(), cpu.registers());
            assert_eq!(machine.observe_word(PhysicalAddress(0x1000)), Some(code[0]));

            let snapshot = machine.snapshot();
            let mut replay = Machine::new(VirtualAddress(0));
            replay.restore(&snapshot);
            assert_eq!(machine.state_digest(), replay.state_digest());
            for candidate in [&mut machine, &mut replay] {
                assert_eq!(
                    candidate.run(RunRequest {
                        instruction_budget: 10,
                        stop_at: Some(VirtualAddress(ENTRY + 4)),
                        event_at: None,
                    }),
                    RunReport {
                        exit: ExecutionExit::ReachedPc,
                        retired: 10,
                    }
                );
                let handler = candidate.observe_cpu();
                assert_eq!(handler.register(16), Some(ENTRY + 4));
                assert_eq!(handler.register(17), Some(u64::from(0x0050_0004 | status)));
                assert_eq!(handler.register(18), Some(0x200));
                assert_eq!(handler.register(19), Some(0));
                assert_eq!(run(candidate, 3).retired, 3);
                let resumed = candidate.observe_cpu();
                assert_eq!(resumed.register(2), Some(1));
                assert_eq!(resumed.register(3), Some(0x8321));
                assert_eq!(
                    resumed.register(4),
                    Some(u64::from(0x0050_0000 | (status & 2)))
                );
            }
            assert_eq!(machine.state_digest(), replay.state_digest());
        }
    }

    let mut legacy = Machine::new(VirtualAddress(0));
    let digest = legacy.state_digest();
    assert!(!legacy.deliver_bootstrap_nmi());
    assert_eq!(legacy.state_digest(), digest);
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
