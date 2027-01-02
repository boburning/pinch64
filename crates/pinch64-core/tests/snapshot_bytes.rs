// SPDX-License-Identifier: GPL-3.0-or-later

//! Persistent snapshot bytes: a decoded checkpoint continues exactly like the
//! machine that produced it, and unusable bytes leave the machine alone.

use pinch64_core::{
    CartridgeImage, ExecutionExit, GuestTime, Machine, PhysicalAddress, RunRequest, Snapshot,
    SnapshotBuild, SnapshotError, VirtualAddress,
};

const PAYLOAD_END: VirtualAddress = VirtualAddress(0xffff_ffff_8000_2410);

/// Libdragon's production IPL3 with its guest aPLib decoder: cartridge DMA,
/// RSP and cache state are all live while it unpacks the payload.
fn aplib_cartridge() -> CartridgeImage {
    let mut rom = include_bytes!("fixtures/libdragon-ipl3-prod.z64").to_vec();
    rom.resize(rom.len().next_multiple_of(256) + 2 * 256, 0);
    rom.extend_from_slice(include_bytes!("fixtures/libdragon-ipl3-aplib.elf"));
    CartridgeImage::from_bytes(rom).unwrap()
}

fn step(machine: &mut Machine) -> ExecutionExit {
    machine
        .run(RunRequest {
            stop_at: Some(PAYLOAD_END),
            instruction_budget: 5_000,
            event_at: None,
        })
        .exit
}

#[test]
fn every_checkpoint_of_a_boot_continues_through_its_bytes() {
    let mut reference = Machine::start_cartridge_ipl3(aplib_cartridge()).unwrap();
    let mut machine = Machine::start_cartridge_ipl3(aplib_cartridge()).unwrap();
    let mut checkpoints = 0;
    loop {
        let bytes = machine.snapshot_bytes();
        assert!(
            bytes == machine.snapshot().to_bytes(),
            "checkpoint {checkpoints}"
        );
        let mut restored = Machine::start_cartridge_ipl3(aplib_cartridge()).unwrap();
        let decoded = Snapshot::from_bytes(&bytes, &restored).unwrap();
        assert_eq!(decoded.to_bytes(), bytes, "checkpoint {checkpoints}");
        restored.restore(&decoded);
        assert_eq!(restored.state_digest(), machine.state_digest());
        // A disposable checkpoint must give the same result in a fresh
        // machine, including all hidden RDRAM and unfinished operations.
        let mut consumed = Machine::new(VirtualAddress(0));
        consumed.restore_owned(decoded);
        assert!(
            consumed.snapshot_bytes() == bytes,
            "checkpoint {checkpoints}"
        );
        // Continue on the decoded machine only: any state the bytes lose
        // shows up as a divergence from the uninterrupted reference.
        machine = restored;
        checkpoints += 1;
        let exit = step(&mut machine);
        assert_eq!(step(&mut reference), exit);
        assert_eq!(step(&mut consumed), exit);
        let expected = reference.state_digest();
        assert_eq!(machine.state_digest(), expected);
        assert_eq!(consumed.state_digest(), expected);
        if exit == ExecutionExit::ReachedPc {
            break;
        }
        assert!(checkpoints < 200, "the payload never finished");
    }
    assert!(checkpoints > 10, "{checkpoints} checkpoints");
    // The decoder's output proves the run reached the guest payload.
    assert_eq!(
        machine.observe_word(PhysicalAddress(0x2000)),
        Some(0x789a_bcde)
    );
}

#[test]
fn unusable_bytes_are_refused_and_leave_the_machine_unchanged() {
    let mut machine = Machine::start_cartridge_ipl3(aplib_cartridge()).unwrap();
    step(&mut machine);
    let bytes = machine.snapshot().to_bytes();
    let mut target = Machine::start_cartridge_ipl3(aplib_cartridge()).unwrap();
    let before = target.state_digest();

    let mut other_rom = include_bytes!("fixtures/libdragon-ipl3-prod.z64").to_vec();
    other_rom.resize(other_rom.len().next_multiple_of(256) + 2 * 256, 0);
    other_rom.extend_from_slice(include_bytes!("fixtures/libdragon-ipl3-lz4.elf"));
    let other =
        Machine::start_cartridge_ipl3(CartridgeImage::from_bytes(other_rom).unwrap()).unwrap();
    assert_eq!(
        Snapshot::from_bytes(&bytes, &other).err(),
        Some(SnapshotError::Incompatible)
    );
    assert_eq!(
        Snapshot::from_bytes(&bytes, &Machine::new(VirtualAddress(0))).err(),
        Some(SnapshotError::Incompatible)
    );

    let mut retagged = bytes.clone();
    retagged[18] ^= 1; // the format version
    let mut reschema = bytes.clone();
    reschema[20] ^= 1; // the core build's schema
    for wrong in [retagged, reschema, Vec::new()] {
        assert_eq!(
            Snapshot::from_bytes(&wrong, &target).err(),
            Some(SnapshotError::Incompatible)
        );
    }

    let mut corrupted = bytes.clone();
    let middle = bytes.len() / 2;
    corrupted[middle] ^= 0x40;
    let mut trailer = bytes.clone();
    *trailer.last_mut().unwrap() ^= 1;
    let mut extended = bytes.clone();
    extended.push(0);
    for wrong in [
        corrupted,
        trailer,
        extended,
        bytes[..bytes.len() - 1].to_vec(),
        bytes[..100].to_vec(),
    ] {
        assert_eq!(
            Snapshot::from_bytes(&wrong, &target).err(),
            Some(SnapshotError::InvalidState)
        );
    }
    assert_eq!(target.state_digest(), before);

    target.restore(&Snapshot::from_bytes(&bytes, &target).unwrap());
    assert_eq!(target.state_digest(), machine.state_digest());
}

#[test]
fn another_build_with_the_same_layout_is_accepted_only_on_request() {
    let sealed = |mut bytes: Vec<u8>, at: usize| {
        bytes[at] ^= 1;
        let body = bytes.len() - 4;
        let trailer = crc32fast::hash(&bytes[..body]);
        bytes[body..].copy_from_slice(&trailer.to_le_bytes());
        bytes
    };
    let mut machine = Machine::start_cartridge_ipl3(aplib_cartridge()).unwrap();
    step(&mut machine);
    let bytes = machine.snapshot().to_bytes();
    let mut target = Machine::start_cartridge_ipl3(aplib_cartridge()).unwrap();
    let (_, build) = Snapshot::from_any_build(&bytes, &target).unwrap();
    assert_eq!(build, SnapshotBuild::This);

    let other_build = sealed(bytes.clone(), 20);
    assert_eq!(
        Snapshot::from_bytes(&other_build, &target).err(),
        Some(SnapshotError::Incompatible)
    );
    let (snapshot, build) = Snapshot::from_any_build(&other_build, &target).unwrap();
    assert_eq!(build, SnapshotBuild::Other);
    target.restore(&snapshot);
    assert_eq!(target.state_digest(), machine.state_digest());

    // Another layout, or the format before this one.
    for refused in [
        sealed(bytes.clone(), 52),
        sealed(other_build.clone(), 52),
        sealed(bytes.clone(), 18),
    ] {
        assert_eq!(
            Snapshot::from_any_build(&refused, &target).err(),
            Some(SnapshotError::Incompatible)
        );
    }
    let mut damaged = other_build;
    let middle = damaged.len() / 2;
    damaged[middle] ^= 1;
    assert_eq!(
        Snapshot::from_any_build(&damaged, &target).err(),
        Some(SnapshotError::InvalidState)
    );
}

/// The checkpoint bytes `checkpoints` takes, one run of `budget`
/// instructions apart, after the first boot step.
fn checkpoints(count: usize, budget: u64, mut keep: impl FnMut(&[u8]) -> bool) -> Vec<Vec<u8>> {
    let mut machine = Machine::start_cartridge_ipl3(aplib_cartridge()).unwrap();
    step(&mut machine);
    let mut kept = Vec::new();
    for _ in 0..count {
        machine.run(RunRequest {
            stop_at: None,
            instruction_budget: budget,
            event_at: None,
        });
        let bytes = machine.snapshot().to_bytes();
        if keep(&bytes) {
            kept.push(bytes);
        }
    }
    kept
}

/// The byte range of the first Postcard byte string of `length` bytes at or
/// after `from`: its varint length prefix, then the bytes.
fn byte_string(bytes: &[u8], from: usize, length: usize) -> std::ops::Range<usize> {
    let mut prefix = Vec::new();
    let mut rest = length;
    while rest >= 0x80 {
        prefix.push(rest as u8 | 0x80);
        rest >>= 7;
    }
    prefix.push(rest as u8);
    let start = from
        + bytes[from..]
            .windows(prefix.len())
            .position(|window| window == prefix)
            .expect("byte string prefix")
        + prefix.len();
    start..start + length
}

#[test]
fn mutated_machine_fields_behind_a_valid_trailer_decode_restore_and_run() {
    const COUNT: usize = 40;
    const BUDGET: u64 = 1_500;
    // Postcard's variable-length integers move later fields, so compare only
    // checkpoints of the most common length. The run is deterministic, so a
    // second pass keeps just those few instead of every 6 MB checkpoint.
    let mut lengths = std::collections::BTreeMap::<usize, usize>::new();
    checkpoints(COUNT, BUDGET, |bytes| {
        *lengths.entry(bytes.len()).or_default() += 1;
        false
    });
    let (&length, _) = lengths.iter().max_by_key(|&(_, count)| count).unwrap();
    let states = checkpoints(COUNT, BUDGET, |bytes| bytes.len() == length);
    assert!(
        states.len() >= 4,
        "{} equal-length checkpoints",
        states.len()
    );

    // Skip RDRAM and its hidden bits: the decoder trusts their contents, and
    // the fields between and after them are the ones it must not panic on.
    const HEADER: usize = 20 + 32 + 2 * 33 + 8;
    let ram = byte_string(&states[0], HEADER, 4 << 20);
    let hidden = byte_string(&states[0], ram.end, 2 << 20);
    let trailer = length - 4;
    let first = &states[0];
    let fields: Vec<usize> = (HEADER..trailer)
        .filter(|i| !ram.contains(i) && !hidden.contains(i))
        .filter(|&i| states.iter().any(|state| state[i] != first[i]))
        .collect();
    assert!(fields.len() > 20, "{} changing field bytes", fields.len());

    // A fixed xorshift sequence keeps the cases reproducible.
    let mut seed = 0x1234_5678_9abc_def0_u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let (mut accepted, mut refused) = (0, 0);
    for case in 0..64 {
        let mut bytes = states[case % states.len()].clone();
        for _ in 0..=next() % 3 {
            let position = fields[next() as usize % fields.len()];
            bytes[position] = match next() % 3 {
                0 => bytes[position] ^ (1 << (next() % 8)),
                1 => 0xff,
                _ => next() as u8,
            };
        }
        let crc = crc32fast::hash(&bytes[..trailer]);
        bytes[trailer..].copy_from_slice(&crc.to_le_bytes());

        let mut target = Machine::start_cartridge_ipl3(aplib_cartridge()).unwrap();
        // D31 trusts accepted values, so some crafted values can still stop
        // or abort the core; these changes to fields a boot already varies
        // must decode, restore and run on without a panic.
        match Snapshot::from_bytes(&bytes, &target) {
            Ok(snapshot) => {
                target.restore(&snapshot);
                let now = target.observe_cpu().time.ticks();
                target.run(RunRequest {
                    stop_at: None,
                    instruction_budget: 20_000,
                    event_at: Some(GuestTime::from_ticks(now.saturating_add(200_000))),
                });
                accepted += 1;
            }
            Err(_) => refused += 1,
        }
    }
    assert!(
        accepted > 0 && refused > 0,
        "{accepted} accepted, {refused} refused"
    );
}

#[path = "support/reader_cases.rs"]
mod reader_cases;

#[test]
fn seeded_reader_short_snapshots_leave_progress_alone() {
    let machine = Machine::start_cartridge_ipl3(aplib_cartridge()).unwrap();
    let before = machine.state_digest();
    let bytes = machine.snapshot_bytes();
    for sample in reader_cases::samples() {
        let cut = sample % bytes.len();
        assert!(Snapshot::from_bytes(&bytes[..cut], &machine).is_err());
        assert_eq!(machine.state_digest(), before);
    }
}
