// SPDX-License-Identifier: GPL-3.0-or-later

//! Graphics tasks that a machine hands out, and the second RSP that runs them
//! again. The guest's own drawing commands are what a run must give.

use crate::guests::*;
use pinch64_core::{
    Engine, ExecutionExit, GraphicsTask, GraphicsTaskEvent, GraphicsTaskRunner, GuestTime, Machine,
    RdpCompletion, RdpOutput, RdpWrite, RunRequest,
};
use std::{
    ops::ControlFlow,
    sync::{Arc, Mutex},
};

const LIST: usize = 0x10_0000;
/// The list that the CPU finishes while the task runs, and the word that
/// says so.
const LATE_LIST: usize = 0x10_1000;
const READY: usize = LATE_LIST + 0x20;
const TEXTURE: usize = 0x10_2000;
const TEXTURE_BYTES: usize = 128;
/// Where the task puts the late list.
const LATE_DMEM: usize = 0x200;

const fn sp_mtc0(rt: u32, rd: u32) -> u32 {
    0x4080_0000 | rt << 16 | rd << 11
}

/// Copy `bytes` from RDRAM to DMEM at `at`, whose address stays in r1.
fn load(words: &mut Vec<u32>, at: u32, address: u32, bytes: u32) {
    words.extend([
        immediate(ADDIU, 0, 1, at),
        sp_mtc0(1, 0),
        immediate(LUI, 0, 2, address >> 16),
        immediate(ORI, 2, 2, address),
        sp_mtc0(2, 1),
        immediate(ADDIU, 0, 3, bytes - 1),
        sp_mtc0(3, 2),
        0x4000_0000 | 4 << 16 | 6 << 11, // mfc0 r4, SP_DMA_BUSY
        immediate(BNE, 4, 0, 0xfffe),
        0,
    ]);
}

/// Each pass runs a task of `kind` with two lists over XBUS. The CPU writes
/// the second, and the texture that it loads, after it has started the RSP.
/// S1 counts the passes and gives the first list its color.
fn drawing_tasks(kind: u32) -> Vec<u32> {
    let mut rsp = Vec::new();
    load(&mut rsp, 0x100, LIST as u32, 64);
    rsp.extend([
        immediate(ADDIU, 0, 5, 2),
        sp_mtc0(5, 11), // DPC_STATUS: set XBUS
        sp_mtc0(1, 8),
        immediate(ADDIU, 1, 6, 64),
        sp_mtc0(6, 9),
    ]);
    let wait = rsp.len() as u32;
    load(&mut rsp, LATE_DMEM as u32, LATE_LIST as u32, 40);
    rsp.push(immediate(LW, 0, 7, LATE_DMEM as u32 + 0x20));
    rsp.push(immediate(
        BEQ,
        7,
        0,
        wait.wrapping_sub(rsp.len() as u32 + 1),
    ));
    rsp.extend([
        0,
        sp_mtc0(1, 8),
        immediate(ADDIU, 1, 6, 32),
        sp_mtc0(6, 9),
        0x0d,
        0,
    ]);

    let mut words = vec![mtc0(ZERO, STATUS)];
    let mut first = FILL;
    first[7] = [0x2700_0000, 0];
    put(&mut words, 0xa010, 0, first.as_flattened());
    let late = [
        [0x3d10_001f, TEXTURE as u32],
        [
            0x3300_0000,
            0x0700_0000 | (TEXTURE_BYTES as u32 / 2 - 1) << 12,
        ],
        [0x2700_0000, 0],
        [0x2900_0000, 0],
    ];
    put(&mut words, 0xa010, 0x1000, late.as_flattened());
    put(&mut words, 0xa010, 0x2000, &[7; 32]);
    put(&mut words, 0xa400, 0x1000, &rsp);
    put(&mut words, 0xa400, 0xfc0, &[kind, 0]);
    words.extend((S0..=S4).map(|register| immediate(ADDIU, 0, register, 0)));
    let pass = words.len();
    words.extend([
        immediate(ADDIU, S1, S1, 1),
        immediate(LUI, 0, T5, 0xa010),
        immediate(SW, T5, S1, 0x24),
        immediate(SW, T5, 0, 0x1020),
        immediate(LUI, 0, T4, 0xa404),
        immediate(LUI, 0, T0, 0xa408),
        immediate(SW, T0, 0, 0),
        // Clear halt, broke and interrupt.
        immediate(ADDIU, 0, T3, 0xd),
        immediate(SW, T4, T3, 0x10),
        immediate(ADDIU, 0, T2, 900),
    ]);
    words.extend(delay(T2));
    words.extend([
        immediate(SW, T5, S1, 0x2000),
        immediate(SW, T5, S1, 0x1020),
        // Until the RSP has halted.
        immediate(LW, T4, T2, 0x10),
        immediate(ANDI, T2, T2, 1),
        immediate(BEQ, T2, 0, 0xfffd),
        0,
        immediate(ADDIU, 0, T2, 4000),
    ]);
    words.extend(delay(T2));
    again(&mut words, pass);
    words
}

enum Seen {
    Started(Box<GraphicsTask>),
    Ended([Vec<pinch64_core::RdramBytes>; 2]),
    Abandoned,
}

struct Recorded {
    machine: Machine,
    seen: Arc<Mutex<Vec<Seen>>>,
    /// The words that the RDP got.
    commands: Vec<u32>,
    color: u32,
}

impl Recorded {
    fn new(engine: Engine, kind: u32, defer: bool) -> Self {
        let mut machine = exact_machine(&drawing_tasks(kind));
        machine.set_engine(engine);
        assert!(machine.set_rdp_output(RdpOutput::Host));
        machine.set_rdp_deferral(defer);
        Self {
            machine,
            seen: Arc::default(),
            commands: Vec::new(),
            color: 0,
        }
    }

    fn record(mut self) -> Self {
        let seen = self.seen.clone();
        self.machine.record_graphics_tasks(move |event| {
            seen.lock().unwrap().push(match event {
                GraphicsTaskEvent::Started(task) => Seen::Started(task),
                GraphicsTaskEvent::Ended { loaded, textures } => Seen::Ended([loaded, textures]),
                GraphicsTaskEvent::Abandoned => Seen::Abandoned,
            });
        });
        self
    }

    fn draw(&mut self) {
        // A renderer with its own copy of RDRAM takes the record of writes.
        let _ = self.machine.take_rdram_writes_for_rdp();
        let list = self.machine.take_rdp_commands().unwrap();
        assert!(!list.incomplete);
        let mut fills = Vec::new();
        for command in list.commands.iter() {
            self.commands.extend(command);
            match command[0] >> 24 & 0x3f {
                0x37 => self.color = command[1],
                0x36 => fills.push(self.color.to_be_bytes().repeat(768)),
                _ => {}
            }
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

    fn run_until(&mut self, ticks: u64) {
        loop {
            let exit = self
                .machine
                .run(RunRequest {
                    stop_at: None,
                    instruction_budget: u64::MAX,
                    event_at: Some(GuestTime::from_ticks(ticks)),
                })
                .exit;
            match exit {
                ExecutionExit::EventDue { .. } => break,
                ExecutionExit::RdpOutputPending => self.draw(),
                exit => panic!("{exit:?}"),
            }
        }
        if self.machine.publish_rdp_output() {
            self.draw();
        }
    }

    fn passes(&self) -> u64 {
        self.machine.observe_cpu().register(S1 as u8).unwrap()
    }
}

/// After the guest has booted.
const FROM: u64 = 4_000_000;

fn run(runner: &mut GraphicsTaskRunner, task: &GraphicsTask) -> Option<Vec<u32>> {
    let mut unfinished = false;
    let ran = runner.run(task, |row| {
        // The late list as it was at the start makes the task wait for ever.
        let late = row.start == LATE_DMEM && row.address as usize == LATE_LIST;
        unfinished |= late && row.dmem[LATE_DMEM + 0x20..][..4] == [0; 4];
        if unfinished {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    });
    assert_eq!(ran.is_none(), unfinished);
    let ran = ran?;
    assert!(ran.xbus);
    Some(ran.commands)
}

fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap())
}

#[test]
fn a_task_gives_its_commands_again_once_its_late_list_is_known() {
    for (engine, defer) in [
        (Engine::Fast, true),
        (Engine::Fast, false),
        (Engine::Exact, false),
    ] {
        let mut recorded = Recorded::new(engine, 1, defer).record();
        recorded.run_until(FROM + 400_000);
        let seen = std::mem::take(&mut *recorded.seen.lock().unwrap());
        let mut runner = GraphicsTaskRunner::default();
        let mut commands = Vec::new();
        let (mut task, mut pass) = (None, 0);
        // All tasks are still there, so no copy of RDRAM was used twice.
        for event in seen {
            match event {
                Seen::Started(started) => {
                    pass += 1;
                    let rdram = started.rdram();
                    assert_eq!(word(rdram, LIST + 0x24), pass);
                    assert_eq!(word(rdram, READY), 0);
                    let texture = if pass == 1 { 7 } else { pass - 1 };
                    assert_eq!(word(rdram, TEXTURE), texture);
                    assert_eq!(word(started.dmem(), 0xfc0), 1);
                    assert!(task.replace(started).is_none());
                }
                Seen::Ended([loaded, textures]) => {
                    let mut task = task.take().expect("a task started");
                    assert_eq!(run(&mut runner, &task), None);
                    let late = loaded.last().unwrap();
                    assert_eq!((late.offset, late.bytes.len()), (LATE_LIST, 40));
                    assert_eq!(word(&late.bytes, 0x20), pass);
                    assert_eq!(textures.len(), 1);
                    assert_eq!(textures[0].offset, TEXTURE);
                    assert_eq!(textures[0].bytes.len(), TEXTURE_BYTES + 8);
                    assert_eq!(word(&textures[0].bytes, 0), pass);
                    task.patches = loaded;
                    commands.extend(run(&mut runner, &task).unwrap());
                }
                Seen::Abandoned => panic!("nothing was restored"),
            }
        }
        assert!(pass > 13, "{pass} tasks");
        assert!(recorded.commands.starts_with(&commands));
    }
}

#[test]
fn an_observer_changes_what_a_task_draws() {
    let mut recorded = Recorded::new(Engine::Fast, 1, true).record();
    recorded.run_until(FROM + 100_000);
    let seen = std::mem::take(&mut *recorded.seen.lock().unwrap());
    let [Seen::Started(task), Seen::Ended([loaded, _]), ..] = &seen[..] else {
        panic!("a task starts, then ends");
    };
    let mut runner = GraphicsTaskRunner::default();
    let run = |runner: &mut GraphicsTaskRunner, color: Option<u32>| {
        let ran = runner.run(task, |row| {
            assert_eq!(row.registers[1] as usize, row.start);
            if row.address as usize == LIST {
                assert_eq!((row.start, row.bytes), (0x100, 64));
                if let Some(color) = color {
                    row.dmem[row.start + 0x24..][..4].copy_from_slice(&color.to_be_bytes());
                }
            } else {
                row.dmem[row.start..][..row.bytes].copy_from_slice(&loaded.last().unwrap().bytes);
            }
            ControlFlow::Continue(())
        });
        ran.unwrap().commands
    };
    let mut expected = run(&mut runner, None);
    assert_eq!(expected[..], recorded.commands[..expected.len()]);
    assert_eq!(expected[9], 1);
    expected[9] = 0xff00_ff00;
    assert_eq!(run(&mut runner, Some(0xff00_ff00)), expected);
}

/// The record is no guest state, and work of another kind is none of its.
#[test]
fn recording_changes_nothing_that_the_guest_can_notice() {
    for engine in [Engine::Fast, Engine::Exact] {
        for kind in [1, 2] {
            let mut digests = [Vec::new(), Vec::new()];
            for (on, digests) in [false, true].into_iter().zip(&mut digests) {
                let mut recorded = Recorded::new(engine, kind, engine == Engine::Fast);
                if on {
                    recorded = recorded.record();
                }
                for step in 1..=4 {
                    recorded.run_until(FROM + step * 30_011);
                    #[cfg(feature = "native-rsp")]
                    recorded.machine.finish_rsp_compilations();
                    digests.push(recorded.machine.state_digest());
                }
                let tasks = recorded.seen.lock().unwrap().len() as u64;
                assert!(recorded.passes() > 2);
                let expected = if on && kind == 1 {
                    2 * recorded.passes()
                } else {
                    0
                };
                assert!(tasks.abs_diff(expected) <= 1, "{tasks} events, {expected}");
            }
            assert_eq!(digests[0], digests[1]);
        }
    }
}

#[test]
fn a_restore_abandons_the_task_and_later_ones_go_on() {
    let mut recorded = Recorded::new(Engine::Fast, 1, true).record();
    let open = |recorded: &Recorded| {
        matches!(recorded.seen.lock().unwrap().last(), Some(Seen::Started(_)))
    };
    let mut at = FROM;
    while !open(&recorded) {
        at += 501;
        recorded.run_until(at);
    }
    let snapshot = recorded.machine.snapshot();
    let pass = recorded.passes();
    recorded.run_until(at + 50_000);
    while !open(&recorded) {
        at += 501;
        recorded.run_until(at + 50_000);
    }
    recorded.seen.lock().unwrap().clear();
    recorded.machine.restore(&snapshot);
    // The rest of the task that the snapshot is in the middle of is left out.
    recorded.run_until(at + 50_000);
    let seen = std::mem::take(&mut *recorded.seen.lock().unwrap());
    let [
        Seen::Abandoned,
        Seen::Started(task),
        Seen::Ended([loaded, _]),
        ..,
    ] = &seen[..]
    else {
        panic!("it was abandoned");
    };
    assert_eq!(u64::from(word(task.rdram(), LIST + 0x24)), pass + 1);
    assert!(task.written_pages.is_none());
    assert_eq!(
        u64::from(word(&loaded.last().unwrap().bytes, 0x20)),
        pass + 1
    );

    recorded.machine.stop_recording_graphics_tasks();
    recorded.run_until(at + 100_000);
    assert!(recorded.seen.lock().unwrap().is_empty());
    assert_eq!(Arc::strong_count(&recorded.seen), 1);
}
