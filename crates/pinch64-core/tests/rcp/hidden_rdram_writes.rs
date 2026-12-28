// SPDX-License-Identifier: GPL-3.0-or-later

//! RDRAM writes outside the RDP set hidden RDRAM (the ninth bits).
//!
//! Each hidden value covers one halfword: bit 1 is the even byte's ninth bit and
//! bit 0 the odd byte's. Expectations follow ares `n64/rdram/hidden.hpp`
//! (<https://github.com/ares-emulator/ares/blob/master/ares/n64/rdram/hidden.hpp>):
//! halfword, word, doubleword and burst writes set both bits of a halfword to
//! its odd byte's LSB, a byte write to an odd address sets bit 0 to the LSB, and
//! one to an even address clears bit 1. ares writes PI DMA one byte at a time
//! (`n64/pi/dma.cpp`). HailToDodongo's repeater64 "RDRAM 9th Bit" demo relies on
//! the uncached halfword cases and on an odd byte store keeping bit 1, on
//! hardware
//! (<https://github.com/HailToDodongo/repeater64/blob/main/src/demos/HiddenBits.cpp>,
//! `writeHiddenU16`, MIT). The other cases are comparator evidence only.
//!
//! Every writer here also records its RAM pages for an RDP host
//! (`Machine::take_rdram_writes_for_rdp`), which the tests check as well.

use pinch64_core::{
    CartridgeImage, ExecutionExit, HIDDEN_RDRAM_POWER_ON, Machine, RunReport, RunRequest,
    VirtualAddress,
};

const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_b000_1000);
const PAYLOAD: usize = 0x1800;
const T0: u32 = 8;
const T1: u32 = 9;

fn lui(rt: u32, imm: u32) -> u32 {
    0x3c00_0000 | rt << 16 | (imm & 0xffff)
}

fn ori(rt: u32, rs: u32, imm: u32) -> u32 {
    0x3400_0000 | rs << 21 | rt << 16 | (imm & 0xffff)
}

/// `t1 = value` then a store of `opcode` from t1 at `offset(t0)`.
fn store(opcode: u32, offset: u32, value: u32) -> [u32; 3] {
    [
        lui(T1, value >> 16),
        ori(T1, T1, value),
        opcode << 26 | T0 << 21 | T1 << 16 | offset,
    ]
}

const SB: u32 = 0x28;
const SH: u32 = 0x29;
const SW: u32 = 0x2b;
const SD: u32 = 0x3f;

fn machine(words: &[u32], payload: &[u8]) -> Machine {
    let mut image = vec![0; PAYLOAD + payload.len().max(8)];
    image[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    for (bytes, word) in image[0x1000..].as_chunks_mut::<4>().0.iter_mut().zip(words) {
        *bytes = word.to_be_bytes();
    }
    image[PAYLOAD..PAYLOAD + payload.len()].copy_from_slice(payload);
    Machine::load_cartridge_test_program(CartridgeImage::from_bytes(image).unwrap(), ENTRY).unwrap()
}

/// The 4 KiB pages written since the previous call. The first call after
/// creation reports every page as possibly written.
fn written(machine: &mut Machine) -> Option<Vec<std::ops::Range<u32>>> {
    machine.take_rdram_writes_for_rdp()
}

/// A fresh machine, its initial "everything" record already collected.
fn collected(mut machine: Machine) -> Machine {
    assert_eq!(written(&mut machine), None, "new contents");
    assert_eq!(written(&mut machine), Some(vec![]));
    machine
}

const PAGE_0: std::ops::Range<u32> = 0..0x1000;
const PAGE_2: std::ops::Range<u32> = 0x2000..0x3000;

fn run(machine: &mut Machine, budget: usize) {
    assert_eq!(
        machine.run(RunRequest {
            stop_at: None,
            instruction_budget: budget as u64,
            event_at: None,
        }),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: budget as u64,
        }
    );
}

fn hidden<const N: usize>(machine: &Machine, address: u32) -> [u8; N] {
    let mut values = [0; N];
    assert!(machine.read_hidden_rdram_for_rdp(address, &mut values));
    values
}

const P: u8 = HIDDEN_RDRAM_POWER_ON;

#[test]
fn uncached_cpu_stores_set_ninth_bits_by_access_width() {
    let mut words = vec![lui(T0, 0xa000)];
    for part in [
        store(SH, 0x2000, 0x00ff), // LSB 1: both bits set
        store(SH, 0x2002, 0x00fe), // LSB 0: both clear
        // repeater64 writeHiddenU16: set both, then an odd byte store with
        // LSB 0 clears bit 0 and keeps bit 1.
        store(SH, 0x2004, 0x00ff),
        store(SB, 0x2005, 0x02),
        store(SB, 0x2006, 0x01), // even byte: bit 1 clears whatever its LSB
        store(SH, 0x2008, 0),
        store(SB, 0x2009, 0x01), // odd byte LSB 1 over zero: bit 0 alone
        store(SW, 0x200c, 0x0001_0000), // per halfword
    ] {
        words.extend(part);
    }
    // sd t2, 0x2010(t0) with t2 = 0x0001_0000_0001_0000.
    words.extend([
        ori(10, 0, 1),
        0x000a_543c, // dsll32 t2, t2, 16 (t2 = 1 << 48)
        ori(11, 0, 0x0001),
        0x000b_5c38,                                  // dsll t3, t3, 16 (t3 = 0x10000)
        0x0000_0025 | 10 << 21 | 11 << 16 | 10 << 11, // or t2, t2, t3
        SD << 26 | T0 << 21 | 10 << 16 | 0x2010,
    ]);
    let mut machine = collected(machine(&words, &[]));
    assert_eq!(hidden::<8>(&machine, 0x2000), [P; 8]);
    run(&mut machine, words.len());
    assert_eq!(
        hidden::<12>(&machine, 0x2000),
        [
            0b11, 0b00, 0b10, 0b01, // halfwords, then the byte cases
            0b01, P, 0b11, 0b00, // odd byte over zero, untouched, word
            0b11, 0b00, 0b11, 0b00, // doubleword 0x0001_0000_0001_0000
        ]
    );
    assert_eq!(hidden::<2>(&machine, 0x2018), [P; 2], "past the stores");
    assert_eq!(written(&mut machine), Some(vec![PAGE_2]));
}

#[test]
fn a_cached_store_sets_ninth_bits_only_when_its_line_is_written_back() {
    let mut words = vec![
        0x4008_8000, // mfc0 t0, Config
        0x3908_0001, // xori t0, t0, 1 (K0=2 to K0=3: KSEG0 cached)
        0x4088_8000, // mtc0 t0, Config
        lui(T0, 0x8000),
    ];
    words.extend(store(SW, 0x2010, 0x0000_0001));
    let before_writeback = words.len();
    words.push(0xbc00_0000 | T0 << 21 | 0x19 << 16 | 0x2010); // cache Hit Write Back D
    let mut machine = collected(machine(&words, &[]));
    run(&mut machine, before_writeback);
    assert_eq!(hidden::<8>(&machine, 0x2010), [P; 8], "still in the cache");
    assert_eq!(written(&mut machine), Some(vec![]), "still in the cache");
    run(&mut machine, 1);
    assert_eq!(written(&mut machine), Some(vec![PAGE_2]));
    // The whole 16-byte line is written back as one burst.
    assert_eq!(hidden::<8>(&machine, 0x2010), [0, 0b11, 0, 0, 0, 0, 0, 0]);
    assert_eq!(hidden::<1>(&machine, 0x2020), [P]);
}

#[test]
fn sp_dma_to_rdram_sets_ninth_bits_per_halfword() {
    let mut words = vec![lui(T0, 0xa400)];
    words.extend(store(SW, 0, 0x0001_0000));
    words.extend(store(SW, 4, 0x0000_00ff));
    words.extend([
        lui(T0, 0xa404),
        ori(T1, 0, 0),
        0xad09_0000, // sw t1, SP_MEM_ADDR(t0)
        ori(T1, 0, 0x2100),
        0xad09_0004, // sw t1, SP_DRAM_ADDR(t0)
        ori(T1, 0, 7),
        0xad09_000c, // sw t1, SP_WR_LEN(t0): DMEM to RDRAM, 8 bytes
    ]);
    words.extend([0; 64]);
    let mut machine = collected(machine(&words, &[]));
    run(&mut machine, words.len());
    assert_eq!(hidden::<5>(&machine, 0x2100), [0b11, 0, 0, 0b11, P]);
    assert_eq!(written(&mut machine), Some(vec![PAGE_2]));
}

#[test]
fn pi_dma_to_rdram_sets_ninth_bits_one_byte_at_a_time() {
    let payload = [0xff, 0xff, 0x00, 0x00, 0x01, 0x01, 0xfe, 0xfe];
    let mut words = vec![
        lui(T0, 0xa460),
        ori(T1, 0, 0x40),
        0xad09_0014, // PI_BSD_DOM1_LAT
        ori(T1, 0, 0x12),
        0xad09_0018, // PI_BSD_DOM1_PWD
        ori(T1, 0, 7),
        0xad09_001c, // PI_BSD_DOM1_PGS
        ori(T1, 0, 3),
        0xad09_0020, // PI_BSD_DOM1_RLS
        ori(T1, 0, 0x2200),
        0xad09_0000, // PI_DRAM_ADDR
        lui(T1, 0x1000),
        ori(T1, T1, PAYLOAD as u32),
        0xad09_0004, // PI_CART_ADDR
        ori(T1, 0, payload.len() as u32 - 1),
        0xad09_000c, // PI_WR_LEN: cartridge to RDRAM
    ];
    words.extend([0; 400]);
    let mut machine = collected(machine(&words, &payload));
    run(&mut machine, words.len());
    assert_eq!(
        machine.observe_bytes(pinch64_core::PhysicalAddress(0x2200), 8),
        Some(payload.as_slice()),
        "the DMA finished"
    );
    // Even bytes clear bit 1; odd bytes set bit 0 to their LSB.
    assert_eq!(hidden::<5>(&machine, 0x2200), [0b01, 0, 0b01, 0, P]);
    assert_eq!(written(&mut machine), Some(vec![PAGE_2]));
}

#[test]
fn an_instruction_cache_write_back_sets_ninth_bits_for_its_line() {
    let mut words = vec![
        0x4008_8000, // mfc0 t0, Config
        0x3908_0001, // xori t0, t0, 1 (K0=2 to K0=3: KSEG0 cached)
        0x4088_8000, // mtc0 t0, Config
        lui(T0, 0xa000),
    ];
    words.extend(store(SH, 0x2040, 0x0001));
    words.extend(store(SB, 0x2040, 0)); // even byte: bit 1 clears, data keeps LSB 1
    words.extend([
        lui(T0, 0x8000),
        0xbc00_0000 | T0 << 21 | 0x14 << 16 | 0x2040, // cache Fill I
    ]);
    let before_writeback = words.len();
    words.push(0xbc00_0000 | T0 << 21 | 0x18 << 16 | 0x2040); // cache Hit Write Back I
    let mut machine = collected(machine(&words, &[]));
    run(&mut machine, before_writeback);
    assert_eq!(hidden::<2>(&machine, 0x2040), [0b01, P]);
    run(&mut machine, 1);
    // The 32-byte line is written back as one burst.
    let mut expected = [0; 16];
    expected[0] = 0b11;
    assert_eq!(hidden::<16>(&machine, 0x2040), expected);
    assert_eq!(hidden::<1>(&machine, 0x2060), [P]);
    assert_eq!(written(&mut machine), Some(vec![PAGE_2]));
}

#[test]
fn an_mi_repeat_write_sets_ninth_bits_over_its_whole_range() {
    let words = [
        lui(T0, 0xa430),     // MI
        lui(T1, 0xa000),     // RAM
        ori(12, 0, 0x010a),  // Repeat, 11 bytes
        0xad0c_0000,         // sw t4, MI_MODE(t0)
        lui(11, 0x89ab),     // t3 = 0x89ab_cdef
        ori(11, 11, 0xcdef), //
        0xad2b_0100,         // sw t3, $100(t1)
    ];
    let mut machine = collected(machine(&words, &[]));
    run(&mut machine, words.len());
    assert_eq!(
        machine.observe_bytes(pinch64_core::PhysicalAddress(0x100), 11),
        Some(
            [
                0x89, 0xab, 0xcd, 0xef, 0x89, 0xab, 0xcd, 0xef, 0x89, 0xab, 0xcd
            ]
            .as_slice()
        )
    );
    // Odd bytes 0xab and 0xef have LSB 1. The last byte, 0xcd at $10a, is an
    // even byte alone, which clears bit 1 of the power-on value.
    assert_eq!(
        hidden::<7>(&machine, 0x100),
        [0b11, 0b11, 0b11, 0b11, 0b11, 0b01, P]
    );
    assert_eq!(written(&mut machine), Some(vec![PAGE_0]));
}

#[test]
fn si_dma_to_rdram_sets_ninth_bits_per_halfword() {
    // WR64B a joybus frame to PIF RAM, then RD64B it back to $280.
    let words = [
        lui(T0, 0xa480),     // SI
        ori(T1, 0, 0x200),   // request frame
        0xad09_0000,         // sw t1, SI_DRAM_ADDR
        lui(10, 0x1fc0),     // t2 = PIF RAM $1fc0_07c0
        ori(10, 10, 0x07c0), //
        0xad0a_0010,         // sw t2, SI_PIF_ADDR_WR64B
        0,                   //
        0xad00_0018,         // acknowledge the completed WR64B
        ori(T1, 0, 0x280),   // response
        0xad09_0000,         // sw t1, SI_DRAM_ADDR
        0xad0a_0004,         // sw t2, SI_PIF_ADDR_RD64B
        0,                   // let the reply commit
        0xad00_0018,         // acknowledge the completed RD64B
    ];
    let mut machine = collected(machine(&words, &[]));
    // Controller 1 identify (send 1, receive 3), end marker, then a frame
    // whose control byte asks the PIF to run it.
    let mut frame = [0u8; 64];
    frame[..6].copy_from_slice(&[0x01, 0x03, 0x00, 0xff, 0xff, 0xff]);
    frame[6] = 0xfe;
    frame[63] = 1;
    for (offset, byte) in frame.into_iter().enumerate() {
        machine
            .record_test_write(pinch64_core::PhysicalAddress(0x200 + offset as u32), byte)
            .unwrap();
    }
    // Replayed test writes change RAM, so they are recorded too.
    assert_eq!(written(&mut machine), Some(vec![PAGE_0]));
    assert_eq!(written(&mut machine), Some(vec![]));
    run(&mut machine, words.len());
    assert_eq!(written(&mut machine), Some(vec![PAGE_0]));
    let data = machine
        .observe_bytes(pinch64_core::PhysicalAddress(0x280), 64)
        .unwrap()
        .to_vec();
    assert_ne!(data, frame, "the PIF answered");
    let expected: Vec<u8> = data.chunks(2).map(|half| (half[1] & 1) * 0b11).collect();
    assert!(expected.contains(&0) && expected.contains(&0b11));
    assert_eq!(hidden::<32>(&machine, 0x280).to_vec(), expected);
    assert_eq!(hidden::<1>(&machine, 0x2c0), [P]);
    // The request frame was host input: its ninth bits stay at power-on.
    assert_eq!(hidden::<32>(&machine, 0x200), [P; 32]);
}

#[test]
fn partial_word_stores_apply_their_byte_mask() {
    const SWL: u32 = 0x2a;
    const SWR: u32 = 0x2e;
    let mut words = vec![lui(T0, 0xa000)];
    for part in [
        store(SW, 0x2100, 0),           // ninth bits [0, 0]
        store(SW, 0x2104, 0x0001_0001), // ninth bits [11, 11]
        // SWL at offset 1 writes bytes $2101..$2103 = 11 22 32.
        store(SWL, 0x2101, 0x1122_3244),
        // SWR at offset 2 writes bytes $2104..$2106 = 22 32 44.
        store(SWR, 0x2106, 0x1122_3244),
    ] {
        words.extend(part);
    }
    let mut machine = machine(&words, &[]);
    run(&mut machine, words.len());
    assert_eq!(
        machine.observe_bytes(pinch64_core::PhysicalAddress(0x2100), 8),
        Some([0, 0x11, 0x22, 0x32, 0x22, 0x32, 0x44, 0x01].as_slice())
    );
    // $2100: odd byte alone (LSB 1). $2102 and $2104: whole halfwords with
    // odd LSB 0. $2106: even byte alone clears bit 1 and keeps bit 0.
    assert_eq!(hidden::<4>(&machine, 0x2100), [0b01, 0, 0, 0b01]);
}

#[test]
fn mi_repeat_ninth_bits_follow_the_store_lane_and_the_row_wrap() {
    // The repeated bus word is t3 = 0x0001_0200: the odd byte of each
    // halfword at word offset 0 has LSB 1, the one at offset 2 has LSB 0.
    let repeat = |count: u32, store_word: u32| {
        [
            lui(T0, 0xa430), // MI
            lui(T1, 0xa000), // RAM
            lui(11, 0x0001), // t3 = 0x0001_0200
            ori(11, 11, 0x0200),
            ori(12, 0, 0x100 | (count - 1)),
            0xad0c_0000, // sw t4, MI_MODE(t0)
            store_word,
        ]
    };

    // SB at lane 3 of $100 with 11 bytes counted from $100: bytes $103..$10a.
    let words = repeat(11, SB << 26 | T1 << 21 | 11 << 16 | 0x103);
    let mut m = machine(&words, &[]);
    run(&mut m, words.len());
    assert_eq!(
        m.observe_bytes(pinch64_core::PhysicalAddress(0x100), 12),
        Some([0, 0, 0, 0, 0, 1, 2, 0, 0, 1, 2, 0].as_slice()),
        "each byte from its lane of the bus word"
    );
    // $102: odd byte alone, LSB 0 (bit 1 keeps power-on). $104 and $108:
    // whole halfwords with odd LSB 1. $106: odd LSB 0. $10a: even byte alone
    // clears bit 1 and keeps bit 0.
    assert_eq!(hidden::<7>(&m, 0x100), [P, 0b10, 0b11, 0, 0b11, 0b01, P]);

    // SW at $7f8 with 128 bytes: $7f8..$7ff, then $0..$77 at the row start.
    let words = repeat(128, SW << 26 | T1 << 21 | 11 << 16 | 0x7f8);
    let mut m = machine(&words, &[]);
    run(&mut m, words.len());
    assert_eq!(hidden::<4>(&m, 0x7f8), [0b11, 0, 0b11, 0]);
    assert_eq!(hidden::<1>(&m, 0x800), [P], "next row untouched");
    let pairs: [u8; 60] = std::array::from_fn(|index| if index % 2 == 0 { 0b11 } else { 0 });
    assert_eq!(hidden::<60>(&m, 0), pairs);
    assert_eq!(hidden::<1>(&m, 120), [P]);
}

#[test]
fn pi_dma_from_rdram_leaves_ninth_bits_unchanged() {
    // RDRAM to the SRAM window: hidden RDRAM is only written, never read.
    let mut words = vec![lui(T0, 0xa000)];
    words.extend(store(SW, 0x2200, 0x0101_0101)); // odd LSB 1: both bits stay set
    words.extend(store(SH, 0x2204, 0x0100)); // odd LSB 0: clears both
    words.extend([
        lui(T0, 0xa460),
        ori(T1, 0, 0x2200),
        0xad09_0000, // PI_DRAM_ADDR
        lui(T1, 0x0800),
        0xad09_0004, // PI_CART_ADDR: SRAM window
        ori(T1, 0, 7),
        0xad09_0008, // PI_RD_LEN: RDRAM to cartridge
    ]);
    let started = words.len();
    words.push(0x8d0a_0010); // lw t2, PI_STATUS(t0)
    words.extend([0; 400]);
    words.push(0x8d0b_0010); // lw t3, PI_STATUS(t0)
    let mut machine = collected(machine(&words, &[]));
    run(&mut machine, started);
    assert_eq!(hidden::<4>(&machine, 0x2200), [0b11, 0b11, 0, P]);
    assert_eq!(written(&mut machine), Some(vec![PAGE_2]));
    run(&mut machine, words.len() - started);
    let status = |register| machine.observe_cpu().register(register).unwrap() as u32 & 1;
    assert_eq!([status(10), status(11)], [1, 0], "the DMA ran and finished");
    assert_eq!(hidden::<4>(&machine, 0x2200), [0b11, 0b11, 0, P]);
    assert_eq!(written(&mut machine), Some(vec![]));
}

#[test]
fn a_restore_counts_as_writing_every_page() {
    let words = [lui(T0, 0xa000), 0xad00_2000]; // sw zero, $2000(t0)
    let mut machine = collected(machine(&words, &[]));
    let snapshot = machine.snapshot();
    run(&mut machine, words.len());
    assert_eq!(written(&mut machine), Some(vec![PAGE_2]));
    machine.restore(&snapshot);
    assert_eq!(written(&mut machine), None);
    assert_eq!(written(&mut machine), Some(vec![]));
}

#[test]
fn installing_the_expansion_pak_counts_as_writing_every_page() {
    let mut machine = collected(machine(&[], &[]));
    machine.install_expansion_pak().unwrap();
    assert_eq!(written(&mut machine), None);
    assert_eq!(written(&mut machine), Some(vec![]));
}
