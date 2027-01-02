// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::{CartridgeImage, Snapshot};

fn console(engine: Engine) -> Machine {
    console_with(engine, vec![0; 4096])
}

/// `rom`: a cartridge without its first word.
pub(super) fn console_with(engine: Engine, mut rom: Vec<u8>) -> Machine {
    rom[..4].copy_from_slice(&0x8037_1240u32.to_be_bytes());
    let mut machine = Machine::cartridge_profile(
        CartridgeImage::from_bytes(rom).unwrap().into(),
        VirtualAddress(CODE as i32 as u64),
        crate::Television::Ntsc,
        None,
    );
    // Timed cartridge execution with cached KSEG0, as at IPL3 handoff.
    machine.cpu_stall = Some(Default::default());
    machine.cop0.as_mut().unwrap().config |= 3;
    machine.set_engine(engine);
    machine
}

fn guest(rng: &mut Rng, engine: Engine) -> (Machine, u64) {
    let mut machine = console(engine);
    // SyncFull with commands behind it. As in the CURRENT wait tests,
    // charge SP DMA against the outstanding DP work.
    machine.ram[0x1000] = 0x29;
    let rsp = machine.rsp.as_mut().unwrap();
    rsp.enable_cpu_clock();
    let program = [
        i(ADDIU, 0, 1, 0x1000),
        i(ADDIU, 1, 2, 8 * (2 + rng.below(8))),
        0x4081_4000, // DPC_START
        0x4082_4800, // DPC_END
        i(ADDIU, 0, 3, 8 * (8 + rng.below(64)) - 1),
        0x4083_1000, // SP_RD_LEN
        i(ADDIU, 0, 4, 100 + rng.below(200)),
        i(ADDIU, 4, 4, 0xffff),
        i(5, 4, 0, 0xfffe),
        0,
        0x0d, // BREAK
    ];
    for (at, word) in (0x0400_1000..).step_by(4).zip(program) {
        assert!(rsp.write_local_word(PhysicalAddress(at), word));
    }

    // Two distinct stereo pairs per buffer.
    for (at, frame) in machine.ram[0x2000..0x2010]
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .enumerate()
    {
        frame.copy_from_slice(&[0, at as u8 + 1, 0xff, 0xff]);
    }
    let mut words = Vec::new();
    // LUI base, LUI/ORI value, SW to the uncached device register.
    let mut store = |base, offset, value: u32| {
        words.extend([
            i(15, 0, 8, base),
            i(15, 0, 9, value >> 16),
            i(13, 9, 9, value),
            i(43, 8, 9, offset),
        ]);
    };
    store(0xa450, 16, 1103 + rng.below(256)); // AI DAC rate
    store(0xa450, 20, 15);
    store(0xa450, 0, 0x2000);
    store(0xa450, 4, 8);
    store(0xa450, 12, 0); // Acknowledge first start, watch the queued one.
    store(0xa450, 0, 0x2008);
    store(0xa450, 4, 8);
    store(0xa450, 8, 1);
    store(0xa440, 24, 31); // VI vertical and horizontal totals
    store(0xa440, 28, 300 + rng.below(512));
    store(0xa440, 12, 4);
    store(0xa440, 0, 2);
    store(0xa480, 0, 0x3000); // SI upload
    store(0xa480, 16, 0x1fc0_07c0);
    store(0xa460, 0, 0x4000); // PI from ROM
    store(0xa460, 4, 0x1000_0000);
    store(0xa460, 12, 8 * (32 + rng.below(64)) - 1);
    store(0xa404, 16, 0x10d); // Run RSP and interrupt on BREAK.
    words.push(i(15, 0, 10, 0xa430));
    let start = words.len() as u64;
    words.extend([i(35, 10, 11, 8), i(4, 0, 0, 0xfffe), 0]); // Poll MI_INTR.
    for (dest, word) in machine.ram[0x10000..]
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(words)
    {
        dest.copy_from_slice(&word.to_be_bytes());
    }
    (machine, start)
}

fn run(machine: &mut Machine, budget: u64) -> RunReport {
    let report = machine.run(RunRequest {
        instruction_budget: budget,
        stop_at: None,
        event_at: None,
    });
    assert_eq!(report.exit, ExecutionExit::BudgetExhausted);
    report
}

fn round_trip(machine: &mut Machine) {
    eprintln!("cut at {:?}", machine.observe_cpu().time);
    let mut fresh = console(machine.engine());
    let decoded = Snapshot::from_bytes(&machine.snapshot_bytes(), &fresh).unwrap();
    fresh.restore_owned(decoded);
    assert_eq!(fresh.engine(), machine.engine());
    *machine = fresh;
}

fn compare(reference: &Machine, resumed: &Machine) {
    assert_eq!(resumed.engine(), reference.engine());
    assert_eq!(resumed.observe_cpu(), reference.observe_cpu());
    assert_eq!(
        resumed.mi_interrupt_sources(),
        reference.mi_interrupt_sources()
    );
    assert_eq!(resumed.audio_samples(), reference.audio_samples());
    assert_eq!(resumed.state_digest(), reference.state_digest());
}

#[test]
fn seeded_device_snapshots_continue_like_uninterrupted_execution() {
    for seed in [0x2575, 0xd0c0_ffee] {
        for engine in [Engine::Exact, Engine::Fast] {
            eprintln!("seed {seed:#x} {engine:?}");
            let mut rng = Rng(seed);
            let (mut reference, start) = guest(&mut rng, engine);
            let (mut resumed, _) = guest(&mut Rng(seed), engine);
            assert_eq!(run(&mut reference, start), run(&mut resumed, start));
            assert_eq!(reference.engine(), engine);
            assert!(reference.cartridge_ai.as_ref().unwrap().full());
            assert_eq!(reference.mi_interrupt_sources(), 0);
            round_trip(&mut resumed);

            // Look one request ahead on the uninterrupted machine. That
            // lets us save immediately before and after each MI edge,
            // without assuming a tick count or changing request sizes.
            let early = 1 + rng.below(12);
            let later = 200 + rng.below(400);
            for n in 0..30000 {
                let before = reference.mi_interrupt_sources();
                let expected = run(&mut reference, 1);
                let after = reference.mi_interrupt_sources();
                let save = before != after || n == early || n == later;
                if save {
                    round_trip(&mut resumed);
                }
                assert_eq!(run(&mut resumed, 1), expected);
                assert_eq!(resumed.observe_cpu(), reference.observe_cpu());
                assert_eq!(resumed.mi_interrupt_sources(), after);
                if save {
                    compare(&reference, &resumed);
                }
                if before != after {
                    round_trip(&mut resumed);
                }
                if after == 0x3f {
                    break;
                }
            }
            assert_eq!(reference.mi_interrupt_sources(), 0x3f);

            // Longer requests through playback of the second buffer.
            let budget = 1 + rng.next() % 300;
            assert_eq!(run(&mut resumed, budget), run(&mut reference, budget));
            compare(&reference, &resumed);
            round_trip(&mut resumed);
            assert_eq!(run(&mut resumed, 4000), run(&mut reference, 4000));
            compare(&reference, &resumed);
            assert_eq!(reference.observe_cpu().register(11), Some(0x3f));
            assert_eq!(
                reference.take_audio().unwrap().samples,
                [[1, -1], [2, -1], [3, -1], [4, -1]]
            );
        }
    }
}

/// A state from the middle of a slice, with an RSP that runs behind the CPU
/// and DMA, audio and video under way.
#[test]
fn a_state_of_an_earlier_version_goes_on_under_this_one() {
    assert_eq!(
        (CONTINUES, PROFILE),
        (4, 8),
        "check that stored state means the same in every version from CONTINUES"
    );
    let mut cut = 0;
    for budget in [0, 40, 700, 5000] {
        let (mut reference, start) = guest(&mut Rng(0x2634), Engine::Fast);
        run(&mut reference, start + budget);
        assert_eq!(reference.engine(), Engine::Fast);
        let now = reference.observe_cpu().time.ticks();
        cut += u32::from(reference.fast.as_ref().unwrap().slice_end > now);

        for earlier in CONTINUES..PROFILE {
            let current = reference.snapshot_bytes();
            reference.fast.as_mut().unwrap().profile = earlier;
            let bytes = reference.snapshot_bytes();
            reference.fast.as_mut().unwrap().profile = PROFILE;
            assert_ne!(bytes, current);

            let mut resumed = console(Engine::Fast);
            let (snapshot, _) = Snapshot::from_any_build(&bytes, &resumed).unwrap();
            resumed.restore_owned(snapshot);
            // It counts as this version from here on, also when saved again.
            assert_eq!(resumed.snapshot_bytes(), current);
            compare(&reference, &resumed);

            let mut unbroken = console(Engine::Fast);
            unbroken.restore_owned(Snapshot::from_bytes(&current, &unbroken).unwrap());
            for budget in [1, 300, 20000] {
                assert_eq!(run(&mut resumed, budget), run(&mut unbroken, budget));
                compare(&unbroken, &resumed);
            }
        }
    }
    assert_ne!(cut, 0, "no state was inside a slice");
}
