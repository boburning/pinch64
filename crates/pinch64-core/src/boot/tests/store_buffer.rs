// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

const START: usize = 0x4000;
const SW: u32 = 0xae75_0000; // sw s5, offset(s3)

fn warmed(words: &[u32]) -> Machine {
    // Fill the instruction lines before the opening timestamp.
    let mut program = vec![0; 16];
    for (line, fill) in program[..words.len().div_ceil(8)].iter_mut().enumerate() {
        *fill = 0xbdb4_0040 + 32 * line as u32;
    }
    program.extend(words);
    let mut machine = stall_probe(CACHED_CODE, &program);
    machine.cpu.gpr[13] = CACHED_CODE;
    machine.cpu.gpr[19] = UNCACHED_CODE + START as u64;
    machine.cpu.gpr[21] = 0xffff_ffff_835c_26a9;
    assert_eq!(run_probe(&mut machine, 16).retired, 16);
    machine
}

#[test]
fn dependent_kseg1_word_ring_matches_the_console_count_bracket() {
    // Accu64 #918. The final OR consumes the last result, so all 64
    // loads have a dependent successor. Include the NOPs and SYNC.
    let mut words = vec![0x4007_4800, 0, 0];
    words.extend([0x8e73_0000; 64]); // lw s3, 0(s3)
    words.extend([0x0260_4025, 0x0000_000f, 0x4009_4800]);
    let mut machine = warmed(&words);
    for i in 0..64 {
        let offset = START + 16 * i;
        let next = 0xa000_0000 | (START + 16 * ((i + 1) % 64)) as u32;
        machine.ram[offset..offset + 4].copy_from_slice(&next.to_be_bytes());
    }
    assert_eq!(run_probe(&mut machine, 70).retired, 70);
    assert_eq!(machine.cpu.gpr[8], UNCACHED_CODE + START as u64);
    let count = (machine.cpu.gpr[9] as u32).wrapping_sub(machine.cpu.gpr[7] as u32);
    assert!((1058..=1101).contains(&count), "{count} Count");
}

#[test]
fn uncached_word_reads_pay_for_service_and_a_resident_consumer() {
    // nemu64-test 9a8b9f7d LoadFromUncachedVIDisabled uses LW zero.
    // Accu64 #918 measures about 33 clocks per dependent LW.
    for (load, next, clocks) in [
        (0x8e60_0000, 0, 32),           // lw zero, 0(s3)
        (0x8e62_0000, 0, 32),           // lw v0, 0(s3)
        (0x8e62_0000, 0x8c43_0000, 33), // lw v0 followed by lw v1, 0(v0)
        (0x9e62_0000, 0, 32),           // lwu v0, 0(s3)
        (0xc262_0000, 0, 39),           // ll keeps its original cost
    ] {
        let mut machine = warmed(&[load, next]);
        machine.ram[START..START + 4].copy_from_slice(&0xa000_4000u32.to_be_bytes());
        let start = machine.cpu.time.ticks();
        assert_eq!(run_probe(&mut machine, 2).retired, 2);
        assert_eq!(machine.cpu.time.ticks() - start, clocks + 1);
    }
}

#[test]
fn a_free_store_slot_does_not_mean_word_reads_are_idle() {
    // Six clocks free the first slot, but the SW is still in service.
    for (gap, owed) in [(5, 38), (16, 31)] {
        let mut words = vec![SW];
        words.resize(1 + gap, 0);
        words.extend([0x8e62_0040, 0]); // lw v0, 64(s3)
        let mut m = warmed(&words);
        m.ram[START + 67] = 0x35;
        let n = (gap + 2) as u64;
        assert_eq!(run_probe(&mut m, n).retired, n);
        assert_eq!(m.cpu.gpr[2], 0x35);
        assert_eq!(pending_stall(&m), owed);
    }
}

#[test]
fn up_to_four_stores_of_each_width_issue_in_consecutive_clocks() {
    // nemu64-test 9a8b9f7d UncachedWriteBufferTest repeats one address.
    for store in [0xa275_0000, 0xa675_0000, SW, 0xfe75_0000] {
        let mut machine = warmed(&[store; 4]);
        let start = machine.cpu.time.ticks();
        for issued in 1..=4 {
            assert_eq!(run_probe(&mut machine, 1).retired, 1);
            assert_eq!(machine.cpu.time.ticks(), start + issued);
            assert_eq!(
                pending_stall(&machine),
                0,
                "word {store:#x}, count {issued}"
            );
        }
    }
}

// Like Accu64 #1514, bracket the prefix with Count and keep the
// adjacent taps. Measure elapsed CPU clocks to include either half.
fn prefix(stores: u32, observer: Option<u32>) -> Machine {
    let mut words = vec![0x4007_4800];
    words.extend((1..=stores).map(|i| SW | (4 * i)));
    words.extend([0x4008_4800, 0x4009_4800]);
    if let Some(offset) = observer {
        words.extend([
            0x8e6c_0000 | offset, // lw t4, offset(s3)
            0x0180_6026,          // xor t4, t4, zero
            0x400a_4800,          // mfc0 t2, Count
        ]);
    }
    words.extend([0x0000_000f, 0x400b_4800, 0x400d_4800]);
    let mut machine = warmed(&words);
    machine.ram[START + 64..START + 68].copy_from_slice(&0x917b_a427_u32.to_be_bytes());
    machine
}

#[test]
fn issue_and_sync_match_the_idle_console_prefixes() {
    for (stores, minimum, maximum) in [(1, 2, 2), (2, 3, 3), (4, 5, 5), (7, 40, 42)] {
        let mut machine = prefix(stores, None);
        let start = machine.cpu.time.ticks();
        let budget = u64::from(stores) + 2;
        assert_eq!(run_probe(&mut machine, budget).retired, budget);
        let issue = machine.cpu.time.ticks();
        let clocks = issue - start - 1; // start of the first closing MFC0
        assert!(
            (minimum..=maximum).contains(&clocks),
            "{stores} SW took {clocks} clocks"
        );
        assert_eq!(run_probe(&mut machine, 3).retired, 3);
        assert_eq!(machine.cpu.time.ticks() - issue, 3);
        for i in 1..=stores as usize {
            assert_eq!(
                &machine.ram[START + 4 * i..START + 4 * i + 4],
                &0x835c_26a9_u32.to_be_bytes()
            );
        }
        assert_eq!(&machine.ram[START + 32..START + 36], &[0; 4]);
    }
}

#[test]
fn a_failed_sc_neither_waits_for_a_slot_nor_occupies_one() {
    let mut machine = warmed(&[SW, SW, SW, SW, 0xe274_0008, SW | 4]);
    machine.cpu.gpr[20] = 1;
    let start = machine.cpu.time.ticks();
    assert_eq!(run_probe(&mut machine, 6).retired, 6);
    assert_eq!(machine.cpu.time.ticks(), start + 6);
    assert_eq!(machine.cpu.gpr[20], 0);
    assert_eq!(&machine.ram[START + 8..START + 12], &[0; 4]);
    // The fifth SW still takes the first vacancy at clock six.
    assert_eq!(pending_stall(&machine), 1);
}

#[test]
fn sustained_word_stores_match_the_long_console_window() {
    // Accu64 #930, refresh enabled. Keep both NOPs and the final SYNC
    // inside the Count bracket. Warm every line before measuring.
    let mut words = vec![0x4007_4800, 0, 0];
    words.extend((1..=64).map(|i| SW | (4 * i)));
    words.extend([0x0000_000f, 0x4008_4800]);
    let mut machine = warmed(&words);
    assert_eq!(run_probe(&mut machine, 69).retired, 69);
    let count = (machine.cpu.gpr[8] as u32).wrapping_sub(machine.cpu.gpr[7] as u32);
    assert!((492..=535).contains(&count), "{count} Count");
}

#[test]
fn the_load_after_four_stores_waits_at_the_last_word_and_a_distinct_address() {
    for (offset, limit, expected) in [
        (16, 162, 0xffff_ffff_835c_26a9),
        (64, 107, 0xffff_ffff_917b_a427),
    ] {
        let mut machine = prefix(4, Some(offset));
        assert_eq!(run_probe(&mut machine, 6).retired, 6);
        let issue = machine.cpu.time.ticks();
        assert_eq!(run_probe(&mut machine, 6).retired, 6);
        let elapsed = machine.cpu.time.ticks() - issue;
        assert!(
            (94..=limit).contains(&elapsed),
            "offset {offset} took {elapsed} clocks"
        );
        assert_eq!(machine.cpu.gpr[12], expected);
    }
}

#[test]
fn a_partially_paid_store_resumes_without_another_write() {
    let mut machine = prefix(7, None);
    let start = machine.cpu.time.ticks();
    assert_eq!(run_probe(&mut machine, 7).retired, 7); // opening read and six stores
    let at = crate::GuestTime::from_ticks(machine.cpu.time.ticks() + 4);
    let request = RunRequest {
        stop_at: None,
        event_at: Some(at),
        instruction_budget: 6,
    };
    assert_eq!(
        machine.run(request),
        RunReport {
            exit: ExecutionExit::EventDue { at },
            retired: 0
        }
    );
    assert!(pending_stall(&machine) > 0);
    // The sixth store has retired. A later writer owns its bytes.
    assert_eq!(
        &machine.ram[START + 24..START + 28],
        &0x835c_26a9_u32.to_be_bytes()
    );
    assert_eq!(&machine.ram[START + 28..START + 32], &[0; 4]);
    machine.ram[START + 24..START + 28].fill(0xaa);
    let digest = machine.state_digest();
    let bytes = machine.snapshot_bytes();
    machine.store_buffer = Default::default();
    assert_ne!(machine.state_digest(), digest);
    let saved = crate::Snapshot::from_bytes(&bytes, &machine).unwrap();
    machine.restore(&saved);
    assert_eq!(machine.state_digest(), digest);
    assert_eq!(run_probe(&mut machine, 6).retired, 6);
    assert_eq!(&machine.ram[START + 24..START + 28], &[0xaa; 4]);
    assert_eq!(
        &machine.ram[START + 28..START + 32],
        &0x835c_26a9_u32.to_be_bytes()
    );
    // Seven-store issue bracket, both Count pairs and SYNC.
    assert!((45..=47).contains(&(machine.cpu.time.ticks() - start)));
    let complete = machine.state_digest();
    machine.restore(&saved);
    let finish = RunRequest {
        event_at: None,
        ..request
    };
    assert_eq!(machine.run_integer_ir(finish).run.retired, 6);
    assert_eq!(machine.state_digest(), complete);
    #[cfg(feature = "native-cpu")]
    {
        machine.restore(&saved);
        assert_eq!(
            machine
                .run_native(finish, &mut crate::NativeCpu::default())
                .retired,
            6
        );
        assert_eq!(machine.state_digest(), complete);
    }
}

#[test]
fn a_split_merge_needs_two_slots_and_leaves_untouched_lanes_intact() {
    // SDL at byte 1 stores seven bytes. NEC §12.6.3 splits the transfer.
    let mut machine = warmed(&[SW, SW, SW, 0xb275_0009, 0]);
    machine.ram[START + 8..START + 16].fill(0x55);
    assert_eq!(run_probe(&mut machine, 4).retired, 4);
    assert_eq!(
        &machine.ram[START + 8..START + 16],
        &[0x55, 0xff, 0xff, 0xff, 0xff, 0x83, 0x5c, 0x26]
    );
    // Fifth request needs the vacancy six clocks after the first SW.
    assert_eq!(pending_stall(&machine), 3);
    let saved = crate::Snapshot::from_bytes(&machine.snapshot_bytes(), &machine).unwrap();
    assert_eq!(run_probe(&mut machine, 1).retired, 1);
    let after = machine.state_digest();
    machine.restore(&saved);
    assert_eq!(run_probe(&mut machine, 1).retired, 1);
    assert_eq!(machine.state_digest(), after);
}

#[test]
fn expired_stores_leave_no_history_in_the_snapshot_or_digest() {
    let mut machine = warmed(&[SW, 0x8e6c_0000, 0]);
    assert_eq!(run_probe(&mut machine, 3).retired, 3);
    let digest = machine.state_digest();
    let snapshot = machine.snapshot_bytes();
    machine.store_buffer = Default::default();
    assert_eq!(machine.state_digest(), digest);
    assert_eq!(machine.snapshot_bytes(), snapshot);
}

#[test]
fn snapshot_rejects_impossible_deadlines_and_untimed_stores() {
    let mut machine = warmed(&[SW]);
    let at = machine.cpu.time.ticks();
    for ends in [[0, 1, 0, 34], [0, 0, 4, 12], [0, 0, 0, 255]] {
        machine.store_buffer = crate::cpu_stall::StoreBuffer::restore(at, ends);
        assert_eq!(
            crate::Snapshot::from_bytes(&machine.snapshot_bytes(), &machine).err(),
            Some(crate::SnapshotError::InvalidState)
        );
    }
    machine.store_buffer = Default::default();
    assert_eq!(run_probe(&mut machine, 1).retired, 1);
    without_memory_stalls(&mut machine);
    assert_eq!(
        crate::Snapshot::from_bytes(&machine.snapshot_bytes(), &machine).err(),
        Some(crate::SnapshotError::InvalidState)
    );
}
