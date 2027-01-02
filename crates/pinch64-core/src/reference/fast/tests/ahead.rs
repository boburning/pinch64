// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

const IP2: u32 = 1 << 10;
const CLOSE: u32 = MTC0_STATUS;
const OPEN: u32 = MTC0_STATUS | 11 << 16;

fn run(m: &mut Machine, instruction_budget: u64) -> ExecutionExit {
    m.run(RunRequest {
        instruction_budget,
        stop_at: None,
        event_at: None,
    })
    .exit
}

fn start_rsp(m: &mut Machine, task: &[u32]) {
    let rsp = m.rsp.as_mut().unwrap();
    rsp.enable_cpu_clock();
    for (at, &word) in (0x0400_1000..).step_by(4).zip(task) {
        assert!(rsp.write_local_word(PhysicalAddress(at), word));
    }
    assert!(rsp.write_reg(crate::rsp::Rsp::SP_STATUS, 0x10d));
}

/// A word takes three half ticks. The change waits only for a BREAK that ran.
#[test]
fn a_status_change_waits_for_a_break_only_once_it_is_due() {
    for words in [0, 1, 7, 100] {
        let due = (3 * (words + 1u64)).div_ceil(2);
        for (tick, raised) in [(due - 1, false), (due, true), (due + 90, true)] {
            let mut m = at_a_word(MTC0_STATUS | 8 << 16, IE | IP2);
            m.set_engine(Engine::Fast);
            m.cpu.gpr[8] = IE.into();
            let mut task = vec![0; words as usize];
            task.push(13);
            start_rsp(&mut m, &task);
            m.cpu.time = crate::GuestTime::from_ticks(tick);
            m.fast_state().slice_end = tick + SLICE;
            let exit = run(&mut m, 1);
            let case = format!("{words} words, tick {tick}");
            if raised {
                assert_eq!(exit, ExecutionExit::InterruptDelivered, "{case}");
            } else {
                assert_eq!(exit, ExecutionExit::BudgetExhausted, "{case}");
                assert_eq!(m.fast_state().rsp_time, 0, "{case}");
                // The RSP doesn't show that it was ahead.
                let pc = m
                    .rsp
                    .as_mut()
                    .unwrap()
                    .read_reg(PhysicalAddress(0x0408_0000));
                assert_eq!(pc, Some(0), "{case}");
            }
        }
    }
}

/// Beside an RSP that could raise an interrupt, a burst runs the change itself
/// where no whole word is due or none that is due could raise one. The RSP
/// then isn't moved.
#[test]
fn a_burst_changes_the_gate_where_nothing_can_have_been_raised() {
    let request = |instruction_budget| RunRequest {
        instruction_budget,
        stop_at: None,
        event_at: None,
    };
    let closed = IE | IP2 | EXL;
    for (before, after) in [
        (IE | IP2, IP2),
        (IP2, IE | IP2),
        (IE | IP2, closed),
        (closed, IE | IP2),
    ] {
        // Without a DPC, MFC0 r1, DPC_STATUS can't be foreseen. NOPs can.
        for (task, due_runs) in [([0x4001_5800; 64], false), ([0; 64], true)] {
            for owed in 0..=6 {
                let machine = || {
                    let mut m = at_a_word(MTC0_STATUS | 8 << 16, before);
                    m.set_engine(Engine::Fast);
                    m.cpu.gpr[8] = after.into();
                    start_rsp(&mut m, &task);
                    m.cpu.time = crate::GuestTime::from_ticks(50);
                    m.fast_state().slice_end = 50 + SLICE;
                    m.fast_state().rsp_time = 100 - owed;
                    m
                };
                let name = format!("{before:x} to {after:x}, {due_runs}, {owed} owed");
                let mut burst = machine();
                let mut progress = burst.burst_fast(&request(1), 0);
                if owed >= RSP_WORD {
                    assert!(matches!(progress, Progress::Used(0)), "{name}");
                    assert_eq!(burst.fast_state().slice_end == 0, !due_runs, "{name}");
                    if !due_runs {
                        continue;
                    }
                    progress = burst.burst_fast(&request(1), 0);
                }
                assert!(matches!(progress, Progress::Used(1)), "{name}");
                assert_eq!(burst.fast_state().rsp_time, 100 - owed, "{name}");
                burst.return_rsp();
                let mut step = machine();
                assert!(step.step::<false, false>(None).is_ok(), "{name}");
                step.pay_fast_stall();
                assert_eq!(burst.observe_cpu(), step.observe_cpu(), "{name}");
                assert_eq!(burst.state_digest(), step.state_digest(), "{name}");
            }
        }
    }
}

/// An ERET that opens the gate waits beside an RSP that could raise an
/// interrupt, and runs in a burst where no word that is due could.
#[test]
fn an_eret_opens_the_gate_only_where_nothing_can_have_been_raised() {
    let request = RunRequest {
        instruction_budget: 1,
        stop_at: None,
        event_at: None,
    };
    for (task, due_runs) in [([0x4001_5800; 64], false), ([0; 64], true)] {
        let mut m = at_a_word(Cop0::ERET, IE | IP2 | EXL);
        m.set_engine(Engine::Fast);
        m.cop0.as_mut().unwrap().epc = m.cpu.pc;
        start_rsp(&mut m, &task);
        m.cpu.time = crate::GuestTime::from_ticks(50);
        m.fast_state().slice_end = 50 + SLICE;
        m.fast_state().rsp_time = 90;
        m.yields.due = SLICE;
        assert!(matches!(m.burst_fast(&request, 0), Progress::Used(0)));
        assert_eq!(m.cop0.as_ref().unwrap().status & EXL, EXL);
        assert_eq!(m.fast_state().slice_end == 0, !due_runs);
        if due_runs {
            assert!(matches!(m.burst_fast(&request, 0), Progress::Used(1)));
            assert_eq!(m.cop0.as_ref().unwrap().status & EXL, 0);
        }
    }
}

/// An exact step that lets a software interrupt in looks at the RSP only if that
/// could raise one too.
#[test]
fn a_change_asks_only_an_rsp_whose_interrupts_the_guest_would_see() {
    for seen in [false, true] {
        let mut m = at_a_word(MTC0_STATUS | 8 << 16, PENDING | IP2);
        m.set_engine(Engine::Fast);
        m.cpu.gpr[8] = (IE | PENDING | IP2).into();
        if !seen {
            let mask = PhysicalAddress(0x0430_000c);
            assert!(m.mi.as_mut().unwrap().write_word(mask, 0x555));
        }
        start_rsp(&mut m, &[0x4001_5800; 64]);
        m.cpu.time = crate::GuestTime::from_ticks(50);
        m.fast_state().slice_end = 50 + SLICE;
        let request = RunRequest {
            instruction_budget: 1,
            stop_at: None,
            event_at: None,
        };
        let progress = m.burst_fast(&request, 0);
        assert_eq!(matches!(progress, Progress::Used(0)), seen);
        assert_eq!(matches!(progress, Progress::Step { .. }), !seen);
        assert_eq!(m.fast_state().slice_end == 0, seen);
    }
}

/// An RSP that went ahead to an earlier end goes on from there. One that met a
/// word that the guest could notice stays there.
#[test]
fn an_rsp_ahead_goes_on_unless_it_met_a_word_that_could_be_noticed() {
    for (words, goes_on) in [(64, true), (8, false)] {
        let mut m = at_a_word(MTC0_STATUS | 8 << 16, IE | IP2);
        m.set_engine(Engine::Fast);
        m.cpu.gpr[8] = IE.into();
        let mut task = vec![0; words];
        task.push(13);
        start_rsp(&mut m, &task);
        m.cpu.time = crate::GuestTime::from_ticks(3);
        m.fast_state().slice_end = 15;
        assert!(m.owed_rsp_words_are_quiet());
        m.cpu.time = crate::GuestTime::from_ticks(30);
        m.fast_state().slice_end = 30 + SLICE;
        assert_eq!(m.owed_rsp_words_are_quiet(), goes_on);
        // The next sync finds it where it is.
        assert_eq!(m.fast_state().rsp_time, 0);
        assert!(m.rsp_ahead.is_ahead());
        assert!(m.sync_fast().unwrap());
        let halted = !m.rsp.as_ref().unwrap().cpu_clock_active();
        assert_eq!(halted, !goes_on);
    }
}

/// The RSP may write over a word that no line holds, so a round with one
/// can't pass. After the first change the gate is no longer free.
#[test]
fn a_change_from_no_line_breaks_a_round_and_only_the_first_is_free() {
    for held in [false, true] {
        let mut m = at_a_word(CLOSE, IE | IP2);
        m.set_engine(Engine::Fast);
        write(&mut m.ram, CODE, &[CLOSE, 0, 0, OPEN]);
        m.cpu.gpr[11] = (IE | IP2).into();
        start_rsp(&mut m, &[0x4001_5800; 64]);
        m.fast_state().slice_end = SLICE;
        if held {
            m.fast_state().fetched[(CODE >> 5) as usize % FETCH_LINES] =
                ((CODE & 0x1fff_ffff) >> 5) + 1;
        }
        m.yields.broken = false;
        let request = RunRequest {
            instruction_budget: if held { 100 } else { 1 },
            stop_at: None,
            event_at: None,
        };
        let progress = m.burst_fast(&request, 0);
        if held {
            // The second change has to look at the RSP first.
            assert!(matches!(progress, Progress::Stopped(3)));
        } else {
            assert!(matches!(progress, Progress::Used(1)));
        }
        assert_eq!(m.yields.broken, !held);
    }
}

#[test]
fn a_status_change_does_not_wait_for_an_rsp_that_waits_for_the_rdp() {
    // MFC0 r3, DPC_CURRENT, again while it is 0
    let current = [0x4003_5000, i(4, 3, 0, 0xfffe), 0, 13, 0];
    // MFC0 r3, DPC_STATUS, again while CBUF_READY is set
    let status = [0x4003_5800, i(12, 3, 3, 0x80), i(5, 3, 0, 0xfffd), 0, 13];
    for task in [current, status] {
        let mut m = at_a_word(MTC0_STATUS | 8 << 16, IE | IP2);
        m.set_engine(Engine::Fast);
        m.dp = Some(Default::default());
        m.cpu.gpr[8] = IE.into();
        start_rsp(&mut m, &task);
        m.cpu.time = crate::GuestTime::from_ticks(1000);
        m.fast_state().slice_end = 1000 + SLICE;
        assert_eq!(run(&mut m, 1), ExecutionExit::BudgetExhausted);
        assert_eq!(m.fast_state().rsp_time, 0);
    }
}

/// Runs the words in one request and in requests of one instruction, which
/// never keep the RSP ahead. `setup` starts from the same machine.
fn whole_and_stepped(words: &[u32], setup: impl Fn(&mut Machine)) {
    let [whole, stepped] = [false, true].map(|steps| {
        let mut m = snapshot::console_with(Engine::Fast, vec![0; 4096]);
        m.cop0.as_mut().unwrap().status = IE | IP2;
        m.cpu.gpr[8] = 0xffff_ffff_a430_0000;
        m.cpu.gpr[11] = (IE | IP2).into();
        let mask = PhysicalAddress(0x0430_000c);
        assert!(m.mi.as_mut().unwrap().write_word(mask, 2));
        write(&mut m.ram, CODE, words);
        setup(&mut m);
        let mut left = words.len() as u64;
        while left > 0 {
            let budget = if steps { 1 } else { left };
            let report = m.run(RunRequest {
                instruction_budget: budget,
                stop_at: None,
                event_at: None,
            });
            left -= report.retired;
            if report.exit == ExecutionExit::InterruptDelivered {
                break;
            }
        }
        (m.observe_cpu(), m.state_digest())
    });
    assert_eq!(whole.0, stepped.0);
    assert_eq!(whole.1, stepped.1);
}

/// The first change sends the RSP ahead to its BREAK. The last one comes just
/// before or after that is due, and its own line fill can pass it.
#[test]
fn a_status_change_that_waits_for_its_line_still_sees_the_break() {
    for padding in 40..120 {
        let mut words = vec![0, CLOSE, OPEN];
        words.extend(vec![0; padding]);
        words.extend([CLOSE, OPEN]);
        // A burst is never longer than what is left of the request.
        words.extend([0; 700]);
        whole_and_stepped(&words, |m| {
            let mut task = vec![0; 400];
            task.push(13);
            start_rsp(m, &task);
        });
    }
}

/// Once the DPC has come to a tick it forgets what CURRENT reported before,
/// so an RSP a tick behind reads the later address. One that ran ahead must
/// too. It counts its reads of the earlier one.
#[test]
fn an_rsp_ahead_reads_current_as_one_that_waited() {
    for (padding, arrives) in (5..13).flat_map(|padding| (94..106).map(move |at| (padding, at))) {
        let mut words = vec![0, CLOSE, OPEN];
        words.extend(vec![0; padding]);
        words.push(i(35, 8, 17, 8)); // LW MI_INTR
        words.extend([0; 200]);
        whole_and_stepped(&words, |m| {
            m.dp = Some(crate::dp::Dpc::with_intakes(0, &[(arrives, 0x100, 1)]));
            // MFC0 r3, DPC_CURRENT, again while it is 0
            let wait = [0x4003_5000, i(4, 3, 0, 0xfffe), i(ADDIU, 4, 4, 1)];
            start_rsp(m, &[&wait[..], &[i(4, 0, 0, 0xffff), 0]].concat());
        });
    }
}

/// The same for STATUS. Once the DPC has come to the fall of CMD_BUSY, it is
/// clear for earlier ticks too.
#[test]
fn an_rsp_ahead_reads_status_as_one_that_waited() {
    for (padding, falls) in (5..13).flat_map(|padding| (94..106).map(move |at| (padding, at))) {
        let mut words = vec![0, CLOSE, OPEN];
        words.extend(vec![0; padding]);
        words.push(i(35, 8, 17, 8)); // LW MI_INTR
        words.extend([0; 200]);
        whole_and_stepped(&words, |m| {
            m.dp = Some(crate::dp::Dpc::with_cmd_busy(falls));
            // MFC0 r3, DPC_STATUS, again while CMD_BUSY is set, then count
            let wait = [0x4003_5800, i(12, 3, 3, 0x40), i(5, 3, 0, 0xfffd)];
            let count = i(ADDIU, 4, 4, 1);
            start_rsp(m, &[&wait[..], &[count, i(4, 0, 0, 0xffff), 0]].concat());
        });
    }
}

/// The CPU opens and closes the gate over and over beside a task that
/// computes, submits commands, waits for them and breaks. The handler lets
/// it go on. Some rounds touch SP memory or registers.
fn guest(rng: &mut Rng) -> Machine {
    let mut m = snapshot::console_with(Engine::Fast, vec![0; 4096]);
    m.cop0.as_mut().unwrap().status = IE | IP2;
    let gpr = &mut m.cpu.gpr;
    gpr[8] = 0xffff_ffff_a430_0000;
    gpr[10] = 0x80a; // admit SP and DP
    gpr[11] = (IE | IP2).into();
    gpr[12] = 0xffff_ffff_a404_0000;
    gpr[13] = 0x10d; // go, and interrupt on BREAK
    gpr[14] = 0x9; // clear the request, go
    gpr[15] = 0x800; // clear the DP's request
    gpr[24] = 0xffff_ffff_a400_0000;
    gpr[25] = 0xffff_ffff_8000_3000;

    // Commands: NoOps with an early or a late SyncFull.
    let commands = 8 + 8 * rng.below(12);
    let sync = 0x1000 + 8 * rng.below(commands / 8) as usize;
    m.ram[sync] = 0x29;
    let mut task = vec![i(ADDIU, 0, 1, 0x1000), i(ADDIU, 1, 2, commands)];
    let top = task.len() as u32;
    let count = |task: &mut Vec<u32>, laps| {
        // Count down with work beside it.
        task.extend([
            i(ADDIU, 0, 4, laps),
            i(ADDIU, 4, 4, 0xffff),
            i(43, 0, 4, 0x40),
            0x4007_2000, // MFC0 r7, SP_STATUS
            r(0x21, 5, 7, 5, 0),
            i(5, 4, 0, 0xfffb),
            0,
        ]);
    };
    count(&mut task, 1 + rng.below(300));
    if rng.below(4) != 0 {
        task.extend([0x4081_4000, 0x4082_4800]); // DPC_START, END
        let pads = rng.below(4);
        if rng.below(2) == 0 {
            task.push(0x4003_5000); // MFC0 r3, DPC_CURRENT
            task.extend(vec![0; pads as usize]);
            task.extend([i(5, 3, 2, (-2 - pads as i32) as u32 & 0xffff), 0]);
        } else {
            // Until DMA_BUSY, CMD_BUSY or PIPE_BUSY clears, counting.
            let busy = [0x100, 0x40, 0x20][rng.below(3) as usize];
            task.extend([0x4003_5800, i(12, 3, 3, busy)]); // MFC0 r3, DPC_STATUS
            task.extend(vec![i(ADDIU, 7, 7, 1); pads as usize]);
            task.extend([i(5, 3, 0, (-3 - pads as i32) as u32 & 0xffff), 0]);
        }
    }
    if rng.below(2) == 0 {
        count(&mut task, 1 + rng.below(900));
    }
    if rng.below(3) == 0 {
        task.extend([i(ADDIU, 0, 6, 63), 0x4086_1000]); // SP_RD_LEN
    }
    let back = 0x0800_0000 | ((0x1000 >> 2) + top);
    task.extend([13, back, 0]);
    let rsp = m.rsp.as_mut().unwrap();
    rsp.enable_cpu_clock();
    for (at, word) in (0x0400_1000..).step_by(4).zip(task) {
        assert!(rsp.write_local_word(PhysicalAddress(at), word));
    }

    let mut words = vec![i(43, 8, 10, 12), i(43, 12, 13, 16)];
    let top = words.len() as i32;
    for _ in 0..2 + rng.below(6) {
        words.push(CLOSE);
        words.extend(vec![i(ADDIU, 16, 16, 1); rng.below(12) as usize]);
        match rng.below(40) {
            0 => words.push(i(35, 24, 17, 0x40)),    // LW DMEM
            1 => words.push(i(43, 24, 16, 0x80)),    // SW DMEM
            2 => words.push(i(35, 12, 17, 16)),      // LW SP_STATUS
            3 => words.push(0xbd00_0000 | 25 << 21), // CACHE hit write-back
            4 => words.extend([i(ADDIU, 0, 9, 0x400), i(43, 12, 9, 16)]), // set SIG0
            5 => words.extend([i(ADDIU, 0, 9, 0x200), i(43, 12, 9, 16)]), // clear SIG0
            6..14 => words.push(i(43, 25, 16, 0)),   // SW RDRAM
            _ => {}
        }
        words.push(OPEN);
        words.extend(vec![i(ADDIU, 18, 18, 1); rng.below(12) as usize]);
    }
    words.extend([
        i(4, 0, 0, (top - words.len() as i32 - 1) as u32 & 0xffff),
        0,
    ]);
    write(&mut m.ram, CODE, &words);
    write(
        &mut m.ram,
        0x180,
        &[
            i(35, 8, 19, 8),  // MI_INTR
            i(43, 8, 15, 0),  // the DP's
            i(12, 19, 19, 1), // the SP's
            i(4, 19, 0, 2),   // skip if not raised
            i(ADDIU, 20, 20, 1),
            i(43, 12, 14, 16),
            0x4200_0018,
        ],
    );
    m
}

/// One request against many that end anywhere, so also where the RSP is
/// ahead, some with a saved state between them. Requests of one instruction
/// never keep it ahead.
#[test]
fn where_requests_end_changes_nothing_while_the_rsp_is_ahead() {
    let mut rng = Rng(0x2625_0001);
    let mut interrupts = 0;
    for case in 0..40 {
        // Some cases go on in the exact engine, which takes over with the RSP
        // perhaps ahead.
        let exact = case % 4 == 0;
        let seed = rng.next();
        let guest = || guest(&mut Rng(seed));
        let budget = 20_000 + u64::from(rng.below(10_000));
        let go = |m: &mut Machine, budget: u64, longest: u32, rng: &mut Rng| {
            let mut left = budget;
            while left > 0 {
                let part = left.min(1 + u64::from(rng.below(longest)));
                let report = m.run(RunRequest {
                    instruction_budget: part,
                    stop_at: None,
                    event_at: None,
                });
                assert!(
                    matches!(
                        report.exit,
                        ExecutionExit::BudgetExhausted | ExecutionExit::InterruptDelivered
                    ),
                    "{report:?}"
                );
                // A request can end one instruction late, after a delay slot.
                left = left.saturating_sub(report.retired);
                if longest < 5000 && rng.below(3000) == 0 {
                    let saved = m.snapshot();
                    m.restore_owned(saved);
                }
            }
        };
        let go = |longest, rng: &mut Rng| {
            let mut m = guest();
            go(&mut m, budget, longest, rng);
            if exact {
                m.set_engine(Engine::Exact);
                go(&mut m, 10_000, longest, rng);
                assert_eq!(m.engine(), Engine::Exact);
            }
            m
        };
        let whole = go(u32::MAX, &mut rng);
        interrupts += whole.cpu.gpr[20];
        for longest in [1, 40, 1500] {
            let parts = go(longest, &mut rng);
            assert_eq!(parts.cpu.gpr, whole.cpu.gpr, "case {case}, {longest}");
            assert_eq!(
                parts.observe_cpu(),
                whole.observe_cpu(),
                "case {case}, {longest}"
            );
            assert_eq!(
                parts.state_digest(),
                whole.state_digest(),
                "case {case}, {longest}"
            );
        }
    }
    assert!(interrupts > 200, "{interrupts}");
}
