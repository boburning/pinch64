// SPDX-License-Identifier: GPL-3.0-or-later

use super::super::{GUEST, boot, until};
use super::{BusIdentity, CODE, STOP, at, budget, finish, payload, record, stopped};
use sha2::{Digest, Sha256};
use std::io::{self, Write};

fn run(split: u64, restart: bool, early: bool) -> (BusIdentity, Vec<u8>) {
    let mut c = payload(GUEST);
    let sink = record(&mut c);
    assert_eq!(c.run(budget(split)).retired, split);
    if !early {
        if restart {
            let saved = c.snapshot_bytes().unwrap();
            c.restore(&saved).unwrap();
        } else {
            assert!(c.checkpoint_bus_log());
        }
        assert_eq!(c.run(budget(100)), stopped(9 - split));
    }
    let (id, bytes, _) = finish(&mut c, sink);
    assert_eq!(id.sha256, <[u8; 32]>::from(Sha256::digest(&bytes)));
    (id, bytes)
}

fn check(id: &BusIdentity, bytes: &[u8]) -> io::Result<()> {
    let inspected = id.verify(bytes, |_, _, _| {});
    let replayed = id.replay(bytes);
    assert_eq!(inspected.is_ok(), replayed.is_ok(), "{replayed:?}");
    inspected
}

#[test]
fn replay_executes_both_paths_across_a_checkpoint_or_restart() {
    // JAL enters its slot at retirement six. PRId in the slot needs the
    // reference step. The rest of this guest is covered by C.
    for restart in [false, true] {
        let (id, bytes) = run(6, restart, false);
        let work = id.replay(&bytes[..]).unwrap();
        assert_eq!((work.interpreted, work.stepped, work.faults), (8, 1, 0));
        assert_eq!(
            (work.checkpoints, id.starts),
            (2, if restart { 2 } else { 1 })
        );
    }
}

#[test]
fn internally_complete_alternatives_are_not_the_same_recording() {
    let (id, full) = run(2, false, false);
    assert_eq!((id.at, id.starts, id.checkpoints), (at(9, 0), 1, 2));
    for (alt, other) in [
        run(2, false, true),
        run(2, true, false),
        run(3, false, false),
    ] {
        // All are real recordings with valid checkpoints and ends. For
        // the third even the final position and both counts are identical.
        check(&alt, &other).unwrap();
        assert_ne!(alt.sha256, id.sha256);
        assert!(check(&id, &other).is_err());
        assert!(check(&alt, &full).is_err());
    }
    for altered in [
        BusIdentity { starts: 2, ..id },
        BusIdentity {
            checkpoints: 1,
            ..id
        },
        BusIdentity { at: at(9, 1), ..id },
        BusIdentity { at: at(8, 0), ..id },
    ] {
        assert!(check(&altered, &full).is_err());
    }
}

#[test]
fn frame_checks_and_eof_are_independent_of_the_external_digest() {
    const TAG: &[u8] = b"pinch64/hybrid-bus/v2\0";
    let (id, mut log) = run(3, false, false);
    assert!(log.starts_with(TAG));
    let frame = TAG.len() + 32;
    let start_len = u32::from_le_bytes(log[frame..frame + 4].try_into().unwrap()) as usize;
    let after_start = frame + 4 + start_len;
    let reject = |bytes: &[u8]| {
        let rehashed = BusIdentity {
            sha256: Sha256::digest(bytes).into(),
            ..id
        };
        assert!(check(&rehashed, bytes).is_err());
    };
    for cut in [0, frame - 1, frame, frame + 2, after_start, log.len() - 1] {
        reject(&log[..cut]);
    }
    // Tag, schema, last byte of the initial RAM and closing interval.
    for index in [0, TAG.len(), after_start - 1, log.len() - 1] {
        log[index] ^= 1;
        reject(&log);
        log[index] ^= 1;
    }
    // Keep the original receipt too. Rehashing the suffix alone can
    // fail on identity even when a reader accepts bytes after End.
    log.push(0);
    assert!(check(&id, &log).is_err());
    reject(&log);
    log.pop();
    struct UnreadableTail;
    impl io::Read for UnreadableTail {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::ErrorKind::ConnectionReset.into())
        }
    }
    let tail = io::Read::chain(&log[..], UnreadableTail);
    let failure = id.replay(tail).unwrap_err();
    assert_eq!(failure.matched_checkpoints, id.checkpoints);
    assert!(matches!(
        failure.failure,
        pinch64_hybrid_machine::ReplayFailure::Recording(e) if e.kind() == io::ErrorKind::ConnectionReset
    ));
    let tail = io::Read::chain(&log[..], UnreadableTail);
    assert_eq!(
        id.verify(tail, |_, _, _| {}).unwrap_err().kind(),
        io::ErrorKind::ConnectionReset
    );
    for length in [0, u32::MAX] {
        log[frame..frame + 4].copy_from_slice(&length.to_le_bytes());
        reject(&log);
    }
}

#[test]
fn a_restored_segment_must_name_the_same_timing_even_after_rehashing() {
    let mut c = payload(&[0x2410_0001, 0x2610_0001, STOP]);
    let sink = record(&mut c);
    assert_eq!(c.run(budget(1)).retired, 1);
    c.restore(&c.snapshot_bytes().unwrap()).unwrap();
    assert_eq!(c.run(budget(1)).retired, 1);
    let (mut id, mut bytes, trace) = finish(&mut c, sink);
    assert!(trace.is_empty());
    assert_eq!((id.starts, id.checkpoints), (2, 2));

    // Two starts, each followed by a checkpoint, then End. Each
    // checkpoint begins the interval which the next digest covers.
    let mut frame = vec![b"pinch64/hybrid-bus/v2\0".len() + 32];
    for i in 0..5 {
        let at = frame[i];
        let len = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        frame.push(at + 4 + len as usize);
    }
    assert_eq!(frame[5], bytes.len());
    let key = b"line_fill_ticks";
    for start in [frame[0], frame[2]] {
        let i = bytes[start..start + 160]
            .windows(key.len())
            .position(|s| s == key)
            .expect("recorded line fill cost");
        let cost = start + i + key.len();
        assert_eq!(bytes[cost], 44);
        if start == frame[2] {
            bytes[cost] = 43;
        }
    }
    for (begin, stop, end) in [
        (frame[1], frame[3], frame[4]),
        (frame[3], frame[4], frame[5]),
    ] {
        let hash = Sha256::digest(&bytes[begin..stop]);
        bytes[end - 32..end].copy_from_slice(&hash);
    }
    id.sha256 = Sha256::digest(&bytes).into();

    // The first checkpoint still passes. Do not deliver the next
    // start, even when the recording and all its digests agree.
    assert!(id.verify(&bytes[..], |_, _, _| {}).is_err());
    let failure = id.replay(&bytes[..]).unwrap_err();
    assert_eq!((failure.segment, failure.matched_checkpoints), (1, 1));
    assert!(matches!(
        failure.failure,
        pinch64_hybrid_machine::ReplayFailure::Recording(_)
    ));
}

#[test]
fn reset_and_rewinding_to_exact_start_only_at_takeover() {
    let mut c = payload(GUEST);
    let saved = c.snapshot_bytes().unwrap();
    let sink = record(&mut c);
    assert_eq!(c.run(budget(3)).retired, 3);
    assert!(c.reset(boot(&[STOP])).is_err());
    c.restore(&saved).unwrap();
    assert!(!c.checkpoint_bus_log());
    assert_eq!(c.run(budget(3)).retired, 3);
    c.reset(boot(GUEST)).unwrap();
    assert!(c.takeover().is_none());
    assert!(!c.checkpoint_bus_log());
    c.run(until(CODE));
    assert_eq!(c.observe_cpu().pc.0, CODE);
    let end = c.position();
    assert!(end.retired > 3); // this segment includes the IPL3 loader
    let (id, _, trace) = finish(&mut c, sink);
    assert_eq!((id.starts, id.checkpoints, id.at), (3, 3, end));
    assert!(!trace.is_empty());
    assert!(trace.iter().all(|(segment, _, _)| *segment == 3));
}

struct Broken {
    available: usize,
}

impl Write for Broken {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.available == 0 {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        let n = self.available.min(data.len());
        self.available -= n;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        Err(io::ErrorKind::WriteZero.into())
    }
}

#[test]
fn failed_writes_or_flush_never_give_an_identity_or_perturb_the_guest() {
    let mut other = payload(GUEST);
    other.start_bus_log(io::sink()).unwrap();
    assert!(other.finish_bus_log().is_err()); // no active segment
    assert!(other.start_bus_log(Broken { available: 1 }).is_err());
    assert_eq!(other.run(budget(100)), stopped(9));
    for (available, kind) in [
        (100, io::ErrorKind::BrokenPipe),
        (usize::MAX, io::ErrorKind::WriteZero),
    ] {
        let mut c = payload(GUEST);
        c.start_bus_log(Broken { available }).unwrap();
        assert_eq!(c.run(budget(4)).retired, 4);
        c.restore(&c.snapshot_bytes().unwrap()).unwrap();
        assert_eq!(c.run(budget(100)), stopped(5));
        assert_eq!(c.finish_bus_log().unwrap_err().kind(), kind);
        assert_eq!(c.state_digest(), other.state_digest());
    }
}
