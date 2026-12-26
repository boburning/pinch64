// SPDX-License-Identifier: GPL-3.0-or-later

//! The wider view scales what a guest passes to a routine once per call.

use pinch64_core::{Machine, PhysicalAddress, RunRequest};
use pinch64_hybrid::{Hybrid, Options, wide};

mod image;
use image::{LOAD, image};

/// Calls a routine from one place with 1 and 4/3 in turn. S7 keeps which bits
/// of the last ratio changed on the way. S1 counts the calls, and S6 those
/// that changed nothing. A system call
/// returns to itself once before the handler lets it pass.
fn guest(first: u32) -> Vec<u32> {
    let handler = [
        0x401a_7000, // mfc0 k0, EPC
        0x035b_d021, // addu k0, k0, k1
        0x3b7b_0004, // xori k1, k1, 4
        0x409a_7000, // mtc0 k0, EPC
        0,
        0,
        0x4200_0018, // eret
        0,
    ];
    let mut words = vec![
        0x4080_6000, // mtc0 zero, Status
        0x3c08_8000, // lui t0, 0x8000
    ];
    for (index, word) in handler.iter().enumerate() {
        words.push(0x3c09_0000 | word >> 16); // lui t1, high
        words.push(0x3529_0000 | word & 0xffff); // ori t1, t1, low
        words.push(0xad09_0180 + 4 * index as u32); // sw t1, 0x180+n(t0)
    }
    words.extend([
        0x0000_d821, // addu k1, zero, zero
        0x2411_0000, // addiu s1, zero, 0
        0x2416_0000, // addiu s6, zero, 0
        0x3c13_3f80, // lui s3, high of 1.0
        0x3c14_3faa, // lui s4, high of 4/3
        0x3694_aaab, // ori s4, s4, low
    ]);
    let function = LOAD + 4 * (words.len() as u32 + 11);
    words.extend([
        0x0260_3825,                                 // pass: or a3, s3, zero
        0x0c00_0000 | (function >> 2) & 0x03ff_ffff, // jal function
        0,
        0x0053_b826, // xor s7, v0, s3
        0x2ee1_0001, // sltiu at, s7, 1
        0x02c1_b021, // addu s6, s6, at
        0x0260_a825, // or s5, s3, zero
        0x0280_9825, // or s3, s4, zero
        0x02a0_a025, // or s4, s5, zero
        0x1000_fff6, // b pass
        0x2631_0001, // addiu s1, s1, 1
        first,       // function
        0x00e0_1025, // or v0, a3, zero
        0x03e0_0008, // jr ra
        0,
    ]);
    words
}

/// Run on, then give the calls, the unchanged ones and the last change.
fn run(machine: &mut Machine, instructions: u64) -> [u64; 3] {
    machine.run(RunRequest {
        stop_at: None,
        instruction_budget: instructions,
        event_at: None,
    });
    [17, 22, 23].map(|index| machine.observe_cpu().register(index).unwrap())
}

#[test]
fn a_ratio_is_scaled_once_in_every_call() {
    let path = std::env::temp_dir().join(format!("pinch64-wide-{}", std::process::id()));
    std::fs::write(&path, "7 0/0 00e01025/ffffffff 03e00008/ffffffff\n").unwrap();
    // SAFETY: this is the only test of its process and it has one thread yet.
    unsafe { std::env::set_var("PINCH64_WIDE", &path) };
    let starts = [
        ("an ordinary first instruction", 0x0000_1021),
        ("one for the reference step", 0x4200_0008), // tlbp
        ("one that returns to itself", 0x0000_000c), // syscall
    ];
    for (field, (what, first)) in starts.into_iter().enumerate() {
        let options = Options::default();
        let contract = options.contract;
        let mut machine = Machine::start_cartridge_ipl3(image(&guest(first))).unwrap();
        machine.set_flat_engine(Box::new(Hybrid::new(options)), contract);
        // Every call so far, but perhaps the one under way, changed nothing.
        let ready = |[calls, same, change]: [u64; 3]| {
            (10..1_000_000).contains(&calls) && calls - same <= 1 && change == 0
        };
        assert!(
            (0..40_000).any(|_| ready(run(&mut machine, 200))),
            "{what}: calls"
        );
        wide::look(2 * field as u64, || {
            let bytes = machine.observe_bytes(PhysicalAddress(0), 4 << 20)?;
            Some(bytes.to_vec())
        });
        let [start, same, _] = run(&mut machine, 200);
        let expected = [1.0_f32, 4.0 / 3.0]
            .map(|ratio| u64::from(ratio.to_bits() ^ (ratio * (4.0 / 3.0)).to_bits()));
        let mut calls = start;
        while calls < start + 1000 {
            let [now, still_same, change] = run(&mut machine, 201);
            assert!(now < start + 5000, "{what}: {now} calls");
            assert_eq!(still_same, same, "{what}: a call was not scaled");
            assert!(expected.contains(&change), "{what}: {change:#x}");
            calls = now;
        }
    }
    std::fs::remove_file(&path).unwrap();
}
