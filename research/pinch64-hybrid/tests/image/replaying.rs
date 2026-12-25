// SPDX-License-Identifier: GPL-3.0-or-later

//! Record a guest's bus log, replay it and change it.

// Each test binary uses a part of this.
#![allow(dead_code)]

use super::image::image;
use pinch64_core::flat::{BusLog, Contract, Divergence, Position, Replay};
use pinch64_core::{ExecutionExit, Machine, RunRequest};
use pinch64_hybrid::{Hybrid, Options};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};

pub const BOOT: u64 = 8_000_000;
/// The log's tag and the core's schema.
pub const HEADER: usize = 20 + 32;

#[derive(Clone, Default)]
pub struct Shared(pub Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Shared {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub fn start(words: &[u32]) -> Machine {
    let mut machine = Machine::start_cartridge_ipl3(image(words)).unwrap();
    machine.set_flat_engine(
        Box::new(Hybrid::new(Options::default())),
        Contract::default(),
    );
    machine
}

/// Run one request, which can end early at an exception.
pub fn run(machine: &mut Machine, instructions: u64) -> u64 {
    let report = machine.run(RunRequest {
        stop_at: None,
        instruction_budget: instructions,
        event_at: None,
    });
    assert!(
        matches!(
            report.exit,
            ExecutionExit::BudgetExhausted
                | ExecutionExit::SoftwareExceptionDelivered { .. }
                | ExecutionExit::FloatingPointExceptionDelivered
                | ExecutionExit::InterruptDelivered
                | ExecutionExit::WatchpointDelivered { .. }
                | ExecutionExit::Cop1UnusableDelivered
        ),
        "{report:?}"
    );
    report.retired
}

pub fn register(machine: &Machine, index: u8) -> u64 {
    machine.observe_cpu().register(index).unwrap()
}

/// Run a guest until S6 is 1, with a checkpoint after each request of an
/// uneven size, and return the log, the checkpoints in it and the machine.
pub fn record(words: &[u32], sizes: impl Fn(u64) -> u64) -> (Vec<u8>, u64, Machine) {
    record_from(start(words), sizes, run)
}

/// The same from where `machine` stands, with `request` for each request.
pub fn record_from(
    mut machine: Machine,
    sizes: impl Fn(u64) -> u64,
    mut request: impl FnMut(&mut Machine, u64) -> u64,
) -> (Vec<u8>, u64, Machine) {
    let written = Shared::default();
    machine.attach_bus_log(BusLog::new(Box::new(written.clone())));
    let (mut total, mut requests) = (0, 0);
    while register(&machine, 22) != 1 || machine.flat_position() == Position::default() {
        // Under the runtime, a request also ends at each exception.
        total += request(&mut machine, sizes(requests));
        requests += 1;
        machine.checkpoint_bus_log();
        assert!(total < BOOT, "the guest ends");
    }
    let summary = machine.detach_bus_log().unwrap().finish().unwrap();
    assert_eq!(summary.at, machine.flat_position());
    assert_eq!(summary.starts, 1);
    let log = std::mem::take(&mut *written.0.lock().unwrap());
    assert_eq!(summary.bytes, log.len() as u64);
    (log, summary.checkpoints, machine)
}

pub fn replay(log: &[u8]) -> Result<Replay, Divergence> {
    Replay::new(
        Box::new(std::io::Cursor::new(log.to_vec())),
        Box::new(Hybrid::new(Options::default())),
    )
}

/// Replay a log to its end. Returns the checkpoints that matched.
pub fn check(log: &[u8]) -> Result<(u64, Replay), Divergence> {
    let mut replay = replay(log)?;
    let mut matched = 0;
    while replay.next_checkpoint()?.is_some() {
        matched += 1;
    }
    Ok((matched, replay))
}

/// An entry's first byte after its position, in the order of the core's
/// `Entry`.
pub const LOAD: u8 = 1;
pub const STORE: u8 = 2;
pub const COP0: u8 = 3;
pub const WRITE: u8 = 4;
pub const INTERRUPT: u8 = 5;
pub const CHECKPOINT: u8 = 7;
pub const END: u8 = 8;

/// One entry of a log: its payload, and where its kind is in that.
#[derive(Clone)]
pub struct Item {
    pub payload: Vec<u8>,
    pub kind_at: usize,
}

impl Item {
    pub fn kind(&self) -> u8 {
        self.payload[self.kind_at]
    }

    /// The position's instruction count.
    pub fn retired(&self) -> u64 {
        let digits = self.payload.iter().enumerate();
        let mut value = 0;
        for (index, byte) in digits {
            value |= u64::from(byte & 0x7f) << (7 * index);
            if byte & 0x80 == 0 {
                break;
            }
        }
        value
    }
}

pub fn items(log: &[u8]) -> Vec<Item> {
    let mut rest = &log[HEADER..];
    let mut items = Vec::new();
    while let Some((length, after)) = rest.split_first_chunk::<4>() {
        let (payload, after) = after.split_at(u32::from_le_bytes(*length) as usize);
        rest = after;
        let mut kind_at = 0;
        for _ in 0..2 {
            // Each number of the position ends at a byte below 0x80.
            kind_at += 1 + payload[kind_at..]
                .iter()
                .position(|byte| *byte < 0x80)
                .unwrap();
        }
        items.push(Item {
            payload: payload.to_vec(),
            kind_at,
        });
    }
    items
}

/// A log of `items` with correct digests, so that only its meaning is wrong.
pub fn sign(log: &[u8], items: &[Item]) -> Vec<u8> {
    let mut signed = log[..HEADER].to_vec();
    let mut digest = Sha256::new();
    for item in items {
        let mut payload = item.payload.clone();
        if matches!(item.kind(), CHECKPOINT | END) {
            let at = payload.len() - 32;
            payload[at..].copy_from_slice(&std::mem::take(&mut digest).finalize());
        }
        for part in [&(payload.len() as u32).to_le_bytes()[..], &payload] {
            digest.update(part);
            signed.extend_from_slice(part);
        }
    }
    signed
}

#[track_caller]
pub fn refused(log: &[u8]) -> Divergence {
    let checked = check(log).map(|(matched, _)| matched);
    checked.expect_err("something was changed")
}
