// SPDX-License-Identifier: GPL-3.0-or-later

//! Compare live words with the ordinary interpreter through the public SP
//! interface. Only the reference runs the register readback instructions.

use super::{Burst, imem, machine};
use pinch64_core::{
    CartridgeImage, ExecutionExit, Machine, PhysicalAddress, RspExit, RspRunReport, RunReport,
    RunRequest, VirtualAddress,
};

fn run_cpu(m: &mut Machine, instructions: usize) {
    let retired = instructions as u64;
    assert_eq!(
        m.run(RunRequest {
            stop_at: None,
            instruction_budget: retired,
            event_at: None,
        }),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired
        }
    );
}

// Save GPRs and vectors before reusing r1 and v0. Read back all accumulator
// slices before asking VRCPH for the previous divider output.
fn report() -> Vec<u32> {
    let mut words = Vec::new();
    for i in 0..32 {
        words.push(0xac00_0000 | i << 16 | (4 * i)); // SW
        words.push(0xe800_2000 | i << 16 | (8 + i)); // SQV at 128 + 16 * i
    }
    for i in 0..3 {
        words.push(0x4b00_001d | i << 21); // VSAW, e8..10
        words.push(0xe800_2000 | (40 + i));
        words.push(0x4841_0000 | i << 11); // CFC2
        words.push(0xac01_02b0 | (4 * i));
    }
    words.extend([0x4a00_0032, 0x4801_0000, 0xac01_02bc]); // VRCPH, MFC2, SW
    words
}

fn reference(memory: &[u8], words: usize, report_words: usize) -> Machine {
    let mut cpu = vec![
        0x3c08_a400, // t0 = SP memory
        0x3c09_a404, // t1 = SP registers
        0x3c0a_a408, // t2 = SP PC
        0x3c0b_a000, // t3 = uncached RDRAM
    ];
    for (i, &group) in memory.as_chunks::<4>().0.iter().enumerate() {
        let value = u32::from_be_bytes(group);
        cpu.extend([
            0x3c0c_0000 | (value >> 16),
            0x358c_0000 | (value & 0xffff),
            0xad0c_0000 | (4 * i as u32),
        ]);
    }
    cpu.extend([0x240c_0001, 0xad2c_0010]); // CLR_HALT
    let setup = cpu.len();
    cpu.push(0x8d4d_0000); // sample PC in t5
    for (offset, size) in [(0, 4096), (4096, 704)] {
        for i in (0..size).step_by(4) {
            cpu.extend([0x8d0c_0000 | i, 0xad6c_0000 | (offset + i)]);
        }
    }
    let mut image = vec![0; 0x1000];
    image[..4].copy_from_slice(&CartridgeImage::Z64_SIGNATURE);
    image.extend(cpu.iter().flat_map(|word| word.to_be_bytes()));
    let mut m = Machine::load_cartridge_test_program(
        CartridgeImage::from_bytes(image).unwrap(),
        VirtualAddress(0xffff_ffff_b000_1000),
    )
    .unwrap();
    run_cpu(&mut m, setup);
    for (count, copies) in [(words, 1 + 4096 / 2), (report_words, 704 / 2)] {
        let retired = count as u64;
        assert_eq!(
            m.run_rsp(retired),
            Some(RspRunReport {
                exit: RspExit::BudgetExhausted,
                retired
            })
        );
        run_cpu(&mut m, copies);
    }
    m
}

fn compare(b: &Burst<'_>, m: &Machine, label: u32) {
    let mut bytes = b.memory[..4096].to_vec();
    bytes.extend(b.registers.iter().flat_map(|word| word.to_be_bytes()));
    for lanes in b.vectors.iter().chain(b.accumulator.iter()) {
        bytes.extend(lanes.iter().flat_map(|lane| lane.to_be_bytes()));
    }
    // CFC2 and MFC2 sign-extend the reported halfwords.
    for x in [b.vco, b.vcc, b.vce.into(), b.output_high] {
        bytes.extend(i32::from(x as i16).to_be_bytes());
    }
    assert_eq!(m.observe_cpu().register(13), Some(u64::from(b.pc)));
    assert_eq!(b.slot, None);
    assert_eq!(bytes.len(), 4096 + 704);
    let actual = m.observe_bytes(PhysicalAddress(0), bytes.len()).unwrap();
    for (i, (got, expected)) in bytes
        .as_chunks::<4>()
        .0
        .iter()
        .zip(actual.as_chunks::<4>().0)
        .enumerate()
    {
        assert_eq!(
            got,
            expected,
            "case {label:#x}, DMEM/report byte {:#x}",
            i * 4
        );
    }
}

// Load reachable state through the same words in both interpreters. Include
// edge values alongside a deterministic spread of lane bits and addresses.
fn check(label: u32, tail: &[u32], skipped: usize, prepared: bool) {
    let mut words = Vec::new();
    for i in 0..32 {
        words.push(0xc800_2000 | i << 16 | i); // LQV
        words.push(0x8c00_0000 | i << 16 | (4 * i)); // LW
    }
    for i in 0..3 {
        words.push(0x48c0_0000 | (i + 1) << 16 | i << 11); // CTC2
    }
    words.extend_from_slice(tail);
    let count = words.len() - skipped;
    let output = report();
    machine(|b| {
        let mut seed = label ^ 0x5170_a85b;
        for (i, lane) in b.memory[..4096]
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .enumerate()
        {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let edge = [0, 1, 0x7fff, 0x8000, 0xffff, 0xfffe, 0x4000, 0x8001];
            let x = if i % 3 == 0 {
                edge[seed as usize & 7]
            } else {
                seed as u16
            };
            lane.copy_from_slice(&x.to_be_bytes());
        }
        imem(b, 0, &words);
        imem(b, words.len() * 4, &output);
        let end = 4096 + (words.len() + output.len()) * 4;
        let m = reference(&b.memory[..end], count, output.len());
        if prepared {
            // The ordinary machine ran the report. The region must stop
            // exactly there, even with enough budget for another word.
            for word in b.memory[4096 + words.len() * 4..].as_chunks_mut::<4>().0 {
                word.copy_from_slice(&0x0000_000du32.to_be_bytes());
            }
            super::regions::each_budget(b, count as u32, label);
            compare(b, &m, label);
            return;
        }
        let pending = machine(|whole| {
            whole.memory.copy_from_slice(b.memory);
            assert_eq!(whole.run(count as u32), Ok(count as u32), "case {label:#x}");
            compare(whole, &m, label);
            whole.pending_high
        });
        // Split across each operation in the tail, including live latches.
        let prefix = (words.len() - tail.len()) as u32;
        assert_eq!(b.run(prefix), Ok(prefix));
        for _ in prefix..count as u32 {
            assert_eq!(b.run(1), Ok(1), "case {label:#x} at PC {:#x}", b.pc);
        }
        assert_eq!(b.pc as usize, words.len() * 4);
        assert_eq!(b.pending_high, pending);
        compare(b, &m, label);
    });
}

#[test]
fn live_words_match_the_reference() {
    cases(|label, tail, skipped| check(label, tail, skipped, false));
}

#[test]
fn prepared_words_match_each_budget_and_the_reference() {
    cases(|label, tail, skipped| check(label, tail, skipped, true));
}

fn cases(check: impl Fn(u32, &[u32], usize)) {
    // Distinct destinations expose every element selection, including
    // aliased inputs, accumulator carry chains and flags crossing calls.
    for function in 0..64 {
        let mut words = Vec::new();
        for e in 0..16 {
            let vs = (function + e * 5) & 31;
            let vt = (function * 3 + 7 * e) & 31;
            words.push(0x4a00_0000 | e << 21 | vt << 16 | vs << 11 | e << 6 | function);
        }
        check(function, &words, 0);
    }
    for opcode in [0x32, 0x3a] {
        for kind in 0..12 {
            let mut words = Vec::new();
            for e in 0..16 {
                words
                    .push(opcode << 26 | (e + 1) << 21 | e << 16 | kind << 11 | e << 7 | (127 - e));
            }
            check(opcode * 32 + kind, &words, 0);
        }
    }
    // Taken then untaken, both with a live slot. The skipped word stores.
    check(
        0x1000,
        &[
            0x1000_0002,
            0x2421_0001,
            0xac01_0000,
            0x1400_0002,
            0x2422_ffff,
        ],
        1,
    );
    // Consume the pending high half through the opposite divider operation.
    check(
        0x1001,
        &[0x4a41_00b2, 0x4ac3_08b5, 0x4a24_10b6, 0x4a05_18b1],
        0,
    );
    // Scalar shifting, wraparound, signed and unsigned compares, odd stores.
    check(
        0x1002,
        &[
            0x3c01_8000,
            0x2422_ffff,
            0x0022_1823,
            0x0022_202a,
            0x0022_282b,
            0x0041_3007,
            0x3827_ffff,
            0xa006_ffff,
            0xa407_fffd,
            0x8008_ffff,
            0x9009_ffff,
            0x840a_fffd,
            0x940b_fffd,
            0x8c0c_fffd,
            0x9c0d_fffd,
        ],
        0,
    );
}
