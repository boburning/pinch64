// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    Access, CartridgeImage, ExecutionExit, Machine, RunReport, RunRequest, VirtualAddress,
};

const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_b000_1000);

fn fixture(words: &[u32]) -> Machine {
    let mut image = vec![0; 0x1000];
    image[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    image.extend(words.iter().flat_map(|word| word.to_be_bytes()));
    Machine::load_cartridge_test_program(CartridgeImage::from_bytes(image).unwrap(), ENTRY).unwrap()
}

fn run(machine: &mut Machine, budget: usize) -> RunReport {
    machine.run(RunRequest {
        stop_at: None,
        instruction_budget: budget as u64,
        event_at: None,
    })
}

#[test]
fn examined_on_chip_register_windows_consume_only_the_high_store_word() {
    // N64brew Memory Map rev. 5763 and pinned ares RCP::write<Dual>.
    // The first register receives the high word and the adjacent register
    // ignores the low word even if it is writable or would start DMA.
    let words = [
        0x3c08_a460, // t0 = PI
        0x3c09_a470, // t1 = RI
        0x3c0a_a450, // t2 = AI
        0x3c0b_a480, // t3 = SI
        0x3c0c_a430, // t4 = MI
        0x3c0d_1000,
        0x35ad_1800,
        0xad0d_0004, // seed PI_CART_ADDR
        0x240d_0780,
        0x000d_683c,
        0x3c0e_1000,
        0x35ce_2000,
        0x01ae_6825, // value = 0x00000780_10002000
        0xfd0d_0000, // PI_DRAM_ADDR only, preserves PI_CART_ADDR
        0x240d_0042,
        0xad2d_0004, // seed RI_CONFIG
        0x240d_000e,
        0x000d_683c,
        0x35ad_0001, // value = 0x0000000e_00000001
        0xfd2d_0000, // program RI_MODE while preserving RI_CONFIG
        0x240d_0001,
        0xad4d_0008, // enable AI, but do not start a buffer
        0x240d_07ff,
        0xad4d_0010, // DAC rate, keep a mistakenly started buffer observable
        0x240d_0700,
        0x000d_683c,
        0x35ad_0040,
        0xfd4d_0000, // AI_DRAM_ADDR only, not AI_LEN
        0x240d_0700,
        0x000d_683c,
        0x3c0e_1fc0,
        0x35ce_07c0,
        0x01ae_6825,
        0xfd6d_0000, // SI_DRAM_ADDR only, not SI_PIF_ADDR_RD64B
        0x240d_000a,
        0x000d_683c,
        0x35ad_ffff,
        0xfd8d_0000, // MI_MODE only, read-only MI_VERSION is irrelevant
        0x8d10_0000,
        0x8d11_0004,
        0x8d32_0000,
        0x8d33_0004,
        0x8d54_000c,
        0x8d55_0004,
        0x8d76_0000,
        0x8d77_0018,
        0x8d98_0000,
        0x8d99_0004,
    ];
    let mut machine = fixture(&words);
    assert_eq!(
        run(&mut machine, words.len()),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: words.len() as u64
        }
    );
    let cpu = machine.observe_cpu();
    for (reg, value) in [
        (16, 0x780),
        (17, 0x1000_1800),
        (18, 0x0e),
        (19, 0x42),
        (20, 0x0200_0000),
        (21, 0),
        (22, 0x700),
        (23, 0),
        (24, 0x0a),
        (25, 0x0202_0102),
    ] {
        assert_eq!(cpu.register(reg), Some(value), "r{reg}");
    }
}

#[test]
fn doubleword_register_reads_and_stores_to_read_only_ports_stop_before_effects() {
    for (base, word, access, address) in [
        (
            0x3c08_a460,
            0xdd02_0000,
            Access::Load,
            0xffff_ffff_a460_0000,
        ),
        (
            0x3c08_a430,
            0xfd00_0008,
            Access::Store,
            0xffff_ffff_a430_0008,
        ),
        (
            0x3c08_a470,
            0xfd00_0004,
            Access::Store,
            0xffff_ffff_a470_0004,
        ),
    ] {
        let mut machine = fixture(&[base, word]);
        assert_eq!(run(&mut machine, 1).retired, 1);
        let start = machine.state_digest();
        let exit = if address & 7 != 0 {
            ExecutionExit::AddressErrorDelivered {
                address: VirtualAddress(address),
                access,
            }
        } else {
            ExecutionExit::UnsupportedAddress {
                address: VirtualAddress(address),
                access,
            }
        };
        assert_eq!(run(&mut machine, 1), RunReport { exit, retired: 0 });
        if address & 7 == 0 {
            assert_eq!(machine.state_digest(), start);
        }
    }
}
