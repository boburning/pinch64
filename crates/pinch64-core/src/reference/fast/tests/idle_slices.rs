// SPDX-License-Identifier: GPL-3.0-or-later

//! Slices while neither the RSP nor the RDP has work.

use super::*;

const COUNT: u32 = 0x9000;

/// Work on cached memory beside video and sound with their interrupts. The
/// picture takes nothing from RDRAM: those reads differ for passed lines.
fn guest(rng: &mut Rng) -> Machine {
    let mut machine = snapshot::console_with(Engine::Fast, vec![0; 4096]);
    for byte in &mut machine.ram[0x2000..0x6000] {
        *byte = rng.next() as u8;
    }
    let mut words = Vec::new();
    let mut store = |base, offset, value: u32| {
        words.extend([
            i(15, 0, 8, base),
            i(15, 0, 9, value >> 16),
            i(13, 9, 9, value),
            i(43, 8, 9, offset),
        ]);
    };
    store(0xa450, 16, 1103 + rng.below(4000)); // AI DAC rate
    store(0xa450, 0, 0x2000);
    store(0xa450, 4, 0x3f8);
    store(0xa450, 0, 0x4000);
    store(0xa450, 4, 0x1ff8);
    store(0xa450, 8, 1);
    store(0xa440, 24, 60 + rng.below(40)); // VI
    store(0xa440, 28, 0x0c15);
    store(0xa440, 32, 0x0c15_0c15);
    store(0xa440, 40, 0x0025_00ff);
    store(0xa440, 12, 2 + rng.below(50));
    store(0xa440, 4, 0x0010_0000);
    store(0xa440, 8, 320);
    store(0xa440, 0, 0x3202);
    store(0xa430, 12, 0xa0); // MI_MASK: VI and AI
    words.extend([
        i(ADDIU, 0, 9, 0x401), // IP2 and IE
        0x4089_6000,
        i(15, 0, 10, 0x8002),
        0,
        // Loads and stores over 64 KiB, so lines are filled and written back.
        i(ADDIU, 11, 11, 20 + 4 * rng.below(60)),
        i(12, 11, 12, 0xfffc),
        10 << 21 | 12 << 16 | 13 << 11 | 0x21, // ADDU
        i(35, 13, 14, 0),
        i(ADDIU, 14, 14, 1),
        i(4, 0, 0, 0xfffa),
        i(43, 13, 14, 0),
    ]);
    let handler = [
        i(15, 0, 26, 0xa440),
        i(43, 26, 0, 16), // VI_CURRENT
        i(15, 0, 26, 0xa450),
        i(43, 26, 0, 12), // AI_STATUS
        i(ADDIU, 0, 27, 0x3000),
        i(43, 26, 27, 0), // AI_DRAM_ADDR
        i(ADDIU, 0, 27, 0x5f8),
        i(43, 26, 27, 4), // AI_LEN
        i(15, 0, 26, 0xa000),
        i(13, 26, 26, COUNT),
        i(35, 26, 27, 0),
        i(ADDIU, 27, 27, 1),
        i(43, 26, 27, 0),
        0x4200_0018, // ERET
    ];
    for (at, words) in [(CODE & 0x1fff_ffff, &words[..]), (0x180, &handler)] {
        for (dest, word) in machine.ram[at as usize..]
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(words)
        {
            dest.copy_from_slice(&word.to_be_bytes());
        }
    }
    machine
}

/// Returns what retired: a request can end one instruction late, after a slot.
fn run(machine: &mut Machine, budget: u64) -> u64 {
    let mut retired = 0;
    while retired < budget {
        let report = machine.run(RunRequest {
            instruction_budget: budget - retired,
            stop_at: None,
            event_at: None,
        });
        assert!(matches!(
            report.exit,
            ExecutionExit::BudgetExhausted | ExecutionExit::InterruptDelivered
        ));
        retired += report.retired;
    }
    retired
}

/// The devices reach the same state if the CPU stops for them more often.
#[test]
fn stopping_an_idle_slice_early_changes_nothing() {
    for seed in 1..=6 {
        let mut whole = guest(&mut Rng(seed));
        let mut cut = guest(&mut Rng(seed));
        let mut rng = Rng(!seed);
        let (mut long, mut sound) = (0, 0);
        for _ in 0..12 {
            let mut ahead = run(&mut whole, 100_000).cast_signed();
            while ahead != 0 {
                if ahead < 0 {
                    ahead += run(&mut whole, 1).cast_signed();
                } else {
                    let part = u64::from(1 + rng.below(1500)).min(ahead.cast_unsigned());
                    ahead -= run(&mut cut, part).cast_signed();
                    cut.fast_state().slice_end = cut.cpu.time.ticks();
                }
            }
            let time = whole.cpu.time.ticks();
            assert_eq!(cut.cpu.time.ticks(), time);
            long += u32::from(whole.fast_state().slice_end > time + SLICE);
            // Both end the slice here, so both have all that is due.
            whole.fast_state().slice_end = time;
            let [one, other] = [&mut whole, &mut cut].map(|machine| run(machine, 1));
            assert_eq!(one, other);
            assert_eq!(cut.observe_cpu(), whole.observe_cpu());
            let played = [&mut whole, &mut cut].map(|m| m.take_audio().unwrap().samples);
            assert_eq!(played[1], played[0]);
            sound += played[0].len();
            assert_eq!(cut.state_digest(), whole.state_digest());
        }
        let fields = whole.ram[COUNT as usize..][..4].try_into().unwrap();
        let fields = u32::from_be_bytes(fields);
        assert!(
            fields > 5 && long > 2 && sound > 100,
            "{fields} {long} {sound}"
        );
    }
}

#[test]
fn drawing_keeps_the_slice_short_until_its_work_ends() {
    let mut machine = guest(&mut Rng(1));
    let time = loop {
        run(&mut machine, 1000);
        let time = machine.cpu.time;
        machine.fast_state().slice_end = time.ticks();
        run(&mut machine, 1);
        if machine.slice_edge(time, true) > time.ticks() + 2 * SLICE {
            break machine.cpu.time;
        }
    };
    let edge = machine.slice_edge(time, false);
    for (work, rests) in [(1, false), (0, true)] {
        machine.dp.as_mut().unwrap().outlast(time.ticks() + work);
        assert_eq!(machine.rcp_rests(time), rests);
        machine.start_slice(time);
        let end = machine.fast_state().slice_end;
        assert_eq!(end <= edge.min(time.ticks() + SLICE), !rests);
    }
    // So does an RSP until it halts.
    machine.rsp.as_mut().unwrap().enable_cpu_clock();
    let halt = |machine: &mut Machine, status| {
        let rsp = machine.rsp.as_mut().unwrap();
        assert!(rsp.write_reg(crate::rsp::Rsp::SP_STATUS, status));
    };
    halt(&mut machine, 1);
    assert!(!machine.rcp_rests(time));
    halt(&mut machine, 2);
    assert!(machine.rcp_rests(time));
}
