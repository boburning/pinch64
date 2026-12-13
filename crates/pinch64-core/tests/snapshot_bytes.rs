// SPDX-License-Identifier: GPL-3.0-or-later

//! Persistent snapshot bytes: a decoded checkpoint continues exactly like the
//! machine that produced it, and unusable bytes leave the machine alone.

use pinch64_core::{
    CartridgeImage, ExecutionExit, Machine, PhysicalAddress, RunRequest, Snapshot, SnapshotError,
    VirtualAddress,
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
        let bytes = machine.snapshot().to_bytes();
        let mut restored = Machine::start_cartridge_ipl3(aplib_cartridge()).unwrap();
        let decoded = Snapshot::from_bytes(&bytes, &restored).unwrap();
        assert_eq!(decoded.to_bytes(), bytes, "checkpoint {checkpoints}");
        restored.restore(&decoded);
        assert_eq!(restored.state_digest(), machine.state_digest());
        // Continue on the decoded machine only: any state the bytes lose
        // shows up as a divergence from the uninterrupted reference.
        machine = restored;
        checkpoints += 1;
        let exit = step(&mut machine);
        assert_eq!(step(&mut reference), exit);
        assert_eq!(machine.state_digest(), reference.state_digest());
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
        bytes[..64].to_vec(),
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

/// Bytes a checkpoint changes between nearby steps of the boot: device and
/// processor fields rather than bulk memory.
fn changing_positions(states: &[Vec<u8>]) -> Vec<usize> {
    let first = &states[0];
    (0..first.len())
        .filter(|&i| states.iter().any(|state| state[i] != first[i]))
        .collect()
}

#[test]
fn crafted_fields_behind_a_valid_trailer_never_panic() {
    let mut machine = Machine::start_cartridge_ipl3(aplib_cartridge()).unwrap();
    step(&mut machine);
    let mut states = Vec::new();
    for _ in 0..40 {
        machine.run(RunRequest {
            stop_at: None,
            instruction_budget: 1_500,
            event_at: None,
        });
        states.push(machine.snapshot().to_bytes());
    }
    // Postcard's variable-length integers move later fields, so compare
    // only checkpoints of one length.
    let length = (states.iter().map(Vec::len))
        .max_by_key(|&length| states.iter().filter(|state| state.len() == length).count())
        .unwrap();
    states.retain(|state| state.len() == length);
    assert!(
        states.len() >= 4,
        "{} equal-length checkpoints",
        states.len()
    );
    let trailer = states[0].len() - 4;
    let changing: Vec<usize> = changing_positions(&states)
        .into_iter()
        .filter(|&i| i < trailer)
        .collect();
    assert!(changing.len() > 50, "{} changing bytes", changing.len());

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
            let position = changing[next() as usize % changing.len()];
            bytes[position] = match next() % 3 {
                0 => bytes[position] ^ (1 << (next() % 8)),
                1 => 0xff,
                _ => next() as u8,
            };
        }
        let crc = crc32fast::hash(&bytes[..trailer]);
        bytes[trailer..].copy_from_slice(&crc.to_le_bytes());

        let mut target = Machine::start_cartridge_ipl3(aplib_cartridge()).unwrap();
        // Accepted values are trusted, so the only requirement is that
        // decoding, restoring and running on stay free of panics.
        match Snapshot::from_bytes(&bytes, &target) {
            Ok(snapshot) => {
                target.restore(&snapshot);
                target.run(RunRequest {
                    stop_at: None,
                    instruction_budget: 20_000,
                    event_at: None,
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
