// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    Access, CartridgeImage, ExecutionExit, Machine, RunReport, RunRequest, VirtualAddress,
};

const ENTRY: u64 = 0xffff_ffff_b000_1000;

fn load(words: &[u32]) -> Machine {
    let mut image = vec![0; 0x1000 + 4 * words.len()];
    image[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    for (dst, word) in image[0x1000..].as_chunks_mut::<4>().0.iter_mut().zip(words) {
        *dst = word.to_be_bytes();
    }
    Machine::load_cartridge_test_program(
        CartridgeImage::from_bytes(image).unwrap(),
        VirtualAddress(ENTRY),
    )
    .unwrap()
}

fn run(machine: &mut Machine, stop: Option<u64>, budget: u64) -> RunReport {
    machine.run(RunRequest {
        stop_at: stop.map(VirtualAddress),
        instruction_budget: budget,
        event_at: None,
    })
}

#[test]
fn cpu_installs_and_fetches_dmem_code_without_aliasing_imem() {
    // N64brew RSP Interface rev. 5376 and Memory Map rev. 5763.
    // The last 8 KiB mirror selects the same two separate banks.
    let program = [
        0x3c08_a400, // lui t0, $a400, DMEM base
        0x3c09_a403, // lui t1, $a403
        0x3529_e000, // ori t1, t1, $e000, last DMEM mirror
        0x3c0a_2402, // lui t2, $2402
        0x354a_002a, // ori t2, t2, $002a (addiu v0, zero, 42)
        0xad2a_0040, // sw t2, $40(t1), install via mirror
        0x3c0a_03e0, // lui t2, $03e0
        0x354a_0008, // ori t2, t2, $0008 (jr ra)
        0xad0a_0044, // sw t2, $44(t0)
        0xad00_0048, // sw zero, $48(t0) (nop)
        0x240b_00aa, // addiu t3, zero, $aa
        0xad0b_1040, // sw t3, $1040(t0), IMEM at corresponding offset
        0x8d0c_0040, // lw t4, $40(t0), observe DMEM change
        0x8d2d_1040, // lw t5, $1040(t1), observe IMEM through mirror
        0x350e_0040, // ori t6, t0, $40, DMEM entry
        0x01c0_f809, // jalr ra, t6
        0,           // nop (live JALR slot at snapshot)
        0x2403_0055, // addiu v1, zero, $55 (return)
        0,
    ];
    let mut machine = load(&program);
    assert_eq!(
        run(&mut machine, Some(ENTRY + 0x40), 16),
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: 16
        }
    );
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(12), Some(0x2402_002a));
    assert_eq!(cpu.register(13), Some(0xaa));
    assert_eq!(
        cpu.delay_slot.unwrap().resume_pc,
        VirtualAddress(0xffff_ffff_a400_0040)
    );
    let snapshot = machine.snapshot();
    let digest = machine.state_digest();

    for _ in 0..2 {
        assert_eq!(
            run(&mut machine, Some(ENTRY + 0x48), 5),
            RunReport {
                exit: ExecutionExit::ReachedPc,
                retired: 5
            }
        );
        assert_eq!(machine.observe_cpu().register(2), Some(42));
        assert_eq!(machine.observe_cpu().register(3), Some(0x55));
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&snapshot);
        assert_eq!(machine.state_digest(), digest);
    }
}

#[test]
fn unsupported_sp_local_accesses_stop_before_effects() {
    for (setup, word, address) in [
        (0x3c08_a400, 0x9102_0000, 0xffff_ffff_a400_0000), // lbu v0, 0(t0)
        (0x3c08_a400, 0xdd02_0000, 0xffff_ffff_a400_0000), // ld v0, 0(t0)
        (0x3c08_a404, 0x8d02_0020, 0xffff_ffff_a404_0020), // lw from SP registers
    ] {
        let mut machine = load(&[setup, word]);
        assert_eq!(run(&mut machine, None, 1).retired, 1);
        let before = machine.state_digest();
        assert_eq!(
            run(&mut machine, None, 1),
            RunReport {
                exit: ExecutionExit::UnsupportedAddress {
                    access: Access::Load,
                    address: VirtualAddress(address),
                },
                retired: 0,
            }
        );
        assert_eq!(machine.state_digest(), before);
    }
}
