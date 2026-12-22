// SPDX-License-Identifier: GPL-3.0-or-later

//! What the host does must not change guest state: when it draws, how much it
//! asks for at once, whether code is prepared, and restoring a snapshot.

use pinch64_core::{
    CartridgeImage, ExecutionExit, GuestTime, Machine, RdpCompletion, RdpOutput, RdpWrite,
    RunRequest, Snapshot,
};
use pinch64_hybrid::{Hybrid, Options};

const LOAD: u32 = 0x8001_0000;

const ZERO: u32 = 0;
const T0: u32 = 8;
const T1: u32 = 9;
const T2: u32 = 10;
const T3: u32 = 11;
const T4: u32 = 12;
const T5: u32 = 13;
const T6: u32 = 14;
const S0: u32 = 16;
const S1: u32 = 17;
const S2: u32 = 18;
const S3: u32 = 19;
const S4: u32 = 20;
const K0: u32 = 26;

const BEQ: u32 = 4;
const BNE: u32 = 5;
const ADDIU: u32 = 9;
const ANDI: u32 = 12;
const ORI: u32 = 13;
const LUI: u32 = 15;
const LW: u32 = 35;
const SH: u32 = 41;
const SW: u32 = 43;
const ERET: u32 = 0x4200_0018;
const JR_RA: u32 = 0x03e0_0008;

fn immediate(op: u32, rs: u32, rt: u32, value: u32) -> u32 {
    op << 26 | rs << 21 | rt << 16 | (value & 0xffff)
}

fn addu(rd: u32, rs: u32, rt: u32) -> u32 {
    rs << 21 | rt << 16 | rd << 11 | 0x21
}

fn mfc0(rt: u32, rd: u32) -> u32 {
    0x4000_0000 | rt << 16 | rd << 11
}

fn mtc0(rt: u32, rd: u32) -> u32 {
    0x4080_0000 | rt << 16 | rd << 11
}

const COUNT: u32 = 9;
const COMPARE: u32 = 11;
const STATUS: u32 = 12;

/// Each pass submits a fill of 0x200000 to the RDP, waits a varying time, and
/// reads and writes the filled memory, once in a jump's delay slot. A timer
/// interrupt counts in S4. S2 sums Count, so any change of guest time shows.
fn guest() -> Vec<u32> {
    let mut words = vec![mtc0(ZERO, STATUS)];
    let put = |words: &mut Vec<u32>, high: u32, offset: u32, value: u32| {
        words.extend([
            immediate(LUI, 0, T0, high),
            immediate(LUI, 0, T1, value >> 16),
            immediate(ORI, T1, T1, value),
            immediate(SW, T0, T1, offset),
        ]);
    };
    let handler = [
        mfc0(K0, COUNT),
        immediate(ADDIU, K0, K0, 5000),
        mtc0(K0, COMPARE),
        immediate(ADDIU, S4, S4, 1),
        0,
        0,
        0,
        ERET,
        0,
    ];
    for (index, word) in handler.into_iter().enumerate() {
        put(&mut words, 0x8000, 0x180 + 4 * index as u32, word);
    }
    let commands = [
        [0x3f10_003f, 0x0020_0000],
        [0x3e00_0000, 0x0021_0000],
        [0x2d00_0000, 256 << 12 | 24 << 2],
        [0x2f30_0000, 0],
        // The fill color, which each pass replaces.
        [0x3700_0000, 0],
        [0x3600_0000 | (63 * 4) << 12 | (23 * 4), 0],
        [0x2700_0000, 0],
        [0x2900_0000, 0],
    ];
    for (index, word) in commands.as_flattened().iter().enumerate() {
        put(&mut words, 0x8010, 4 * index as u32, *word);
    }
    words.extend((S0..=S4).map(|register| immediate(ADDIU, 0, register, 0)));
    words.extend([
        mfc0(K0, COUNT),
        immediate(ADDIU, K0, K0, 5000),
        mtc0(K0, COMPARE),
        immediate(ORI, 0, T0, 0x8001),
        mtc0(T0, STATUS),
        0,
        0,
        0,
    ]);
    let pass = words.len();
    let wait = |mask: u32, least: u32| {
        [
            immediate(ANDI, S1, T3, mask),
            immediate(ADDIU, T3, T3, least),
            immediate(ADDIU, T3, T3, 0xffff),
            immediate(BNE, T3, 0, 0xfffe),
            addu(S0, S0, T3),
        ]
    };
    words.extend([
        immediate(ADDIU, S1, S1, 1),
        immediate(LUI, 0, T0, 0x8010),
        immediate(SW, T0, S1, 36),
        immediate(LUI, 0, T1, 0xa410),
        immediate(LUI, 0, T2, 0x0010),
        immediate(SW, T1, T2, 0),
        immediate(ADDIU, T2, T2, 64),
        immediate(SW, T1, T2, 4),
    ]);
    words.extend(wait(0xff, 3));
    words.extend([immediate(LUI, 0, T4, 0x8020), immediate(SW, T4, S0, 3096)]);
    let call = words.len();
    words.extend([0, immediate(LW, T4, T5, 16), addu(S0, S0, T5)]);
    words.extend(wait(0x5ff, 1));
    words.extend([
        immediate(SH, T4, S1, 32),
        mfc0(S3, COUNT),
        0,
        addu(S2, S2, S3),
    ]);
    let branch = words.len() as u32;
    words.extend([immediate(BEQ, 0, 0, pass as u32 - branch - 1), 0]);
    let function = LOAD + 4 * words.len() as u32;
    words[call] = 3 << 26 | (function >> 2 & 0x03ff_ffff);
    words.extend([immediate(LW, T4, T6, 64), JR_RA, addu(S0, S0, T6)]);
    words
}

fn cartridge() -> CartridgeImage {
    let words = guest();
    let half = |value: u16| value.to_be_bytes().to_vec();
    let word = |value: u32| value.to_be_bytes().to_vec();
    let bytes = 4 * words.len() as u32;
    let mut elf = b"\x7fELF\x01\x02\x01\0\0\0\0\0\0\0\0\0".to_vec();
    elf.extend([half(2), half(8), word(1), word(LOAD), word(52), word(0)].concat());
    elf.extend([word(0x2000_0000), half(52), half(32), half(1)].concat());
    elf.extend([half(40), half(0), half(0)].concat());
    elf.extend([word(1), word(128), word(LOAD), word(LOAD), word(bytes)].concat());
    elf.extend([word(bytes), word(7), word(16)].concat());
    elf.resize(128, 0);
    elf.extend(words.iter().flat_map(|word| word.to_be_bytes()));
    let mut rom =
        include_bytes!("../../../crates/pinch64-core/tests/fixtures/libdragon-ipl3-prod.z64")
            .to_vec();
    rom.resize(rom.len().next_multiple_of(256) + 2 * 256, 0);
    rom.extend(elf);
    rom.resize(rom.len().next_multiple_of(0x1000), 0);
    CartridgeImage::from_bytes(rom).unwrap()
}

#[derive(Clone, Default)]
struct Host {
    defer: bool,
    /// Move to a new machine by snapshot at every Nth drawing pause.
    restore_every: Option<u64>,
    /// Most instructions per request.
    request: Option<u64>,
    options: Options,
}

struct Run {
    machine: Machine,
    host: Host,
    color: u32,
    pauses: u64,
}

impl Host {
    fn machine(&self) -> Machine {
        let mut machine = Machine::start_cartridge_ipl3(cartridge()).unwrap();
        machine.set_flat_engine(
            Box::new(Hybrid::new(self.options.clone())),
            self.options.contract,
        );
        assert!(machine.set_rdp_output(RdpOutput::Host));
        machine.set_rdp_deferral(self.defer);
        machine
    }
}

impl Run {
    /// Draw as the renderer would: the guest submits only fills of one area.
    fn draw(&mut self) {
        let list = self.machine.take_rdp_commands().unwrap();
        assert!(!list.incomplete);
        let mut fills = Vec::new();
        for command in &list.commands {
            match command[0] >> 24 & 0x3f {
                0x37 => self.color = command[1],
                0x36 => fills.push(self.color.to_be_bytes().repeat(768)),
                _ => {}
            }
        }
        self.pauses += 1;
        if self
            .host
            .restore_every
            .is_some_and(|every| self.pauses.is_multiple_of(every))
        {
            let mut machine = self.host.machine();
            let snapshot =
                Snapshot::from_bytes(&self.machine.snapshot_bytes(), &machine).unwrap();
            machine.restore(&snapshot);
            self.machine = machine;
        }
        let writes: Vec<_> = fills
            .iter()
            .map(|bytes| RdpWrite {
                address: 0x20_0000,
                bytes,
            })
            .collect();
        self.machine
            .finish_rdp_submission(RdpCompletion {
                writes: &writes,
                hidden: &[],
                tmem: None,
            })
            .unwrap();
    }

    fn run_until(&mut self, at: GuestTime) {
        loop {
            let report = self.machine.run(RunRequest {
                stop_at: None,
                instruction_budget: self.host.request.unwrap_or(u64::MAX),
                event_at: Some(at),
            });
            match report.exit {
                ExecutionExit::EventDue { .. } => break,
                ExecutionExit::RdpOutputPending => self.draw(),
                ExecutionExit::BudgetExhausted | ExecutionExit::InterruptDelivered => {}
                exit => panic!("{exit:?} at {:x?}", self.machine.observe_cpu().pc),
            }
        }
        if self.machine.publish_rdp_output() {
            self.draw();
        }
    }
}

/// State digests at fixed guest times.
fn digests(host: Host) -> Vec<[u8; 32]> {
    let mut run = Run {
        machine: host.machine(),
        host,
        color: 0,
        pauses: 0,
    };
    let mut at = 4_000_000;
    let digests = (0..120)
        .map(|index| {
            at += 17_001 + index * 131;
            run.run_until(GuestTime::from_ticks(at));
            run.machine.state_digest()
        })
        .collect();
    let register = |index| run.machine.observe_cpu().register(index).unwrap();
    assert!(register(S1 as u8) > 200, "{} passes", register(S1 as u8));
    assert!(register(S4 as u8) > 200, "{} timers", register(S4 as u8));
    assert!(run.pauses > 200, "{} drawing pauses", run.pauses);
    digests
}

#[test]
fn host_choices_do_not_change_guest_state() {
    let expected = digests(Host::default());
    let check = |name: &str, host: Host| {
        let actual = digests(host);
        let first = expected.iter().zip(&actual).position(|(a, b)| a != b);
        assert_eq!(first, None, "{name}");
    };
    let deferred = Host {
        defer: true,
        ..Host::default()
    };
    check("drawing late", deferred.clone());
    check(
        "restoring at drawing pauses",
        Host {
            restore_every: Some(3),
            ..deferred.clone()
        },
    );
    check(
        "restoring without deferral",
        Host {
            restore_every: Some(5),
            ..Host::default()
        },
    );
    for request in [1, 97] {
        check(
            &format!("{request} instructions at a time"),
            Host {
                request: Some(request),
                ..deferred.clone()
            },
        );
    }
    check(
        "prepared code",
        Host {
            options: Options {
                prepare: true,
                ..Options::default()
            },
            ..deferred
        },
    );
}
