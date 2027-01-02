// SPDX-License-Identifier: GPL-3.0-or-later

//! RSP words that wait for DPC_CURRENT or DPC_STATUS, with steady idle laps
//! passed, against the same words run one at a time.

use super::{DpcPort, Rsp, SpLocalMemory, status_read};
use crate::GuestTime;
use crate::PhysicalAddress;
use crate::dp::{CurrentView, DmaSpan, Dpc};
use sha2::{Digest, Sha256};

const READ: u32 = 0x4008_5000; // mfc0 t0, DPC_CURRENT
const BACK_2: u32 = 0x1109_fffe; // beq t0, t1, two words back
const BACK_3: u32 = 0x1109_fffd; // beq t0, t1, three words back
const BACK_2_SWAPPED: u32 = 0x1128_fffe; // beq t1, t0, two words back
const RELOAD: u32 = 0x8c09_0040; // lw t1, 0x40(zero)
const KEEP: u32 = 0x0100_4825; // or t1, t0, zero
const STORE: u32 = 0xac08_0040; // sw t0, 0x40(zero)
const COUNT: u32 = 0x254a_0001; // addiu t2, t2, 1
const RECORD: u32 = 0xac0a_0044; // sw t2, 0x44(zero)
const AGAIN: u32 = 0x0800_0000; // j 0
const NOP: u32 = 0;
const DIFFERENCE: u32 = 0x0109_5823; // subu t3, t0, t1
const BACK_3_IF_NONE: u32 = 0x1160_fffd; // beq t3, zero, three words back
const OVERWRITE: u32 = 0x0109_4023; // subu t0, t0, t1
const BACK_3_IF_ZERO: u32 = 0x1100_fffd; // beq t0, zero, three words back
const UNCOUNT: u32 = 0x254a_ffff; // addiu t2, t2, -1
const BACK_4: u32 = 0x1109_fffc; // beq t0, t1, four words back
const STORE_COMPARED: u32 = 0xac09_0048; // sw t1, 0x48(zero)
const VECTOR: u32 = 0x4a00_002c; // vxor v0, v0, v0
const SP_STATUS: u32 = 0x400b_2000; // mfc0 t3, SP_STATUS
const READ_NOWHERE: u32 = 0x4000_5000; // mfc0 zero, DPC_CURRENT
const COUNT_IN_RA: u32 = 0x27ff_0001; // addiu ra, ra, 1
const STORE_BYTE: u32 = 0xa009_0048; // sb t1, 0x48(zero)
const STORE_HALF: u32 = 0xa409_0048; // sh t1, 0x48(zero)
const STORE_VECTOR: u32 = 0xe800_380a; // sdv v0[0], 0x50(zero)
const LOAD_VECTOR: u32 = 0xc800_380a; // ldv v0[0], 0x50(zero)
const TO_VECTOR: u32 = 0x488a_0800; // mtc2 t2, v1[0]
const TO_FLAGS: u32 = 0x48c0_0000; // ctc2 zero, VCO
const TO_SP_STATUS: u32 = 0x4080_2000; // mtc0 zero, SP_STATUS

/// An RSP at the first of `words`, with `t1` holding `compared`.
fn start(words: &[u32], compared: u32) -> Rsp {
    let mut rsp = Rsp::default();
    for (index, word) in words.iter().enumerate() {
        let address = PhysicalAddress(0x0400_1000 + 4 * index as u32);
        assert!(rsp.write_local_word(address, *word));
    }
    assert!(rsp.write_reg(Rsp::SP_STATUS, 1));
    rsp.registers[9] = compared;
    rsp
}

fn digest(rsp: &Rsp) -> [u8; 32] {
    let mut hash = Sha256::new();
    rsp.hash_state(&mut hash);
    hash.finalize().into()
}

/// A DPC that nothing writes, as the RSP reads it at `tick`.
struct Reads<'a> {
    dpc: &'a Dpc,
    tick: u64,
}

impl DpcPort for Reads<'_> {
    fn read(&mut self, register: u32) -> Option<u32> {
        self.dpc.read(register, GuestTime::from_ticks(self.tick))
    }

    fn write(&mut self, _: u32, _: u32, _: &SpLocalMemory, _: [Option<DmaSpan>; 2]) -> bool {
        unreachable!("no program here writes the DPC")
    }

    fn refuse_dma(&mut self, _: DmaSpan) -> bool {
        unreachable!("no program here starts a DMA")
    }

    fn dma_started(&mut self, _: u32) {
        unreachable!("no program here starts a DMA")
    }

    fn output_pending(&self) -> bool {
        false
    }
}

/// Run words that each take `cost` half ticks from `time` to `target`, as the
/// fast engine does, but look for a lap after every such read. Returns
/// the time reached and the part of it that `pass` let go by.
fn run(rsp: &mut Rsp, dpc: &Dpc, mut time: u64, target: u64, cost: u64, pass: bool) -> (u64, u64) {
    let mut passed = 0;
    while !rsp.halted && target.saturating_sub(time) >= cost {
        let read = rsp.next_poll();
        let tick = time / 2;
        rsp.step_untimed(&mut Reads { dpc, tick })
            .expect("a word that this step runs");
        let read_at = time;
        time += cost;
        if pass && let Some(read) = read {
            let span = rsp.idle_poll_laps(read, read_at, target, cost, |now| {
                if status_read(read.1) {
                    return dpc.status_steady_through(now);
                }
                let mut view = CurrentView::default();
                dpc.current_view(&mut view, u64::MAX);
                view.known().then(|| view.steady_through(now))
            });
            time += span;
            passed += span;
        }
    }
    (time, passed)
}

/// CURRENT holds 0x100, steps through ten doublewords from tick 200, jumps
/// to a new transfer at 1000, steps again from 1500, begins a transfer at
/// the address it already shows at 2000 and steps again from 4000.
fn current() -> Dpc {
    Dpc::with_intakes(
        0x100,
        &[
            (200, 0x100, 10),
            (1_000, 0x1000, 0),
            (1_500, 0x1000, 30),
            (2_000, 0x10f0, 0),
            (4_000, 0x10f0, 3),
        ],
    )
}

/// Run both ways in windows of `window` half ticks to tick 5,000 and compare
/// at the end of each. Returns the half ticks passed.
fn compare(name: &str, words: &[u32], cost: u64, window: u64) -> u64 {
    let current = current();
    let mut each = start(words, 0);
    let mut passing = each.clone();
    let (mut time, mut passed) = (0, 0);
    let mut target = 0;
    while target < 10_000 {
        target += window;
        let (reached, none) = run(&mut each, &current, time, target, cost, false);
        let (also, span) = run(&mut passing, &current, time, target, cost, true);
        let context = format!("{name}, {cost} half ticks a word, to {target}");
        assert_eq!(none, 0, "{context}");
        assert_eq!(also, reached, "{context}");
        assert!(digest(&passing) == digest(&each), "{context}");
        time = reached;
        passed += span;
    }
    passed
}

#[test]
fn passed_laps_leave_what_running_them_leaves() {
    // Each program and whether its wait has laps to pass.
    let long = |words: u32| {
        // The read, then NOPs up to a branch back and its slot.
        let mut lap = vec![READ];
        lap.resize(words as usize - 2, NOP);
        lap.extend([0x1109_0000 | (0x1_0000 - (words - 1)), NOP]);
        lap.extend([KEEP, COUNT, RECORD, AGAIN, NOP]);
        lap
    };
    let (sixteen, seventeen) = (long(16), long(17));
    // The read is the last word of IMEM and its lap goes on at the first.
    let mut wrapped = vec![BACK_2, NOP, KEEP, COUNT, RECORD, 0x0800_03ff, NOP];
    wrapped.resize(1023, NOP);
    wrapped.push(READ);
    // A lap that looks idle but for one word that sets more than a scalar
    // register, or a scalar register that the others never use.
    let with = |word| [READ, word, BACK_3, NOP, KEEP, COUNT, RECORD, AGAIN, NOP];
    let others = [
        ("a lap that counts in ra", with(COUNT_IN_RA)),
        ("a lap that stores a byte", with(STORE_BYTE)),
        ("a lap that stores a halfword", with(STORE_HALF)),
        ("a lap that stores from a vector", with(STORE_VECTOR)),
        ("a lap that loads a vector", with(LOAD_VECTOR)),
        ("a lap that moves to a vector", with(TO_VECTOR)),
        ("a lap that moves to the vector flags", with(TO_FLAGS)),
        ("a lap that takes the semaphore", with(0x400b_3800)),
        ("a lap that writes SP_STATUS", with(TO_SP_STATUS)),
    ];
    let mut programs: Vec<(&str, &[u32], bool)> = vec![
        (
            "read and compare",
            &[READ, BACK_2, NOP, KEEP, COUNT, RECORD, AGAIN, NOP],
            true,
        ),
        (
            "compare in the other order",
            &[READ, BACK_2_SWAPPED, NOP, KEEP, COUNT, RECORD, AGAIN, NOP],
            true,
        ),
        (
            "reload the compared value",
            &[READ, RELOAD, BACK_3, NOP, STORE, COUNT, AGAIN, NOP],
            true,
        ),
        (
            // The shape in shipped microcode: the wait is entered through
            // the slot of a branch that falls through.
            "read in the slot of a branch not taken",
            &[
                0x1400_0001, // bne zero, zero, anywhere
                READ,
                RELOAD,
                BACK_3,
                NOP,
                STORE,
                COUNT,
                AGAIN,
                NOP,
            ],
            true,
        ),
        (
            // The words after the read look like a wait, but the branch
            // before it leaves them every time.
            "read in the slot of a taken branch",
            &[
                0x1000_0005, // beq zero, zero, to COUNT
                READ,
                BACK_2,
                NOP,
                NOP,
                NOP,
                COUNT,
                KEEP,
                AGAIN,
                NOP,
            ],
            false,
        ),
        (
            "a lap that counts",
            &[READ, BACK_2, COUNT, KEEP, AGAIN, NOP],
            false,
        ),
        (
            // The registers are equal after the read, but the reload brings
            // back a zero that ends the wait.
            "a reload that changes the compared value",
            &[READ, RELOAD, BACK_3, NOP, KEEP, COUNT, AGAIN, NOP],
            false,
        ),
        (
            // The first lap of each wait sets t3, so it is not idle. Every
            // lap after it is.
            "subtract and compare with zero",
            &[
                READ,
                DIFFERENCE,
                BACK_3_IF_NONE,
                NOP,
                KEEP,
                COUNT,
                RECORD,
                AGAIN,
                NOP,
            ],
            true,
        ),
        (
            // The lap changes the register that the read sets again.
            "overwrite what was read",
            &[
                READ,
                OVERWRITE,
                BACK_3_IF_ZERO,
                NOP,
                0x4009_5000, // mfc0 t1, DPC_CURRENT
                COUNT,
                RECORD,
                AGAIN,
                NOP,
            ],
            true,
        ),
        (
            "change a register and change it back",
            &[
                READ, COUNT, UNCOUNT, BACK_4, NOP, KEEP, COUNT, RECORD, AGAIN, NOP,
            ],
            true,
        ),
        (
            "a lap with a jump in it",
            &[
                READ,
                0x0800_0004, // j to the branch
                NOP,
                COUNT,
                0x1109_fffb, // beq t0, t1, to the read
                NOP,
                KEEP,
                COUNT,
                RECORD,
                AGAIN,
                NOP,
            ],
            true,
        ),
        (
            // Nothing uses what is read, so the wait never ends.
            "read into register zero",
            &[READ_NOWHERE, 0x1000_fffe, NOP],
            true,
        ),
        ("the longest lap that is tried", &sixteen, true),
        ("a lap one word longer", &seventeen, false),
        (
            // The store writes what is there already. That is not known
            // without running it, so these laps run.
            "a lap that stores",
            &[
                READ,
                STORE_COMPARED,
                BACK_3,
                NOP,
                KEEP,
                COUNT,
                RECORD,
                AGAIN,
                NOP,
            ],
            false,
        ),
        (
            "a lap with a vector word",
            &[READ, VECTOR, BACK_3, NOP, KEEP, COUNT, RECORD, AGAIN, NOP],
            false,
        ),
        (
            "a lap that reads SP_STATUS",
            &[
                READ, SP_STATUS, BACK_3, NOP, KEEP, COUNT, RECORD, AGAIN, NOP,
            ],
            true,
        ),
        (
            // BREAK sets more than a register, so the words ahead of the
            // read stop before it.
            "words that reach a BREAK",
            &[READ, NOP, NOP, 0x0000_000d, AGAIN, NOP],
            false,
        ),
        (
            // The lap comes back to the read with every register as it was,
            // but in the slot of a taken branch, which leaves the lap.
            "back to the read in the slot of a taken branch",
            &[
                0x0800_0003, // j to the read
                NOP,
                0x1000_0003, // beq zero, zero, to COUNT, with the read in its slot
                READ,
                0x0800_0002, // j to the branch
                NOP,
                COUNT,
                RECORD,
                AGAIN,
                NOP,
            ],
            false,
        ),
        (
            // After the read in the slot, the words lead straight back to
            // the read, but not in a slot, so different words follow it.
            "back to a read that was in a slot, by a jump",
            &[
                0x1000_0005, // beq zero, zero, to the jump, with the read in its slot
                READ,
                COUNT,
                RECORD,
                AGAIN,
                NOP,
                0x0800_0001, // j to the read
                NOP,
            ],
            false,
        ),
        ("a read in the last word of IMEM", &wrapped, true),
    ];
    programs.extend(
        others
            .iter()
            .map(|(name, words)| (*name, &words[..], false)),
    );
    for (name, words, waits) in programs {
        for cost in [1, 2, 3, 4, 7] {
            for window in [7, 9, 13, 100, 6_144, 10_000] {
                let passed = compare(name, words, cost, window);
                // A lap is at most 112 half ticks, so it fits in the longer
                // windows whatever a word costs.
                if window >= 6_144 {
                    assert_eq!(passed != 0, waits, "{name}, {cost}, {window}");
                }
            }
        }
    }
}

#[test]
fn a_wait_for_a_status_bit_passes_its_laps() {
    // Shipped microcode waits like this for room for its next output: MFC0,
    // ANDI, BNE back and the slot. DMA_BUSY falls when the last of ten
    // doublewords arrives.
    for bit in [0x100, 0x80] {
        for back in [0x1500_fffd, 0x1100_fffd] {
            let words = [
                0x4008_5800, // mfc0 t0, DPC_STATUS
                0x3108_0000 | bit,
                back, // bne or beq t0, zero, to the read
                NOP,
                0x4009_5800, // mfc0 t1, DPC_STATUS
                0xac09_0040, // sw t1, 0x40(zero)
                COUNT,
                RECORD,
                AGAIN,
                NOP,
            ];
            let name = format!("{bit:x} {back:x}");
            let passed: Vec<u64> = [7, 100, 10_000]
                .map(|window| compare(&name, &words, 3, window))
                .into();
            assert!(passed[2] > 500, "{name} {passed:?}");
        }
    }
}

#[test]
fn laps_pass_while_the_value_holds_and_the_slice_has_room() {
    // A wait of three words at 1.5 ticks each: a lap is nine half ticks.
    // CURRENT first changes at tick 200, so the last read that sees the
    // value it started with is the one at or before half tick 399.
    let words = [READ, BACK_2, NOP, 0x0800_0003, NOP];
    let transfer = Dpc::with_intakes(0x100, &[(200, 0x100, 10)]);

    // The first read is at 0 and reads at 9, 18 up to 396 see the same.
    let mut whole = start(&words, 0x100);
    assert_eq!(run(&mut whole, &transfer, 0, 400, 3, true), (399, 44 * 9));

    // With room to spare, the value alone ends the passing: 44 laps again.
    // The wait is then left at the read at 405, and words run to 999.
    let mut far = start(&words, 0x100);
    assert_eq!(run(&mut far, &transfer, 0, 1000, 3, true), (999, 44 * 9));

    // A slice that ends at 100 has room for ten laps after the read's own
    // three half ticks. The two words left of the lap then run. The next
    // slice's read is at 99, with room for 33 more before the value changes.
    let mut sliced = start(&words, 0x100);
    assert_eq!(run(&mut sliced, &transfer, 0, 100, 3, true), (99, 10 * 9));
    assert_eq!(run(&mut sliced, &transfer, 99, 400, 3, true), (399, 33 * 9));
    assert!(digest(&sliced) == digest(&whole));

    // The read at 405 is in tick 202, after two doublewords have arrived,
    // so the wait is over and both leave it the same way.
    let mut each = start(&words, 0x100);
    assert_eq!(run(&mut each, &transfer, 0, 420, 3, false), (420, 0));
    assert_eq!(run(&mut whole, &transfer, 399, 420, 3, true), (420, 0));
    assert!(digest(&whole) == digest(&each));
    assert_eq!(whole.registers[8], 0x110);
}

/// A small generator with a fixed sequence.
struct Sequence(u64);

impl Sequence {
    fn below(&mut self, bound: u32) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) % u64::from(bound)) as u32
    }
}

/// A register: mostly t0 to t3, sometimes zero, s0 or ra.
fn register(sequence: &mut Sequence) -> u32 {
    match sequence.below(12) {
        0 => 0,
        1 => 16,
        2 => 31,
        other => 8 + other % 4,
    }
}

/// A word that is not a branch or a jump, over those registers and a few
/// DMEM bytes.
fn plain(sequence: &mut Sequence) -> u32 {
    let (a, b, c) = (register(sequence), register(sequence), register(sequence));
    let address = 0x40 + [0, 4, 5, 6][sequence.below(4) as usize];
    let small = [0xffff, 0, 1, 8][sequence.below(4) as usize];
    match sequence.below(22) {
        0..=3 => 0x4000_5000 | a << 16,   // mfc0 a, DPC_CURRENT
        4 => 0x4000_5000,                 // mfc0 zero, DPC_CURRENT
        17 | 18 => 0x4000_5800 | a << 16, // mfc0 a, DPC_STATUS
        5 | 6 => 0x2400_0000 | a << 21 | a << 16 | small, // addiu a, a, small
        7 => a << 21 | b << 16 | c << 11 | 0x23, // subu c, a, b
        8 => a << 21 | c << 11 | 0x25,    // or c, a, zero
        9 => a << 21 | b << 16 | c << 11 | 0x2b, // sltu c, a, b
        10 | 11 => 0x8c00_0000 | a << 16 | address, // lw a, address(zero)
        12 => 0xac00_0000 | a << 16 | address, // sw a, address(zero)
        13 => 0xa000_0000 | a << 16 | address, // sb a, address(zero)
        14 => 0xa400_0000 | a << 16 | address, // sh a, address(zero)
        15 => 0x9000_0000 | a << 16 | address, // lbu a, address(zero)
        16 => 0x3c00_0000 | a << 16 | small, // lui a, small
        _ => NOP,
    }
}

/// A branch or jump at `index` to one of the first `length` words.
fn transfer(sequence: &mut Sequence, index: u32, length: u32) -> u32 {
    let (a, b) = (register(sequence), register(sequence));
    let target = sequence.below(length);
    let offset = target.wrapping_sub(index + 1) & 0xffff;
    match sequence.below(10) {
        0 | 1 => 0x1000_0000 | a << 21 | b << 16 | offset, // beq a, b
        2 => 0x1400_0000 | a << 21 | b << 16 | offset,     // bne a, b
        3 => 0x1000_0000 | a << 21 | offset,               // beq a, zero
        4 => 0x1c00_0000 | a << 21 | offset,               // bgtz a
        5 => 0x0401_0000 | a << 21 | offset,               // bgez a
        6 => 0x0411_0000 | a << 21 | offset,               // bgezal a
        7 => 0x0c00_0000 | target,                         // jal
        8 => a << 21 | 8,                                  // jr a
        _ => 0x0800_0000 | target,                         // j
    }
}

#[test]
fn any_words_end_the_same_whether_or_not_idle_laps_pass() {
    let mut sequence = Sequence(1);
    let (mut waited, mut passed) = (0, 0);
    for program in 0..4_000 {
        let length = 4 + sequence.below(7);
        let mut words = Vec::new();
        let mut after_transfer = false;
        for index in 0..length {
            // The step refuses a branch in a slot, so none follows another.
            let word = if !after_transfer && index + 1 < length && sequence.below(3) == 0 {
                after_transfer = true;
                transfer(&mut sequence, index, length)
            } else {
                after_transfer = false;
                plain(&mut sequence)
            };
            words.push(word);
        }
        words.extend([AGAIN, NOP]);
        let name = format!("program {program}: {words:08x?}");
        let span = compare(&name, &words, 3, [13, 100, 6_144][program % 3]);
        waited += u64::from(span != 0);
        passed += span;
    }
    // Enough of the programs wait for the comparison to mean something.
    assert!(
        waited > 200 && passed > 1_000_000,
        "{waited} waits, {passed} half ticks"
    );
}

#[test]
fn a_display_wait_can_sample_sp_status_each_lap() {
    let words = [
        0x4008_5800, // mfc0 t0, DPC_STATUS
        0x3108_0100, // andi t0, t0, DMA_BUSY
        SP_STATUS,
        0x1500_fffc, // bne t0, zero, back to the read
        0x4080_3800, // mtc0 zero, SP_SEMAPHORE
        COUNT,
        RECORD,
        AGAIN,
        NOP,
    ];
    for window in [7, 100, 10_000] {
        let passed = compare("two status reads", &words, 3, window);
        if window == 10_000 {
            assert!(passed > 0);
        }
    }
}

#[test]
fn trying_a_lap_cannot_release_a_held_semaphore() {
    let mut rsp = start(&[READ, BACK_2, 0x4080_3800], 0);
    rsp.semaphore = true;
    let read = rsp.next_poll().unwrap();
    rsp.pc = 4;
    assert_eq!(rsp.idle_lap(read), None);
    assert!(rsp.semaphore);
    rsp.semaphore = false;
    assert_eq!(rsp.idle_lap(read), Some(3));
}
