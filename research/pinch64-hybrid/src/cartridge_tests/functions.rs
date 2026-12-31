// SPDX-License-Identifier: GPL-3.0-or-later

//! Install real local functions on the opt-in cartridge. These guests use
//! the existing scheduler and keep their own privileged code and devices.

mod boundaries;
mod fallback;
mod interrupts;
mod merges;
mod switching;

use super::{
    CODE, CartridgeCpu, ExecutionExit, GUEST, LOAD, STOP, boot, budget, bus, cartridge, exact,
    payload, position::at, stopped, until,
};
use pinch64_hybrid::compile::Prepared;
use pinch64_hybrid_machine::InterpreterStats;
use std::sync::Arc;

/// The ordinary core at the first word, from there on the Fast engine.
fn control(words: &[u32]) -> exact::Machine {
    control_at(words, CODE)
}

fn control_at(words: &[u32], pc: u64) -> exact::Machine {
    let image = exact::CartridgeImage::from_bytes(cartridge(words)).unwrap();
    let mut m = exact::Machine::start_cartridge_ipl3(image).unwrap();
    let entry = m.run(exact::RunRequest {
        instruction_budget: 10_000_000,
        stop_at: Some(exact::VirtualAddress(pc)),
        event_at: None,
    });
    assert_eq!(entry.exit, exact::ExecutionExit::ReachedPc);
    m.set_engine(exact::Engine::Fast);
    m
}

fn compare_fast(m: &mut exact::Machine, c: &mut CartridgeCpu, n: u64, interrupt: bool) {
    let before = c.position().retired;
    let request = if interrupt { n + 8 } else { n };
    let a = m.run(exact::RunRequest {
        instruction_budget: request,
        stop_at: None,
        event_at: None,
    });
    let b = c.run(budget(request));
    let exits = if interrupt {
        (
            exact::ExecutionExit::InterruptDelivered,
            ExecutionExit::InterruptDelivered,
        )
    } else {
        (
            exact::ExecutionExit::BudgetExhausted,
            ExecutionExit::BudgetExhausted,
        )
    };
    assert_eq!((a.exit, b.exit), exits);
    assert_eq!((a.retired, b.retired), (n, n));
    assert_eq!(c.position(), at(before + n, 0));
    let (cpu, fast) = (c.observe_cpu(), m.observe_cpu());
    assert_eq!(
        (cpu.pc.0, cpu.time.ticks(), cpu.registers()),
        (fast.pc.0, fast.time.ticks(), fast.registers())
    );
    assert_eq!(c.state_digest(), m.state_digest());
}

fn part(start: u32, words: &[u32]) -> String {
    let body = words
        .iter()
        .map(|word| format!("{word:08x}"))
        .collect::<Vec<_>>()
        .join(",");
    format!("{start:08x} {body}")
}

pub(super) fn prepare(start: u32, words: &[u32]) -> Arc<Prepared> {
    Arc::new(Prepared::compile(&part(start, words)).unwrap())
}

pub(super) fn share(c: &CartridgeCpu, paths: [u64; 4]) {
    let s = c.cpu_share().unwrap();
    assert_eq!(
        [
            s.compiled,
            s.interpreted,
            s.stepped_inside,
            s.stepped_outside
        ],
        paths
    );
    assert!(s.by_word <= s.compiled);
    assert_eq!(c.position().retired, paths.iter().sum::<u64>());
}

// The guest maps one virtual page to three physical pages in turn and calls
// the function there each time. The second page adds five instead of three.
#[test]
fn a_mapped_function_follows_tlb_writes_and_counts_its_reference_step() {
    // ADDIU s0, s0, add. LW t3, SP_STATUS. JR ra.
    let function = |add: u32| [0x2610_0000 | add, 0x8f0b_0010, 0x03e0_0008, 0];
    let mut words = vec![
        0x4080_6000, // MTC0 zero, Status
        0x3c18_a404, // t8 = SP registers
        0x2410_0000, // s0 = 0
        0x4080_0000, // MTC0 zero, Index
        0x4080_2800, // MTC0 zero, PageMask
        0x3c04_0020, // a0 = 0x00200000
        0x3488_0001,
        0x4088_5000, // MTC0 t0, EntryHi with ASID 1
        0x4080_1800, // MTC0 zero, EntryLo1
    ];
    for frame in [0x11, 0x12, 0x13] {
        words.extend([
            0x2408_0012 | frame << 6, // uncached and valid
            0x4088_1000,              // MTC0 t0, EntryLo0
            0x4200_0002,              // TLBWI
            0x0080_f809,              // JALR ra, a0
            0,
        ]);
    }
    words.push(STOP);
    for (page, add) in [(1, 3), (2, 5), (3, 3)] {
        words.resize(page * 0x400, 0);
        words.extend(function(add));
    }
    let mut control = payload(&words);
    assert_eq!(control.run(budget(100)), stopped(36));
    assert_eq!(control.observe_cpu().register(16), Some(11));
    // Eleven COP0 words and three status reads.
    share(&control, [0, 22, 0, 14]);

    let mut c = payload(&words);
    c.set_cpu_functions(Some(prepare(0x0020_0000, &function(3))));
    assert_eq!(c.run(budget(100)), stopped(36));
    assert_eq!(c.state_digest(), control.state_digest());
    assert_eq!(c.stats(), control.stats());
    share(&c, [6, 16, 2, 12]);
}

// Draft B's calling guest (35781b48), with a final stop. The caller and
// callee alternate at both their call and their return. A status read in
// the middle of the callee must run on the reference machine every time.
#[test]
fn repeated_calls_and_device_reads_partition_the_live_position() {
    let words = [
        0x4080_6000, // MTC0 zero, Status
        0x3c18_a404, // t8 = SP registers
        0x2410_0000, // s0 = 0
        0x2411_0000, // s1 = 0
        0x2412_03e8, // s2 = 1000
        0x0c00_400c, // JAL F
        0x2631_0001, // s1 += 1
        0x1632_fffd, // BNE s1, s2, call
        0,
        0x2416_0001, // s6 = 1
        STOP,
        0,
        0x2610_0003, // F: s0 += 3
        0x8f0b_0010, // LW t3, SP_STATUS
        0x03e0_0008, // JR ra
        0,
    ];
    let mut control = payload(&words);
    let recording = bus::record(&mut control);
    assert_eq!(control.run(budget(10_000)), stopped(8006));
    assert_eq!(control.observe_cpu().register(16), Some(3000));
    share(&control, [0, 7005, 0, 1001]);
    // A second stop neither retires nor faults.
    assert_eq!(control.run(budget(1)), stopped(0));
    let (identity, bytes, _) = bus::finish(&mut control, recording);
    for matching in [true, false] {
        let mut c = payload(&words);
        let mut part = words[12..].to_vec();
        if !matching {
            part[0] += 1;
        }
        c.set_cpu_functions(Some(prepare(LOAD + 48, &part)));
        let recording = bus::record(&mut c);
        assert_eq!(c.run(budget(10_000)), stopped(8006));
        let (id, log, _) = bus::finish(&mut c, recording);
        assert_eq!(id, identity);
        assert!(log == bytes);
        assert_eq!(c.state_digest(), control.state_digest());
        assert_eq!(c.stats(), control.stats());
        if matching {
            // Three generated words and one reference step per call.
            // Four caller words per call, plus five outside the loop.
            share(&c, [3000, 4005, 1000, 1]);
        } else {
            share(&c, [0, 7005, 0, 1001]);
        }
    }
}

#[test]
fn a_reference_store_counts_before_it_replaces_the_function() {
    let words = [
        0x3c08_a001, // t0 = uncached alias of this code
        0x3c09_2410,
        0x3529_002a, // t1 = ADDIU s0, zero, 42
        0x3c0a_0490,
        0x354a_0001,
        0x408a_9000, // WatchLo forces steps, watches an unrelated address
        0xad09_001c, // replace the next word
        0x2410_0001,
        0x4080_9000, // clear WatchLo
        STOP,
    ];
    let mut c = payload(&words);
    c.set_cpu_functions(Some(prepare(LOAD, &words)));
    assert_eq!(c.run(budget(50)), stopped(9));
    assert_eq!(c.observe_cpu().register(16), Some(42));
    // MTC0 and SW are inside. The ADDIU and final MTC0 see a mismatch.
    share(&c, [5, 0, 2, 2]);
}

#[test]
fn changing_code_in_a_compiled_delay_slot_rechecks_the_target() {
    let words = [
        0x3c08_a001,
        0x3c09_2410,
        0x3529_002a,
        0x0c00_4006, // JAL entry + 24
        0xad09_0018, // replace the target via KSEG1
        STOP,
        0x2410_0001,
        0x4011_7800, // MFC0 s1, PRId
        STOP,
    ];
    let mut c = payload(&words);
    let mut control = payload(&words);
    c.set_cpu_functions(Some(prepare(LOAD, &words)));
    for machine in [&mut c, &mut control] {
        assert_eq!(machine.run(budget(4)).retired, 5);
        assert_eq!(machine.observe_cpu().register(31), Some(CODE + 20));
        assert_eq!(machine.run(budget(10)), stopped(2));
        assert_eq!(machine.observe_cpu().register(16), Some(42));
        assert_eq!(machine.observe_cpu().register(17), Some(0x0b22));
    }
    assert_eq!(c.state_digest(), control.state_digest());
    share(&c, [5, 1, 0, 1]);
}

#[test]
fn a_checkpoint_carries_the_guest_slot_but_no_host_build_or_share() {
    let code = prepare(LOAD, GUEST);
    let mut c = payload(GUEST);
    let mut plain = payload(GUEST);
    let exact = plain.snapshot_bytes().unwrap();
    c.set_cpu_functions(Some(code.clone()));
    assert_eq!(c.cpu_share(), None);
    assert!(c.snapshot_bytes().unwrap() == exact);
    for machine in [&mut plain, &mut c] {
        assert_eq!(machine.run(budget(6)).retired, 6);
        assert_eq!(machine.observe_cpu().pc.0, CODE + 24);
    }
    let saved = c.snapshot_bytes().unwrap();
    assert!(plain.snapshot_bytes().unwrap() == saved);
    share(&c, [6, 0, 0, 0]);
    assert!(c.restore(&saved[..saved.len() - 1]).is_err());
    assert_eq!(c.run(budget(1)).retired, 1);
    share(&c, [6, 0, 1, 0]);
    c.set_cpu_functions(None);
    assert_eq!(c.run(budget(100)), stopped(2));
    share(&c, [6, 2, 1, 0]);
    let end = c.state_digest();
    c.restore(&saved).unwrap();
    assert_eq!(c.stats(), InterpreterStats::default());
    assert_eq!(c.cpu_share(), None);
    c.set_cpu_functions(Some(code.clone()));
    assert_eq!(c.run(budget(100)), stopped(3));
    assert_eq!(c.state_digest(), end);
    assert_eq!(c.position(), at(9, 0));
    assert_eq!(c.cpu_share(), None);
    c.restore(&exact).unwrap();
    assert_eq!(c.run(budget(100)), stopped(9));
    share(&c, [0, 8, 0, 1]);
    assert_eq!(c.state_digest(), end);
    c.set_cpu_functions(Some(code));
    c.reset(boot(GUEST)).unwrap();
    assert_eq!(c.cpu_share(), None);
    assert_eq!(c.run(until(CODE)).exit, ExecutionExit::ReachedPc);
    let before = c.cpu_share().unwrap();
    assert_eq!(c.run(budget(100)), stopped(9));
    let after = c.cpu_share().unwrap();
    assert_eq!(after.compiled, 0);
    assert_eq!(after.interpreted - before.interpreted, 8);
    assert_eq!(after.stepped_outside - before.stepped_outside, 1);
}

// The general exception vector is deliberately outside the build. Return
// to the middle of compiled code after a syscall or a timer interrupt,
// while SP DMA and the prepared RSP program run on the same clock.
#[test]
fn a_guest_kernel_keeps_the_same_clock_answers_and_recording() {
    use pinch64_hybrid::rsp;
    use pinch64_hybrid_machine::SoftwareException;
    let (words, launch) = switching::switching_guest();
    let start = || {
        let mut m = boot(&words);
        assert_eq!(m.run(until(CODE)).exit, ExecutionExit::ReachedPc);
        CartridgeCpu::request_with_rsp(m).unwrap()
    };
    let (mut control, mut c) = (start(), start());
    let code = prepare(LOAD, &words);
    c.set_cpu_functions(Some(code.clone()));
    let logs = [bus::record(&mut control), bus::record(&mut c)];
    for machine in [&mut control, &mut c] {
        assert_eq!(
            machine.run(until(CODE + 4 * launch as u64)).exit,
            ExecutionExit::ReachedPc
        );
        let region = rsp::Prepared::compile(machine.rsp_imem().unwrap(), &[0, 4]).unwrap();
        assert!(machine.set_rsp_region(Some(region)));
    }
    assert_eq!(c.state_digest(), control.state_digest());
    let (mut calls, mut interrupts) = (0, 0);
    for request in 0..4000 {
        let b = budget(1501 + 137 * (request % 29));
        let report = control.run(b);
        assert_eq!(c.run(b), report, "request {request}");
        assert_eq!(c.position(), control.position());
        assert_eq!(c.observe_cpu(), control.observe_cpu());
        assert_eq!(c.exception_registers(), control.exception_registers());
        assert_eq!(c.stats(), control.stats());
        match report.exit {
            ExecutionExit::BudgetExhausted => {}
            ExecutionExit::InterruptDelivered => interrupts += 1,
            ExecutionExit::SoftwareExceptionDelivered {
                exception: SoftwareException::Syscall,
            } => {
                calls += 1;
                assert!(c.checkpoint_bus_log() && control.checkpoint_bus_log());
            }
            other => panic!("{other:?}"),
        }
        if c.observe_cpu().register(22) == Some(1) {
            break;
        }
    }
    let cpu = c.observe_cpu();
    assert_eq!(cpu.register(22), Some(1));
    assert_eq!(
        [16, 23, 21].map(|i| cpu.register(i).unwrap() as u32),
        switching::switching_answer()
    );
    assert_eq!(calls, 24);
    assert_eq!(c.position().faults, calls);
    assert!(interrupts > 0);
    assert_eq!(cpu.register(27), Some(interrupts));
    assert_eq!(c.state_digest(), control.state_digest());
    assert_eq!(c.rsp_region_words(), control.rsp_region_words());
    // LUI, five words each turn and a store. BREAK is a reference step.
    assert_eq!(
        c.rsp_region_words().unwrap() + c.rsp_retired().unwrap(),
        5 * 0x2_0000 + 2
    );
    assert!(c.rsp_region_words().unwrap() > 0);
    assert_eq!(c.rsp_retired(), control.rsp_retired());

    let s = c.cpu_share().unwrap();
    assert!(s.compiled * 10 > c.position().retired * 9, "{s:?}");
    assert!(s.by_word > 0 && s.by_word * 2 < s.compiled, "{s:?}");
    // Both handlers step two reads, a write and ERET. A timer executes
    // five other words, a syscall six. Only the handlers are unprepared.
    assert_eq!(s.stepped_outside, (interrupts + calls) * 4, "{s:?}");
    assert_eq!(s.interpreted, interrupts * 5 + calls * 6, "{s:?}");
    assert!(s.stepped_inside > 0);
    assert_eq!(control.cpu_share().unwrap().compiled, 0);
    let [left, right] = logs;
    let (identity, bytes, _) = bus::finish(&mut control, left);
    let (id, log, _) = bus::finish(&mut c, right);
    assert_eq!(id, identity);
    assert!(log == bytes);
    assert_eq!(id.at, c.position());
    assert_eq!((id.starts, id.checkpoints), (1, calls + 1));
    // Replay the interpreter's recording using the same immutable build,
    // without either live machine. Keep draft B's compiled-work check.
    drop((c, control));
    let replay = identity.replay_with_functions(&bytes[..], code).unwrap();
    assert_eq!(replay.checkpoints, identity.checkpoints);
    assert_eq!(replay.faults, calls);
    assert_eq!(
        replay.compiled + replay.interpreted + replay.stepped,
        id.at.retired
    );
    assert!(replay.compiled > 50 * replay.interpreted, "{replay:?}");
}

#[test]
fn nonidentity_rdram_routing_pauses_the_build_and_its_coverage() {
    let words = [
        0x3c08_a3f0, // RDRAM register aperture
        0x3c09_1800, // chip ID 6
        0x3c0a_0800, // chip ID 2
        0xad09_0804, // move chip 1 from ID 2 to ID 6
        0x3c0b_a060,
        0xad69_0040, // write chip 1 through its new address
        0xad0a_1804, // restore ID 2
        0x3c0b_a020,
        0x8d70_0040, // read chip 1 through its original address
        STOP,
    ];
    let mut c = payload(&words);
    c.set_cpu_functions(Some(prepare(LOAD, &words)));
    let sink = bus::record(&mut c);
    assert_eq!(c.run(budget(50)), stopped(9));
    assert_eq!(c.observe_cpu().register(16), Some(0x1800_0000));
    // The first register write sees the direct mapping. The next three
    // words have recorded fetches, even though their bits still match.
    share(&c, [5, 0, 1, 3]);
    let (_, _, trace) = bus::finish(&mut c, sink);
    let fetches: Vec<_> = trace
        .iter()
        .filter_map(|(_, p, event)| {
            matches!(event, pinch64_hybrid_machine::BusEvent::Fetch { .. }).then_some(p.retired)
        })
        .collect();
    assert_eq!(fetches, [4, 5, 6]);
}
