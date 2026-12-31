// SPDX-License-Identifier: GPL-3.0-or-later

//! What the host does must not change guest state: when it draws, how much it
//! asks for at once and restoring a snapshot. And what the timing costs.

use crate::guests::*;
use pinch64_core::{
    Engine, ExecutionExit, GuestTime, Machine, RdpCapture, RdpCompletion, RdpOutput, RdpWrite,
    RunRequest, Snapshot,
};

#[derive(Clone)]
struct Host {
    guest: fn() -> Vec<u32>,
    defer: bool,
    /// Move to a new machine by snapshot at every Nth drawing pause.
    restore_every: Option<u64>,
    /// Most instructions per request.
    request: Option<u64>,
    /// Run no compiled RSP blocks, with `native-rsp`.
    interprets_rsp: bool,
}

impl Default for Host {
    fn default() -> Self {
        Self {
            guest,
            defer: false,
            restore_every: None,
            request: None,
            interprets_rsp: false,
        }
    }
}

struct Run {
    machine: Machine,
    host: Host,
    color: u32,
    pauses: u64,
}

impl Host {
    fn machine(&self) -> Machine {
        let mut machine = fast_machine(&(self.guest)());
        assert!(machine.set_rdp_output(RdpOutput::Host));
        machine.set_rdp_deferral(self.defer);
        #[cfg(feature = "native-rsp")]
        machine.set_native_rsp(!self.interprets_rsp);
        #[cfg(not(feature = "native-rsp"))]
        assert!(!self.interprets_rsp);
        machine
    }
}

impl Run {
    /// Draw as the renderer would: the guest submits only fills of one area.
    fn draw(&mut self) {
        // The window would clock the RSP beside the slices.
        #[cfg(feature = "rdp-output-window")]
        assert!(!self.machine.can_extend_pending_draw());
        let list = self.machine.take_rdp_commands().unwrap();
        assert!(!list.incomplete);
        let mut fills = Vec::new();
        for command in list.commands.iter() {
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
            let snapshot = Snapshot::from_bytes(&self.machine.snapshot_bytes(), &machine).unwrap();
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
                ExecutionExit::BudgetExhausted
                | ExecutionExit::InterruptDelivered
                | ExecutionExit::AddressErrorDelivered { .. }
                | ExecutionExit::ReservedInstructionDelivered { .. }
                | ExecutionExit::SoftwareExceptionDelivered { .. } => {}
                exit => panic!("{exit:?} at {:x?}", self.machine.observe_cpu().pc),
            }
        }
        if self.machine.publish_rdp_output() {
            self.draw();
        }
    }
}

impl Run {
    fn new(host: Host) -> Self {
        Self {
            machine: host.machine(),
            host,
            color: 0x1234_5678,
            pauses: 0,
        }
    }

    /// The ticks and passes of about a million ticks from `start`.
    fn passes(&mut self, start: u64) -> (u64, u64) {
        self.run_until(GuestTime::from_ticks(start));
        let before = (self.machine.observe_cpu().time.ticks(), self.register(S1));
        self.run_until(GuestTime::from_ticks(start + 1_000_000));
        let ticks = self.machine.observe_cpu().time.ticks() - before.0;
        (ticks, self.register(S1) - before.1)
    }

    fn register(&self, index: u32) -> u64 {
        self.machine.observe_cpu().register(index as u8).unwrap()
    }

    /// State digests at fixed guest times.
    fn digests(&mut self) -> Vec<[u8; 32]> {
        let mut at = 4_000_000;
        (0..8)
            .map(|index| {
                at += 97_001 + index * 131;
                self.run_until(GuestTime::from_ticks(at));
                assert_eq!(self.machine.engine(), Engine::Fast);
                #[cfg(feature = "native-rsp")]
                self.machine.finish_rsp_compilations();
                self.machine.state_digest()
            })
            .collect()
    }
}

fn digests(host: Host) -> Vec<[u8; 32]> {
    let mut run = Run::new(host);
    let digests = run.digests();
    assert!(run.register(S1) > 50, "{} passes", run.register(S1));
    assert!(run.register(S4) > 50, "{} timers", run.register(S4));
    assert!(run.pauses > 50, "{} drawing pauses", run.pauses);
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
            restore_every: Some(7),
            ..deferred.clone()
        },
    );
    check(
        "restoring without deferral",
        Host {
            restore_every: Some(11),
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
}

/// The RSP code of several guests, compiled and interpreted.
#[cfg(feature = "native-rsp")]
#[test]
fn compiled_rsp_blocks_do_not_change_guest_state() {
    for (name, guest) in [
        ("busy", busy_guest as fn() -> Vec<u32>),
        ("list", list_guest),
        ("polling", || polling_guest(immediate(LW, 0, 1, 0))),
        ("signal", signal_guest),
        ("DMA", dma_guest),
    ] {
        let digests = |interprets_rsp| {
            let mut run = Run::new(Host {
                guest,
                interprets_rsp,
                ..Host::default()
            });
            let digests = run.digests();
            let blocks = run.machine.rsp_block_stats();
            assert_eq!(blocks.runs == 0, interprets_rsp, "{name}: {blocks:?}");
            digests
        };
        assert_eq!(digests(false), digests(true), "{name}");
    }
}

#[test]
fn events_keep_their_order_around_drawing_pauses() {
    for (name, guest) in [
        ("DMA", dma_guest as fn() -> Vec<u32>),
        ("timer", timer_guest),
        ("delay slot", slot_guest),
    ] {
        let mut expected = None;
        for (defer, request) in [
            (false, None),
            (true, None),
            (true, Some(1)),
            (false, Some(97)),
        ] {
            let mut run = Run::new(Host {
                guest,
                defer,
                request,
                ..Host::default()
            });
            let digests = run.digests();
            // Every pass has one interrupt.
            let (passes, interrupts) = (run.register(S1), run.register(S4));
            assert!(passes > 50, "{name}: {passes} passes");
            assert!(
                passes - interrupts <= 1,
                "{name}: {interrupts} interrupts in {passes} passes, deferral {defer}"
            );
            let first = digests
                .iter()
                .zip(expected.get_or_insert_with(|| digests.clone()))
                .position(|(a, b)| a != b);
            assert_eq!(first, None, "{name}: deferral {defer}, request {request:?}");
        }
    }
}

/// A conversion in another rounding mode runs in the burst that selected the
/// mode and else as an exact step, as it always is here at one instruction a
/// request. The next word can wait for its result, and a step's fetch closes a
/// row that the video output opened. That shows only within a slice, because
/// the output opens a row again at the end.
#[test]
fn conversions_cost_the_same_in_a_burst_and_as_a_step() {
    for guest in [rounding_guest, converting_guest] {
        let machine = || {
            let mut run = Run::new(Host {
                guest,
                ..Host::default()
            });
            // Into the picture.
            run.run_until(GuestTime::from_ticks(4_500_000));
            run.machine
        };
        let (mut whole, mut single) = (machine(), machine());
        let run = |machine: &mut Machine, instruction_budget| {
            let report = machine.run(RunRequest {
                stop_at: None,
                instruction_budget,
                event_at: None,
            });
            assert_eq!(report.exit, ExecutionExit::BudgetExhausted);
            report.retired
        };
        let (mut ahead, mut compared) = (0, 0);
        for _ in 0..200 {
            ahead += run(&mut whole, 997);
            while ahead > 0 {
                // A delay slot can come on top of a request.
                ahead = ahead.saturating_sub(run(&mut single, 1));
            }
            if whole.observe_cpu().pc == single.observe_cpu().pc {
                assert_eq!(whole.state_digest(), single.state_digest());
                compared += 1;
            }
        }
        assert!(compared > 100, "{compared}");
    }
}

/// When the host draws, how much it asks for and
/// restoring a snapshot do not change where interrupts arrive.
#[test]
fn steps_within_a_slice_do_not_depend_on_the_host() {
    std::thread::scope(|scope| {
        for (name, guest) in [
            ("masking", masking_guest as fn() -> Vec<u32>),
            ("busy", busy_guest),
            ("waiting", waiting_guest),
            ("delay slot", slot_guest),
        ] {
            scope.spawn(move || compare_hosts(name, guest));
        }
    });
}

fn compare_hosts(name: &str, guest: fn() -> Vec<u32>) {
    let digests = |defer, request, restore_every| {
        let mut run = Run::new(Host {
            guest,
            defer,
            request,
            restore_every,
            ..Host::default()
        });
        let digests = run.digests();
        let (interrupts, pauses) = (run.register(S4), run.pauses);
        assert!(interrupts > 50, "{name}: {interrupts} interrupts");
        assert!(pauses > 50, "{name}: {pauses} drawing pauses");
        digests
    };
    let expected = digests(false, None, None);
    for (defer, request, restore_every) in [
        (true, None, None),
        (false, Some(97), None),
        (true, Some(13), Some(19)),
    ] {
        let actual = digests(defer, request, restore_every);
        let first = actual.iter().zip(&expected).position(|(a, b)| a != b);
        let differ = actual.iter().zip(&expected).filter(|(a, b)| a != b).count();
        assert_eq!(
            first, None,
            "{name}: {differ} differ at deferral {defer}, request {request:?}, \
             restore {restore_every:?}"
        );
    }
}

/// The RSP sums DPC_CURRENT, which it reads up to a tick behind the CPU. Where
/// a request starts must not show it a later value. That needs an unlucky
/// place, so this takes many.
#[test]
fn many_requests_do_not_change_what_the_rsp_reads() {
    let digest = |guest, defer, request| {
        let mut run = Run::new(Host {
            guest,
            defer,
            request,
            ..Host::default()
        });
        run.run_until(GuestTime::from_ticks(9_000_000));
        run.machine.state_digest()
    };
    std::thread::scope(|scope| {
        for guest in [list_guest, busy_guest] {
            scope.spawn(move || {
                let expected = digest(guest, false, None);
                for (defer, request) in [(true, 1), (false, 97)] {
                    assert_eq!(digest(guest, defer, Some(request)), expected, "{request}");
                }
            });
        }
    });
}

/// A store or CACHE that finds the list of changes for the RSP full lets the
/// RSP catch up, which can submit a fill over the same address. It then costs
/// the same whether the host draws at once or when the store needs it.
#[test]
fn a_full_list_of_changes_does_not_depend_on_the_host() {
    std::thread::scope(|scope| {
        scope.spawn(|| compare_full_lists(|| noting_guest(false), 0));
        scope.spawn(|| compare_full_lists(|| noting_guest(true), 50));
    });
}

fn compare_full_lists(guest: fn() -> Vec<u32>, interrupts: u64) {
    let digests = |defer, request, restore_every| {
        let mut run = Run::new(Host {
            guest,
            defer,
            request,
            restore_every,
            ..Host::default()
        });
        let digests = run.digests();
        assert!(run.pauses > 50, "{} drawing pauses", run.pauses);
        assert!(
            run.register(S4) >= interrupts,
            "{} timers",
            run.register(S4)
        );
        digests
    };
    let expected = digests(false, None, None);
    for (defer, request, restore_every) in [
        (true, None, None),
        (false, Some(97), None),
        (true, Some(97), Some(19)),
        (true, Some(1), None),
    ] {
        assert!(
            digests(defer, request, restore_every) == expected,
            "{interrupts} timers: deferral {defer}, request {request:?}, restore {restore_every:?}"
        );
    }
}

/// Whole laps of the RSP's wait pass without running when they only load. The
/// CPU finds the same counts at the same times when each lap stores instead,
/// which makes every one run.
#[test]
fn passing_the_laps_of_an_rsp_wait_changes_nothing() {
    let sums = |guest, request| {
        let mut run = Run::new(Host {
            guest,
            request,
            ..Host::default()
        });
        [5_000_000, 6_000_001, 7_000_002].map(|at| {
            run.run_until(GuestTime::from_ticks(at));
            (run.register(S0), run.register(S1))
        })
    };
    let expected = sums(|| polling_guest(immediate(SW, 0, 0, 0)), None);
    assert!(expected[2].1 > 1_000, "{expected:?}");
    assert!(expected[2].0 > 100 * expected[2].1, "{expected:?}");
    for request in [None, Some(97)] {
        assert_eq!(
            sums(|| polling_guest(immediate(LW, 0, 1, 0)), request),
            expected
        );
    }
}

/// The same for the CPU's waits for a word in RDRAM. Requests of one
/// instruction leave no lap to pass, and neither does a store in each.
#[test]
fn passing_the_laps_of_a_cpu_wait_changes_nothing() {
    let run = |guest, request, until: [u64; 4]| {
        let mut run = Run::new(Host {
            guest,
            request,
            ..Host::default()
        });
        until.map(|at| {
            run.run_until(GuestTime::from_ticks(at));
            let sums = [S0, S1, S4].map(|register| run.register(register));
            (sums, run.machine.state_digest())
        })
    };
    let times = [4_500_000, 5_000_001, 5_500_002, 6_000_003];
    let expected = run(|| flag_guest(0), Some(1), times);
    let [_, passes, interrupts] = expected[3].0;
    assert!(passes > 500 && interrupts >= passes, "{:?}", expected[3].0);
    for request in [None, Some(97)] {
        assert!(run(|| flag_guest(0), request, times) == expected);
    }
    // The scratch word that it stores is part of the digest.
    let stores = run(|| flag_guest(immediate(SW, T4, 0, 0x80)), None, times);
    assert_eq!(stores.map(|at| at.0), expected.map(|at| at.0));
}

/// The same for rounds in which a thread yields to itself, and for rounds that
/// look alike but in which one thing differs. Requests of one instruction
/// leave no round to pass.
#[test]
fn passing_the_rounds_of_a_yielding_thread_changes_nothing() {
    const T7: u32 = 15;
    let count = |read: u32, write: u32| {
        vec![
            read,
            immediate(ADDIU, T7, T7, 1),
            write,
            immediate(ADDIU, 0, T7, 0),
        ]
    };
    const SLTIU: u32 = 11;
    const SLOT: u32 = 0x200;
    const OTHER_PAGE: u32 = 0x1300;
    const FAR_CALL: u32 = 3 << 26 | FAR_STEP >> 2 & 0x03ff_ffff;
    let rounds: [(&str, Vec<u32>); 25] = [
        ("nothing more", vec![]),
        (
            "a running RSP",
            vec![
                immediate(LUI, 0, T7, 0xa010),
                immediate(LW, T7, T7, 0x240),
                immediate(ANDI, T7, T7, 0x400),
                addu(S2, S2, T7),
                immediate(ADDIU, 0, T7, 0),
            ],
        ),
        ("an RSP that stops", vec![]),
        (
            // It sends into the line before.
            "a running RSP beside a word that each round reads",
            vec![
                immediate(LUI, 0, T7, 0xa010),
                immediate(LW, T7, T7, 0x250),
                immediate(ADDIU, 0, T7, 0),
            ],
        ),
        ("a running RSP that changes code", vec![FAR_CALL, 0]),
        (
            // The function moves EPC or Status, and only that has bit 29.
            "a running RSP that changes the only word of a line, an exact step",
            vec![
                FAR_CALL + 7,
                0,
                T7 << 16 | T7 << 11 | 29 << 6 | 2, // srl
                immediate(ANDI, T7, T7, 1),
                addu(S2, S2, T7),
                immediate(ADDIU, 0, T7, 0),
            ],
        ),
        (
            // Create Dirty Exclusive, then Hit Invalidate.
            "a running RSP that changes a line that each round creates and drops",
            vec![
                immediate(LUI, 0, T7, 0x8012),
                immediate(CACHE, T7, 0x0d, 0x240),
                immediate(LW, T7, T7, 0x244),
                immediate(ANDI, T7, T7, 0x400),
                addu(S2, S2, T7),
                immediate(LUI, 0, T7, 0x8012),
                immediate(CACHE, T7, 0x11, 0x240),
                immediate(ADDIU, 0, T7, 0),
            ],
        ),
        (
            // Each switch opens and closes the CPU's gate for its interrupts.
            "sound beside a bank and an RSP that reads the RDP's clock",
            [
                vec![immediate(ORI, T0, T0, 0x400), immediate(ADDIU, 0, T7, 4)],
                delay(T7).to_vec(),
            ]
            .concat(),
        ),
        (
            "a running RSP that draws over a word",
            vec![
                immediate(LUI, 0, T7, 0x8020),
                immediate(LW, T7, T7, 0x40),
                immediate(ANDI, T7, T7, 0x400),
                addu(S2, S2, T7),
                immediate(ADDIU, 0, T7, 0),
            ],
        ),
        ("a step in the bank of the picture", vec![FAR_CALL, 0]),
        ("sound beside a picture in a bank of its own", vec![]),
        (
            "sound beside such a bank and two stores to MI's mask",
            [
                vec![immediate(SW, T5, ZERO, 0xc), immediate(ADDIU, 0, T7, 30)],
                delay(T7).to_vec(),
            ]
            .concat(),
        ),
        (
            "sound from a word that each round sets and clears",
            vec![
                immediate(ADDIU, 0, T7, 1),
                immediate(SW, T4, T7, MASK),
                immediate(ADDIU, 0, T7, 0),
            ],
        ),
        ("a count in a register", vec![immediate(ADDIU, S2, S2, 1)]),
        (
            "a count in memory",
            count(immediate(LW, T4, T7, SLOT), immediate(SW, T4, T7, SLOT)),
        ),
        (
            // Each count stops, or the engine would soon give up on rounds.
            "a count in another page that starts after one in this page",
            vec![
                immediate(LW, T4, T7, SLOT),
                immediate(SLTIU, T7, T2, 2),
                addu(T7, T7, T2),
                immediate(SW, T4, T7, SLOT),
                immediate(BNE, T2, 0, 5),
                immediate(LW, T4, T7, OTHER_PAGE),
                immediate(SLTIU, T7, T2, 5),
                addu(T7, T7, T2),
                immediate(SW, T4, T7, OTHER_PAGE),
                0,
                immediate(ADDIU, 0, T2, 0),
                immediate(ADDIU, 0, T7, 0),
            ],
        ),
        // mflo, mtlo; mfc1, mtc1
        ("a count in LO", count(T7 << 11 | 0x12, T7 << 21 | 0x13)),
        ("a count in FPR 2", count(0x440f_1000, 0x448f_1000)),
        (
            "a count in Status",
            vec![
                immediate(ADDIU, T0, T7, 0x100),
                immediate(ANDI, T7, T7, 0x300),
                immediate(LUI, 0, T0, 0x2000),
                immediate(ORI, T0, T0, 0x8001),
                addu(T0, T0, T7),
                immediate(ADDIU, 0, T7, 0),
            ],
        ),
        (
            "an MI mask that changes to and fro",
            vec![
                // Set it if it is clear, and clear it if it is set.
                immediate(LW, T5, T7, 0xc),
                immediate(ANDI, T7, T7, 1),
                immediate(14, T7, T7, 1), // xori
                immediate(ADDIU, T7, T7, 1),
                immediate(SW, T4, T7, MASK),
                immediate(ADDIU, 0, T7, 0),
            ],
        ),
        (
            "COUNT",
            vec![
                mfc0(T7, COUNT),
                immediate(ANDI, T7, T7, 0x200),
                addu(S2, S2, T7),
                immediate(ADDIU, 0, T7, 0),
            ],
        ),
        (
            "the line that the VI is at",
            vec![
                immediate(LUI, 0, T7, 0xa440),
                immediate(LW, T7, T7, 0x10),
                immediate(ANDI, T7, T7, 8),
                addu(S2, S2, T7),
                immediate(ADDIU, 0, T7, 0),
            ],
        ),
        (
            "lines that replace each other beside drawing",
            vec![immediate(LW, T4, T7, 0x2000), immediate(LW, T4, T7, 0x4000)],
        ),
        (
            "a longer round",
            [vec![immediate(ADDIU, 0, T7, 90)], delay(T7).to_vec()].concat(),
        ),
        (
            "a much longer round",
            [vec![immediate(ADDIU, 0, T7, 500)], delay(T7).to_vec()].concat(),
        ),
    ];
    std::thread::scope(|scope| {
        for (name, in_round) in &rounds {
            scope.spawn(move || {
                let (mut before, mut in_pass) = (Vec::new(), Vec::new());
                match *name {
                    name if name.starts_with("a running RSP") => {
                        // The word at DMEM 4 says what the RSP sends or draws.
                        // It takes the one of two by turns.
                        let other = |difference| {
                            [
                                immediate(LW, 0, 3, 4),
                                immediate(14, 3, 3, difference), // xori
                                immediate(SW, 0, 3, 4),
                            ]
                        };
                        let first = |before: &mut _, start, words: &[u32], task: &[u32]| {
                            put(before, 0xa400, 4, &[start]);
                            put(before, 0xa400, 0x10, words);
                            put(before, 0xa400, 0x1014, task);
                        };
                        if name.contains("changes") {
                            let (high, at, slots) = if name.contains("only") {
                                put(&mut before, FAR_STEP >> 16, 0x20, &[JR_RA, 0]);
                                let moves = [0, mfc0(T7, EPC), 0, mfc0(T7, STATUS)];
                                (FAR_STEP >> 16, 0x18, moves)
                            } else if name.contains("creates") {
                                (0x8012, 0x240, [0, 0, 0, 0x400])
                            } else {
                                // The delay slot at `FAR_STEP`: as it was, or
                                // one that counts.
                                let counts = immediate(ADDIU, S2, S2, 1);
                                let slots = [immediate(ADDIU, 0, T7, 0), 0, counts, 0];
                                (FAR_STEP >> 16, 8, slots)
                            };
                            put(&mut before, high, at, &slots[..2]);
                            // Its line leaves the data cache again.
                            before.push(immediate(LW, T0, T1, 0x2000 + at));
                            let send = [
                                mtc0(3, 0),
                                immediate(LUI, 0, 2, high & 0x1fff),
                                immediate(ORI, 2, 2, at),
                                mtc0(2, 1),
                                immediate(ADDIU, 0, 2, 7),
                                mtc0(2, 3),
                                2 << 26,
                                0,
                            ];
                            first(&mut before, 0x10, &slots, &[&other(8)[..], &send].concat());
                        } else if name.contains("draws") {
                            let draw = [
                                mtc0(3, 8),
                                immediate(ADDIU, 3, 3, 0x40),
                                mtc0(3, 9),
                                2 << 26,
                                0,
                            ];
                            let task = [&other(0x40)[..], &draw].concat();
                            first(&mut before, 0x11_0000, &[], &task);
                            let mut dark = FILL;
                            dark[4][1] = 0x1234_5278;
                            put(&mut before, 0x8011, 0, FILL.as_flattened());
                            put(&mut before, 0x8011, 0x40, dark.as_flattened());
                        }
                        put(&mut in_pass, 0xa404, 0x10, &[1]);
                    }
                    "an RSP that stops" => {
                        // Another page for each wait, which only the record of
                        // written pages remembers.
                        in_pass.extend([
                            immediate(ANDI, S1, T7, 0x3f),
                            T7 << 16 | T7 << 11 | 12 << 6, // sll
                            addu(T7, T7, T4),
                            immediate(SW, T7, 0, 0x2000),
                        ]);
                        // It sends sooner, then runs BREAK before the jump.
                        put(&mut in_pass, 0xa400, 0x1008, &[immediate(ANDI, 1, 2, 0x3f)]);
                        put(&mut in_pass, 0xa400, 0x102c, &[0xd, 2 << 26, 0]);
                        put(&mut in_pass, 0xa404, 0x10, &[1]);
                    }
                    name if name.starts_with("sound") => {
                        // About 44 kHz, from a page that no round writes or
                        // around the word at `MASK`.
                        let buffer = if name.contains("beside") {
                            [0x13_0000, 0x3000]
                        } else {
                            [0x10_01f8, 0x18]
                        };
                        put(&mut in_pass, 0xa450, 8, &[1]);
                        put(&mut in_pass, 0xa450, 0x10, &[1103, 15]);
                        put(&mut in_pass, 0xa450, 0, &buffer);
                        if name.contains("clock") {
                            // Reads it many times, then waits.
                            let task = [
                                immediate(ADDIU, 0, 4, 144),
                                mfc0(6, 12),
                                immediate(ADDIU, 4, 4, 0xffff),
                                immediate(BNE, 4, 0, 0xfffd),
                                0,
                                immediate(ADDIU, 0, 4, 468),
                                immediate(ADDIU, 4, 4, 0xffff),
                                immediate(BNE, 4, 0, 0xfffe),
                                0,
                                2 << 26,
                                0,
                            ];
                            put(&mut before, 0xa400, 0x1000, &task);
                            // MI lets the interrupt of the SP in.
                            put(&mut in_pass, 0xa430, 0xc, &[2]);
                            put(&mut in_pass, 0xa404, 0x10, &[1]);
                        }
                    }
                    "lines that replace each other beside drawing" => {
                        put(&mut in_pass, 0x8011, 0, FILL.as_flattened());
                        put(&mut in_pass, 0xa410, 0, &[0x11_0000, 0x11_0040]);
                    }
                    _ => {}
                }
                // Else in the bank of all the code.
                let picture = if name.contains("bank") {
                    0x20_0000
                } else {
                    0x4_0000
                };
                // Wrong rounds rarely leave a trace there.
                let requests = if name.contains("clock") { 900 } else { 240 };
                let words = yielding_guest(&before, &in_pass, in_round, picture);
                let run = |request: Option<u64>| {
                    let mut run = Run {
                        machine: fast_machine(&words),
                        host: Host::default(),
                        color: 0x1234_5678,
                        pauses: 0,
                    };
                    assert!(run.machine.set_rdp_output(RdpOutput::Host));
                    run.machine.set_rdp_deferral(name.contains("draws"));
                    let mut seen = Vec::new();
                    for index in 0..requests {
                        // To a guest time, or by a number of instructions.
                        let mut left = 3001 + index * 7;
                        let at = run.machine.observe_cpu().time.ticks() + 8009;
                        let event_at = (index % 4 == 0).then_some(GuestTime::from_ticks(at));
                        loop {
                            let budget = if event_at.is_some() { u64::MAX } else { left };
                            let report = run.machine.run(RunRequest {
                                stop_at: None,
                                instruction_budget: budget.min(request.unwrap_or(u64::MAX)),
                                event_at,
                            });
                            left = left.saturating_sub(report.retired);
                            match report.exit {
                                ExecutionExit::EventDue { .. } => break,
                                ExecutionExit::RdpOutputPending => run.draw(),
                                ExecutionExit::BudgetExhausted
                                | ExecutionExit::InterruptDelivered => {}
                                exit => panic!("{name}: {exit:?}"),
                            }
                            if left == 0 && event_at.is_none() {
                                break;
                            }
                        }
                        let sums = [S0, S1, S2, S4].map(|at| run.register(at));
                        let sound = format!("{:?}", run.machine.take_audio());
                        let written = run.machine.take_rdram_writes_for_rdp();
                        assert_eq!(written.is_some(), index > 0, "{name}");
                        seen.push((sums, sound, written, run.machine.state_digest()));
                    }
                    seen
                };
                let expected = run(Some(1));
                let [_, waits, _, timers] = expected.last().unwrap().0;
                assert!(waits > 20 && timers > 20, "{name}: {timers}");
                for request in [None, Some(1_009)] {
                    let actual = run(request);
                    let first = expected.iter().zip(&actual).position(|(a, b)| a != b);
                    assert_eq!(first, None, "{name}, {request:?}");
                }
            });
        }
    });
}

/// What waits to be drawn changes while the guest runs: a second list joins the
/// first, the host takes one to draw it meanwhile, or a snapshot from another
/// time comes back.
#[test]
fn the_guest_sees_each_picture_that_waits_to_be_drawn() {
    #[derive(Clone, Copy, PartialEq)]
    enum Way {
        AtOnce,
        Later,
        Sent,
        Restored,
    }
    // The bytes of each fill, with where they go.
    fn fills(list: &RdpCapture) -> Vec<(u32, Vec<u8>)> {
        let (mut color, mut image, mut fills) = (0, 0, Vec::new());
        for command in list.commands.iter() {
            match command[0] >> 24 & 0x3f {
                0x3f => image = command[1],
                0x37 => color = command[1],
                0x36 => fills.push((image, color.to_be_bytes().repeat(768))),
                _ => {}
            }
        }
        fills
    }
    fn finish(machine: &mut Machine, fills: &[(u32, Vec<u8>)]) {
        let writes: Vec<_> = fills
            .iter()
            .map(|(address, bytes)| RdpWrite {
                address: *address,
                bytes,
            })
            .collect();
        let completion = RdpCompletion {
            writes: &writes,
            hidden: &[],
            tmem: None,
        };
        machine.finish_rdp_submission(completion).unwrap();
    }
    let sums = |way: Way| {
        let mut machine = fast_machine(&two_pictures_guest());
        assert!(machine.set_rdp_output(RdpOutput::Host));
        machine.set_rdp_deferral(way != Way::AtOnce);
        let (mut sent, mut kept) = (None, None);
        let (mut waited, mut used) = (0, 0);
        let end = 8_000_000;
        for step in 1.. {
            // Not in step with the passes.
            let at = machine.observe_cpu().time.ticks() + 1_009;
            if at > end {
                break;
            }
            loop {
                let report = machine.run(RunRequest {
                    stop_at: None,
                    instruction_budget: u64::MAX,
                    event_at: Some(GuestTime::from_ticks(at)),
                });
                match report.exit {
                    ExecutionExit::EventDue { .. } => break,
                    ExecutionExit::RdpOutputPending => {
                        let fills = sent
                            .take()
                            .unwrap_or_else(|| fills(&machine.take_rdp_commands().unwrap()));
                        finish(&mut machine, &fills);
                    }
                    exit => panic!("{exit:?}"),
                }
            }
            if machine.rdp_output_deferred() {
                waited += 1;
            }
            match way {
                Way::Sent if step % 3 == 0 => {
                    if let Some(fills) = sent.take() {
                        finish(&mut machine, &fills);
                    } else if let Some(list) = machine.send_rdp_output() {
                        sent = Some(fills(&list));
                        used += 1;
                    }
                }
                Way::Restored if machine.rdp_output_deferred() => {
                    if kept.is_none() {
                        kept = Some((step, machine.snapshot()));
                    } else if kept.as_ref().is_some_and(|(at, _)| step > at + 6) {
                        machine.restore(&kept.take().unwrap().1);
                        used += 1;
                        if used == 40 {
                            break;
                        }
                    }
                }
                _ => {}
            }
        }
        let register = |at: u32| machine.observe_cpu().register(at as u8).unwrap();
        (register(S1), register(S2), waited, used)
    };
    // Each pass reads the fill's color twice.
    let expected = |passes: u64| (2 * 0x1234_5678 * passes) as u32;
    for way in [Way::AtOnce, Way::Later, Way::Sent, Way::Restored] {
        let (passes, sum, waited, used) = sums(way);
        assert_eq!(waited > 200, way != Way::AtOnce, "{waited}");
        assert_eq!(
            used >= 40,
            matches!(way, Way::Sent | Way::Restored),
            "{used}"
        );
        // The last pass may be under way.
        let read = (sum as u32).wrapping_sub(expected(passes - 1));
        assert!(
            [0, 0x1234_5678, 2 * 0x1234_5678].contains(&read),
            "{read:x}"
        );
    }
}

/// The RDP's work can be overdue when the RSP must wait for the host to draw.
/// The state is whole there too.
#[test]
fn a_snapshot_at_a_pause_after_the_end_of_a_fill_goes_on() {
    let digest = |defer, restore_every| {
        let mut run = Run::new(Host {
            guest: overdue_guest,
            defer,
            restore_every,
            ..Host::default()
        });
        run.run_until(GuestTime::from_ticks(4_200_000));
        assert!(run.pauses > 10, "{} drawing pauses", run.pauses);
        // Every pass but the last, which may be under way, copied the fill.
        let (passes, sum) = (run.register(S1) as u32, run.register(S2) as u32);
        let after = |passes: u32| passes.wrapping_mul(0x1234_5678);
        assert!([after(passes), after(passes - 1)].contains(&sum));
        run.machine.state_digest()
    };
    let expected = digest(false, None);
    assert_eq!(digest(true, None), expected);
    assert_eq!(digest(true, Some(1)), expected);
}

/// What the CPU's line fills take from the RDP does not depend on whether the
/// host looks while the CPU waits.
#[test]
fn an_event_within_a_wait_changes_nothing() {
    let end = 8_000_000;
    let sums = |every: u64| {
        let mut run = Run::new(Host {
            guest: idle_guest,
            ..Host::default()
        });
        for at in (4_000_000..=end).step_by(every as usize) {
            run.run_until(GuestTime::from_ticks(at));
        }
        run.run_until(GuestTime::from_ticks(end));
        assert!(run.register(S4) > 200, "{} fills", run.register(S4));
        [S0, S1, S4].map(|register| run.register(register))
    };
    assert_eq!(sums(1009), sums(end));
}

#[test]
fn an_interrupt_comes_before_the_device_access_that_finds_it() {
    let mut run = Run::new(Host {
        guest: signal_guest,
        ..Host::default()
    });
    run.run_until(GuestTime::from_ticks(12_000_000));
    let (missed, interrupts) = (run.register(S3), run.register(S4));
    assert!(interrupts > 500, "{interrupts} interrupts");
    assert_eq!(missed, 0, "of {interrupts}");
}

/// Code costs the same however slices and requests divide it.
#[test]
fn an_instruction_takes_one_tick() {
    for request in [None, Some(1), Some(7)] {
        let mut run = Run::new(Host {
            guest: list_guest,
            request,
            ..Host::default()
        });
        let (ticks, passes) = run.passes(4_000_000);
        // A pass is six instructions that do not wait for one another, and
        // each end can be within a pass.
        assert!(
            ticks.abs_diff(6 * passes) <= 11,
            "{ticks} in {passes} passes"
        );
    }
}

/// The mean Count that an RSP task of `turns` turns, of three words each,
/// takes until the CPU knows of its end.
fn task_count(turns: u32, waits_for_interrupt: bool) -> f64 {
    let words = task_guest(turns, waits_for_interrupt);
    let mut machine = fast_machine(&words);
    while machine.observe_cpu().time.ticks() < 12_000_000 {
        machine.run(RunRequest {
            stop_at: None,
            instruction_budget: 100_000,
            event_at: None,
        });
    }
    let register = |index| machine.observe_cpu().register(index as u8).unwrap() as f64;
    assert!(register(S1) > 50.0, "{} tasks", register(S1));
    register(S0) / register(S1)
}

/// Count goes up every second tick.
#[test]
fn an_rsp_word_takes_one_and_a_half_ticks() {
    let taken = task_count(3_000, false) - task_count(1_000, false);
    let words = 3.0 * 2_000.0;
    assert!((taken - words * 1.5 / 2.0).abs() < 10.0, "{taken}");
}

/// A CPU that runs ordinary code learns of the RSP's interrupt at the end of a
/// slice of 3,072 ticks, unless a video line ends one earlier.
#[test]
fn an_interrupt_of_the_rsp_comes_at_most_a_slice_late() {
    let (seen, taken) = (task_count(100, true), task_count(100, false));
    assert!(seen - taken < 3_072.0 / 2.0, "{seen} after {taken}");
    // Not at once either, or this shows nothing.
    assert!(seen > 3.0 * taken, "{seen} after {taken}");
}

/// The VR4300's instruction cache is direct mapped, with 16 KiB in lines of 32
/// bytes. A call between two places 16 KiB apart fills both lines each pass,
/// at 44 ticks each. One line further on, it fills none.
#[test]
fn a_call_that_shares_a_cache_line_index_pays_for_two_fills() {
    let pass_ticks = |distance: usize, request| {
        let mut run = Run::new(Host {
            guest: if distance == 0x4000 {
                || calling_guest(0x4000)
            } else {
                || calling_guest(0x4020)
            },
            request,
            ..Host::default()
        });
        let (ticks, passes) = run.passes(8_000_000);
        ticks as f64 / passes as f64
    };
    for request in [None, Some(1), Some(7)] {
        // Six instructions: a call, a return and a jump, each with its slot.
        let (shared, apart) = (pass_ticks(0x4000, request), pass_ticks(0x4020, request));
        assert!((apart - 6.0).abs() < 0.03, "{apart} at request {request:?}");
        assert!(
            (shared - 6.0 - 2.0 * 44.0).abs() < 0.1,
            "{shared} at request {request:?}"
        );
    }
}

/// The data cache is direct mapped, with 8 KiB in lines of 16 bytes.
#[test]
fn data_that_shares_a_cache_line_index_pays_for_its_fills() {
    let pass_ticks = |distance, invalidates| {
        let mut run = Run::new(Host {
            guest: match (distance, invalidates) {
                (0x2000, _) => || loading_guest(0x2000, false),
                (_, false) => || loading_guest(0x2010, false),
                (_, true) => || loading_guest(0x2010, true),
            },
            request: Some(7),
            ..Host::default()
        });
        let (ticks, passes) = run.passes(8_000_000);
        ticks as f64 / passes as f64
    };
    for (distance, invalidates, waits) in [
        (0x2010, false, 0.0),
        (0x2000, false, 2.0 * 44.0),
        (0x2010, true, 44.0 + 6.0),
    ] {
        // Six instructions a pass, 44 ticks for each fill and 6 more for the
        // Hit Invalidate.
        let ticks = pass_ticks(distance, invalidates);
        assert!(
            (ticks - 6.0 - waits).abs() < 0.1,
            "{ticks} at {distance:#x}, {invalidates}"
        );
    }
}

/// With the video output off no field ever starts, so only the budget ends a
/// request for one. A guest that waits for an interrupt must use it up too.
#[test]
fn a_field_request_ends_while_the_guest_waits_with_the_video_output_off() {
    let mut run = Run::new(Host {
        guest: || {
            vec![
                mtc0(ZERO, STATUS),
                // VI_CTRL: no picture.
                immediate(LUI, 0, T0, 0xa440),
                immediate(SW, T0, 0, 0),
                immediate(BEQ, 0, 0, 0xffff),
                0,
            ]
        },
        ..Host::default()
    });
    run.run_until(GuestTime::from_ticks(4_000_000));
    let before = run.machine.observe_cpu().time.ticks();
    let report = run.machine.run_to_field(2_000_000).unwrap();
    assert_eq!(report.exit, ExecutionExit::BudgetExhausted);
    assert_eq!(report.retired, 2_000_000);
    // The wait can go on to the end of a video line.
    let ticks = run.machine.observe_cpu().time.ticks() - before;
    assert!((2_000_000..2_010_000).contains(&ticks), "{ticks} ticks");
}

/// The exact engine takes 16 ticks from the RDP's work for a data cache fill, 8 in
/// Count, with the video output off.
#[test]
fn line_fills_delay_the_drawing_beside_them() {
    let passes = |guest, request| {
        let mut run = Run::new(Host {
            guest,
            request,
            ..Host::default()
        });
        run.run_until(GuestTime::from_ticks(12_000_000));
        let [time, passes, laps] = [S0, S1, S3].map(|register| run.register(register) as f64);
        assert!(passes > 10.0, "{passes} passes");
        (time / passes, laps / passes)
    };
    let (quiet, _) = passes(|| drawing_guest(0), None);
    // 32 lines 1 KiB apart share eight places in the cache.
    let (beside, laps) = passes(|| drawing_guest(1_024), None);
    let (added, owed) = (beside - quiet, 32.0 * 8.0 * laps);
    assert!((added - owed).abs() < 0.1 * owed, "{added} of {owed}");
    assert_eq!(passes(|| drawing_guest(1_024), Some(7)), (beside, laps));
}

/// JustFire measures five cycles for a SYSCALL and six for a load fault, one
/// of them outside what is owed. The exact engine owes nothing for the reserved
/// function 5.
#[test]
fn a_delivered_exception_pays_the_time_it_owes() {
    let pass_ticks = |guest: fn() -> Vec<u32>| {
        let mut run = Run::new(Host {
            guest,
            ..Host::default()
        });
        let (ticks, passes) = run.passes(4_000_000);
        ticks as f64 / passes as f64
    };
    let reserved = pass_ticks(|| fault_guest(5));
    let load = pass_ticks(|| fault_guest(immediate(LW, T0, T1, 1)));
    let syscall = pass_ticks(|| fault_guest(0x0c));
    assert!(
        (load - reserved - 5.0).abs() < 0.1,
        "{load} against {reserved}"
    );
    assert!(
        (syscall - reserved - 4.0).abs() < 0.1,
        "{syscall} against {reserved}"
    );
}

#[test]
fn a_snapshot_within_a_slice_continues_the_same() {
    let new = || fast_machine(&list_guest());
    let step = |machine: &mut Machine, count: u64| {
        let report = machine.run(RunRequest {
            stop_at: None,
            instruction_budget: count,
            event_at: None,
        });
        assert_eq!(report.exit, ExecutionExit::BudgetExhausted);
    };
    let mut machine = new();
    step(&mut machine, 3_000_000);
    assert!(machine.observe_cpu().register(S1 as u8).unwrap() > 1000);
    for index in 0..16 {
        step(&mut machine, 437);
        let mut copy = new();
        copy.restore(&Snapshot::from_bytes(&machine.snapshot_bytes(), &copy).unwrap());
        step(&mut machine, 6000);
        step(&mut copy, 6000);
        assert_eq!(
            machine.state_digest(),
            copy.state_digest(),
            "snapshot {index}"
        );
    }
}

/// The machine's own field loop asks for the rest of a budget after each video
/// line. A burst can pass the budget by a delay slot just as a line is due.
#[test]
fn a_field_request_keeps_to_its_budget() {
    let mut run = Run::new(Host {
        guest: list_guest,
        ..Host::default()
    });
    run.run_until(GuestTime::from_ticks(4_000_000));
    for budget in 300..700 {
        for _ in 0..40 {
            let report = run.machine.run_to_field(budget).unwrap();
            match report.exit {
                ExecutionExit::RdpOutputPending => run.draw(),
                ExecutionExit::BudgetExhausted | ExecutionExit::EventDue { .. } => {}
                exit => panic!("{exit:?}"),
            }
            assert!(
                report.retired <= budget + 1,
                "{} of {budget}",
                report.retired
            );
        }
    }
}

/// A burst refuses a SPECIAL word with a fixed field set. The step that takes
/// over gives the plain word's results, in a loop and in a delay slot.
#[test]
fn a_special_word_with_a_fixed_field_set_runs_as_the_plain_one_on_both_engines() {
    const SHIFT: u32 = 31 << 6;
    let finish = |fixed: u32, start: fn(&[u32]) -> Machine| {
        let words = [
            0x3c08_8000, // lui t0, 0x8000
            0x240a_0190, // addiu t2, zero, 400
            0x240b_9234, // addiu t3, zero, -28108
            0xad0b_2010, // sw t3, 0x2010(t0)
            // loop: consume a load at once, then shift in the delay slot
            0x8d0c_2010,         // lw t4, 0x2010(t0)
            0x014c_6816 | fixed, // dsrlv t5, t4, t2
            0x016d_5826 | fixed, // xor t3, t3, t5
            0x254a_ffff,         // addiu t2, t2, -1
            0x1540_fffb,         // bne t2, zero, loop
            0x01cb_7021 | fixed, // addu t6, t6, t3
            0,
        ];
        let mut machine = start(&words);
        let budget = 4 + 400 * 6;
        let report = machine.run(RunRequest {
            stop_at: None,
            event_at: None,
            instruction_budget: budget,
        });
        assert_eq!(
            (report.exit, report.retired),
            (ExecutionExit::BudgetExhausted, budget)
        );
        machine.observe_cpu()
    };
    let exact = finish(0, exact_machine);
    assert_eq!(exact.register(10), Some(0));
    assert_ne!(exact.register(14), Some(0));
    let set = finish(SHIFT, exact_machine);
    assert_eq!((set.registers(), set.time), (exact.registers(), exact.time));
    for fixed in [0, SHIFT] {
        assert_eq!(finish(fixed, fast_machine).registers(), exact.registers());
    }
}

/// An aligned address must not turn a secondary cache selector into a NOP.
#[test]
fn unsupported_cache_stays_at_the_faulting_word_on_both_engines() {
    const WORD: u32 = 0xbd12_0000;
    let request = |instruction_budget| RunRequest {
        stop_at: None,
        event_at: None,
        instruction_budget,
    };
    // Let the previous CACHE stall finish, with a NOP or a taken branch.
    for previous in [0, 0x1000_0002] {
        let words = [
            0x4080_6000, // mtc0 zero, Status
            0x3c08_8000, // lui t0, 0x8000
            0x3508_2010, // ori t0, t0, 0x2010
            0xbd11_0000, // cache Hit Invalidate D, 0(t0)
            previous,
            WORD,
            0,
            0,
        ];
        for engine in [Engine::Exact, Engine::Fast] {
            let mut machine = exact_machine(&words);
            machine.set_engine(engine);
            let first = machine.run(request(5));
            assert_eq!(
                (first.exit, first.retired),
                (ExecutionExit::BudgetExhausted, 5)
            );
            assert_eq!(machine.engine(), engine);
            let before = machine.observe_cpu();
            assert_eq!(before.register(8), Some(0xffff_ffff_8000_2010));
            assert_eq!(before.pc.0, 0xffff_ffff_8001_0014);
            assert_eq!(before.delay_slot.is_some(), previous != 0);
            let next = machine.run(request(1));
            assert_eq!(
                (next.exit, next.retired),
                (ExecutionExit::UnsupportedInstruction { word: WORD }, 0),
                "{engine:?}"
            );
            assert_eq!(machine.observe_cpu(), before);
        }
    }
}

/// Words that start each guest below: T0 is a line through KSEG0, T2 the same
/// through KSEG1, T3 its physical address and T4 the SP registers.
fn bases() -> Vec<u32> {
    vec![
        immediate(LUI, ZERO, T0, 0x8030),
        immediate(LUI, ZERO, T2, 0xa030),
        immediate(LUI, ZERO, T3, 0x0030),
        immediate(LUI, ZERO, T4, 0xa404),
    ]
}

fn store(base: u32, offset: u32, value: u32) -> [u32; 2] {
    [
        immediate(ORI, ZERO, T1, value),
        immediate(SW, base, T1, offset),
    ]
}

const FROM_RDRAM: u32 = 8;
const TO_RDRAM: u32 = 0x0c;

/// SP DMA between T3 and an offset in DMEM, and a wait for its end.
fn copy(direction: u32, dmem: u32, length: u32) -> [u32; 9] {
    [
        immediate(ORI, ZERO, T1, dmem),
        immediate(SW, T4, T1, 0),
        immediate(SW, T4, T3, 4),
        immediate(LUI, ZERO, T1, length >> 16),
        immediate(ORI, T1, T1, length),
        immediate(SW, T4, T1, direction),
        immediate(LW, T4, T1, 0x18),
        immediate(BNE, T1, ZERO, 0xfffe),
        0,
    ]
}

/// Start a transfer of 64 bytes at T3 with the register block at `high`, and
/// wait until its status has none of `busy`.
fn device_copy(high: u32, words: &[(u32, u32, u32)], status: u32, busy: u32) -> Vec<u32> {
    let mut code = vec![immediate(LUI, ZERO, T5, high), immediate(SW, T5, T3, 0)];
    for &(offset, upper, lower) in words {
        code.extend([
            immediate(LUI, ZERO, T1, upper),
            immediate(ORI, T1, T1, lower),
            immediate(SW, T5, T1, offset),
        ]);
    }
    code.extend([
        immediate(LW, T5, T1, status),
        immediate(ANDI, T1, T1, busy),
        immediate(BNE, T1, ZERO, 0xfffd),
        0,
    ]);
    code
}

/// The VR4300's data cache is not coherent with the devices. A game can
/// rebuild a buffer while the RSP reads it, and the new words must not arrive
/// early. The expected words follow from the write-back rules in the VR4300
/// manual's chapter 11.
#[test]
fn sp_dma_reads_what_the_data_cache_has_not_written_back() {
    const CACHE: u32 = 0x2f;
    const INDEX_LOAD_TAG: u32 = 0x05;
    const HIT_INVALIDATE: u32 = 0x11;
    const HIT_WRITEBACK: u32 = 0x19;
    let new = || store(T0, 0, 0x222).to_vec();
    // What the guest does after an uncached store of 0x111, the offset in DMEM
    // that it reads after a copy from RDRAM, and the word there.
    let cases: Vec<(&str, Vec<u32>, u32, u32)> = vec![
        ("an uncached store", vec![], 0, 0x111),
        ("a cached store", new(), 0, 0x111),
        (
            "a write-back",
            [new(), vec![immediate(CACHE, T0, HIT_WRITEBACK, 0)]].concat(),
            0,
            0x222,
        ),
        (
            // Some games write back every line that Index Load Tag finds.
            "a write-back by the line's tag",
            [
                new(),
                vec![
                    immediate(LUI, ZERO, T5, 0x8000),
                    immediate(CACHE, T5, INDEX_LOAD_TAG, 0),
                    mfc0(T1, 28),
                    // T1 = T1 >> 8 << 12 | T5
                    T1 << 16 | T1 << 11 | 8 << 6 | 2,
                    T1 << 16 | T1 << 11 | 12 << 6,
                    T1 << 21 | T5 << 16 | T1 << 11 | 0x25,
                    immediate(CACHE, T1, HIT_WRITEBACK, 0),
                ],
            ]
            .concat(),
            0,
            0x222,
        ),
        (
            "a load 8 KiB away",
            [new(), vec![immediate(LW, T0, T1, 0x2000)]].concat(),
            0,
            0x222,
        ),
        (
            "an uncached store over the line",
            [new(), store(T2, 0, 0x333).to_vec()].concat(),
            0,
            0x333,
        ),
        (
            "SP DMA over the line",
            [
                vec![immediate(LUI, ZERO, T5, 0xa400)],
                store(T5, 0x20, 0x444).to_vec(),
                new(),
                copy(TO_RDRAM, 0x20, 7).to_vec(),
            ]
            .concat(),
            0,
            0x444,
        ),
        (
            "PI DMA over the line",
            // The boot code's first word.
            [
                new(),
                device_copy(0xa460, &[(4, 0x1000, 0), (0x0c, 0, 63)], 0x10, 3),
            ]
            .concat(),
            0,
            0x8037_1240,
        ),
        (
            "SI DMA over the line",
            // PIF RAM gives back what it was sent.
            [
                store(T2, 0, 0x999).to_vec(),
                device_copy(0xa480, &[(0x10, 0x1fc0, 0x7c0)], 0x18, 3),
                store(T2, 0, 0x111).to_vec(),
                new(),
                device_copy(0xa480, &[(4, 0x1fc0, 0x7c0)], 0x18, 3),
            ]
            .concat(),
            0,
            0x999,
        ),
        (
            "MI Repeat over the line",
            [
                new(),
                vec![immediate(LUI, ZERO, T5, 0xa430)],
                // Repeat 16 bytes.
                store(T5, 0, 0x10f).to_vec(),
                store(T2, 0, 0x555).to_vec(),
            ]
            .concat(),
            0,
            0x555,
        ),
        (
            "a row 8 KiB away",
            [
                store(T2, 0x2000, 0x666).to_vec(),
                store(T0, 0x2000, 0x777).to_vec(),
                // Rows of 8 bytes, 4 KiB apart.
                copy(FROM_RDRAM, 0, 0xff80_2007).to_vec(),
            ]
            .concat(),
            0x10,
            0x666,
        ),
        (
            "a store through KSEG0 without the cache",
            [
                vec![
                    mfc0(T5, 16),
                    immediate(ORI, ZERO, T1, 7),
                    T5 << 21 | T1 << 16 | T5 << 11 | 0x25,
                ],
                vec![immediate(14, T5, T5, 5), mtc0(T5, 16), 0, 0, 0, 0],
                new(),
            ]
            .concat(),
            0,
            0x222,
        ),
    ];
    let run = |machine: &mut Machine, instruction_budget| {
        let report = machine.run(RunRequest {
            stop_at: None,
            instruction_budget,
            event_at: None,
        });
        assert_eq!(report.exit, ExecutionExit::BudgetExhausted);
    };
    for (name, before, offset, expected) in cases {
        let mut words = bases();
        words.extend(store(T2, 0, 0x111));
        words.extend(before);
        if offset == 0 {
            words.extend(copy(FROM_RDRAM, 0, 7));
        }
        words.extend([
            immediate(LUI, ZERO, T1, 0xa400),
            immediate(LW, T1, S0, offset),
            0x1000_ffff,
            0,
        ]);
        let read = |machine: &Machine| machine.observe_cpu().register(S0 as u8).unwrap() as u32;
        let mut exact = exact_machine(&words);
        run(&mut exact, 20_000);
        assert_eq!(read(&exact), expected, "{name}, exact");
        let mut fast = fast_machine(&words);
        run(&mut fast, 20_000);
        assert_eq!(fast.engine(), Engine::Fast);
        assert_eq!(read(&fast), expected, "{name}, fast");
        // The kept words are part of a snapshot.
        let [stayed, moved] = [false, true].map(|moves| {
            let mut machine = fast_machine(&words);
            for _ in 0..60 {
                run(&mut machine, 1);
                if moves {
                    let snapshot = machine.snapshot();
                    machine = fast_machine(&words);
                    machine.restore(&snapshot);
                }
            }
            run(&mut machine, 20_000);
            assert_eq!(read(&machine), expected, "{name}, by steps");
            machine.state_digest()
        });
        assert_eq!(stayed, moved, "{name}");
    }
    // Without a write-back, the VR4300 loses the store. This engine doesn't.
    let words = [
        bases(),
        store(T2, 0, 0x111).to_vec(),
        new(),
        vec![
            immediate(CACHE, T0, HIT_INVALIDATE, 0),
            immediate(LW, T0, S0, 0),
            0x1000_ffff,
            0,
        ],
    ]
    .concat();
    for (engine, expected) in [(Engine::Exact, 0x111), (Engine::Fast, 0x222)] {
        let mut machine = exact_machine(&words);
        machine.set_engine(engine);
        run(&mut machine, 20_000);
        assert_eq!(machine.observe_cpu().register(S0 as u8), Some(expected));
    }
}

/// The CPU runs ahead of the RSP, which must not find a word sooner than the
/// CPU let it out of the cache. An RSP loop counts its copies of a line until
/// a new word is in one. The CPU reads that count right after the change, so
/// both engines must find about the same.
#[test]
fn a_running_rsp_does_not_find_the_cpus_stores_early() {
    const CACHE: u32 = 0x2f;
    const HIT_WRITEBACK: u32 = 0x19;
    const LAPS: u32 = 500;
    let cached = || store(T0, 0, 0x222).to_vec();
    // The count at 0, and the count when the word came at 4.
    let rsp = [
        immediate(ORI, ZERO, 1, 0x40),
        immediate(LUI, ZERO, 2, 0x0030),
        immediate(ORI, ZERO, 3, 7),
        immediate(ORI, ZERO, 7, 0x222),
        immediate(ADDIU, 4, 4, 1),
        immediate(SW, ZERO, 4, 0),
        mtc0(1, 0),
        mtc0(2, 1),
        mtc0(3, 2),
        mfc0(5, 6), // SP_DMA_BUSY
        immediate(BNE, 5, ZERO, 0xfffe),
        0,
        immediate(LW, ZERO, 6, 0x40),
        immediate(BNE, 6, 7, 0xfff6),
        0,
        immediate(SW, ZERO, 4, 4),
        0x0d, // BREAK
    ];
    // What happens before the RSP starts, and what lets the word out.
    let cases: Vec<(&str, Vec<u32>, Vec<u32>)> = vec![
        ("an uncached store", vec![], store(T2, 0, 0x222).to_vec()),
        (
            "a write-back",
            cached(),
            vec![immediate(CACHE, T0, HIT_WRITEBACK, 0)],
        ),
        (
            "a load 8 KiB away",
            cached(),
            vec![immediate(LW, T0, T1, 0x2000)],
        ),
        (
            "an uncached store over a changed line",
            store(T0, 8, 0x333).to_vec(),
            store(T2, 0, 0x222).to_vec(),
        ),
        (
            "a store after more than the fast engine can note",
            vec![],
            (1..200)
                .map(|line| immediate(SW, T2, T1, 0x10 * line))
                .chain(store(T2, 0, 0x222))
                .collect(),
        ),
    ];
    let run = |machine: &mut Machine, instruction_budget| {
        let report = machine.run(RunRequest {
            stop_at: None,
            instruction_budget,
            event_at: None,
        });
        assert_eq!(report.exit, ExecutionExit::BudgetExhausted);
    };
    for (name, before, change) in cases {
        let mut words = vec![];
        put(&mut words, 0xa400, 0x1000, &rsp);
        put(&mut words, 0xa400, 0, &[0, 0]);
        put(&mut words, 0xa408, 0, &[0]);
        words.extend(bases());
        words.extend(store(T2, 0, 0x111));
        words.extend(before);
        words.extend([
            immediate(LUI, ZERO, T5, 0xa400),
            immediate(ORI, ZERO, T6, LAPS),
            immediate(ORI, ZERO, T1, 1),
            immediate(SW, T4, T1, 0x10),
        ]);
        words.extend(delay(T6));
        words.extend(change);
        let changed = words.len();
        words.extend([immediate(LW, T5, S1, 0), immediate(ORI, ZERO, T6, LAPS)]);
        words.extend(delay(T6));
        words.extend([immediate(LW, T5, S0, 4), 0x1000_ffff, 0]);
        for start in [exact_machine, fast_machine] {
            let mut machine = start(&words);
            let engine = machine.engine();
            while machine.observe_cpu().pc.0 as u32 != LOAD + 4 * changed as u32 {
                run(&mut machine, 1);
            }
            let mut restored = start(&words);
            restored.restore(&machine.snapshot());
            for machine in [&mut machine, &mut restored] {
                run(machine, 20_000);
            }
            assert_eq!(machine.state_digest(), restored.state_digest(), "{name}");
            let [found, count] =
                [S0, S1].map(|at| machine.observe_cpu().register(at as u8).unwrap());
            assert!(count > 20, "{name}, {engine:?}: {count}");
            assert!(
                (count..=count + 2).contains(&found),
                "{name}, {engine:?}: found at {found}, changed at {count}"
            );
        }
    }
}
