// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    Access, CartridgeImage, ExecutionExit, Machine, PhysicalAddress, RunReport, RunRequest,
    VirtualAddress,
};

const ROM_ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_b000_1000);
const MI_BASE: u64 = 0xffff_ffff_a430_0000;

fn load(words: &[u32]) -> Machine {
    let mut bytes = vec![0; 0x1000];
    bytes[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    for word in words {
        bytes.extend_from_slice(&word.to_be_bytes());
    }
    Machine::load_cartridge_test_program(CartridgeImage::from_bytes(bytes).unwrap(), ROM_ENTRY)
        .unwrap()
}

fn run(machine: &mut Machine, instruction_budget: u64) -> RunReport {
    machine.run(RunRequest {
        instruction_budget,
        stop_at: None,
        event_at: None,
    })
}

#[test]
fn reads_retail_mi_version_across_mirrors_and_restore() {
    // N64brew MIPS Interface rev. 5753 and Memory Map rev. 5763.
    let mut machine = load(&[
        0x3c08_a430, // lui t0, $a430
        0x8d02_0004, // lw v0, 4(t0)
        0x3c09_843f, // lui t1, $843f (KSEG0 alias)
        0x3529_fff0, // ori t1, t1, $fff0 (last MI mirror)
        0x9d23_0004, // lwu v1, 4(t1)
    ]);
    let initial = machine.state_digest();
    let snapshot = machine.snapshot();
    for _ in 0..2 {
        assert_eq!(
            run(&mut machine, 5),
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: 5,
            }
        );
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(2), Some(0x0202_0102));
        assert_eq!(cpu.register(3), Some(0x0202_0102));
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&snapshot);
        assert_eq!(machine.state_digest(), initial);
    }
}

#[test]
fn mi_reset_writes_preserve_unrelated_sources_mask_and_version() {
    let program = [
        0x3c08_a404, // t0 = SP registers
        0x3c09_a430, // t1 = MI registers
        0x3c0a_a43f, // t2 = final MI mirror
        0x354a_fff0,
        0x240b_0010, // SP_SET_INTR
        0xad0b_0010,
        0x240b_0002, // MI_INTR_MASK: unmask SP
        0xad2b_000c,
        0x8d30_0008, // s0 observes pending SP
        0x240b_ffff,
        0xad4b_0008, // sw t3, mirrored MI_INTERRUPT
        0xa12b_000b, // sb t3, MI_INTERRUPT low byte
        0xa54b_000a, // sh t3, mirrored MI_INTERRUPT low halfword
        0xad4b_0004, // sw t3, mirrored MI_VERSION
        0xa52b_0006, // sh t3, MI_VERSION low halfword
        0xfd4b_0008, // sd t3, only the read-only high word reaches MI
        0x240b_0800, // MI_MODE clear DP
        0xad4b_0000, // mirrored MI_MODE
        0x8d37_0000, // s7: write command is not latched
        0x8d31_0008, // s1 still sees pending SP
        0x8d32_000c, // s2 still sees only SP unmasked
        0x8d33_0004, // s3 still sees the retail version
        0x4014_6800, // s4 still sees Cause.IP2
        0x240b_0008, // SP_CLR_INTR
        0xad0b_0010,
        0x8d35_0008,
        0x4016_6800,
    ];
    let mut machine = load(&program);
    assert_eq!(run(&mut machine, 10).retired, 10);
    assert_eq!(machine.observe_cpu().register(16), Some(1));
    let snapshot = machine.snapshot();
    let mut digest = None;
    for _ in 0..2 {
        assert_eq!(
            run(&mut machine, 17),
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: 17,
            }
        );
        let cpu = machine.observe_cpu();
        for (register, value) in [
            (17, 1),
            (18, 1),
            (19, 0x0202_0102),
            (20, 0x400),
            (21, 0),
            (22, 0),
            (23, 0),
        ] {
            assert_eq!(cpu.register(register), Some(value), "r{register}");
        }
        let end = machine.state_digest();
        assert_eq!(*digest.get_or_insert(end), end);
        machine.restore(&snapshot);
    }
}

#[test]
fn other_mi_accesses_stop_before_effects() {
    let mut machine = load(&[0x3c08_a430, 0xdd02_0000]); // ld v0, 0(t0)
    assert_eq!(run(&mut machine, 1).retired, 1);
    let before = machine.state_digest();
    assert_eq!(
        run(&mut machine, 1),
        RunReport {
            exit: ExecutionExit::UnsupportedAddress {
                address: VirtualAddress(MI_BASE),
                access: Access::Load,
            },
            retired: 0,
        }
    );
    assert_eq!(machine.state_digest(), before);

    let mut machine = load(&[
        0x3c08_a430, // lui t0, $a430
        0x3508_0004, // ori t0, t0, 4
        0x0100_0008, // jr t0
        0,           // nop
    ]);
    assert_eq!(run(&mut machine, 4).retired, 4);
    let before = machine.state_digest();
    assert_eq!(
        run(&mut machine, 1),
        RunReport {
            exit: ExecutionExit::UnsupportedAddress {
                address: VirtualAddress(MI_BASE + 4),
                access: Access::Fetch,
            },
            retired: 0,
        }
    );
    assert_eq!(machine.state_digest(), before);
}

#[test]
fn direct_ram_kernel_keeps_mi_version_unmapped() {
    let bytes = [0x3c08_a430u32, 0x8d02_0004]
        .into_iter()
        .flat_map(u32::to_be_bytes)
        .collect::<Vec<_>>();
    let mut machine = Machine::load_kernel_test_program(
        PhysicalAddress(0),
        VirtualAddress(0xffff_ffff_a000_0000),
        &bytes,
    )
    .unwrap();
    assert_eq!(run(&mut machine, 1).retired, 1);
    let before = machine.state_digest();
    assert_eq!(
        run(&mut machine, 1),
        RunReport {
            exit: ExecutionExit::UnsupportedAddress {
                address: VirtualAddress(MI_BASE + 4),
                access: Access::Load,
            },
            retired: 0,
        }
    );
    assert_eq!(machine.state_digest(), before);
}
