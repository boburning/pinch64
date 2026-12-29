// SPDX-License-Identifier: GPL-3.0-or-later

//! A host that only handles the commands in each authored list. Check
//! guest effects and timing independently of any GPU, like the core's
//! fast_engine and rcp/rdp_deferral guests.

use super::{
    CODE, CartridgeCpu, ExecutionExit, PhysicalAddress, STOP, VirtualAddress, boot, budget,
    cartridge, exact, rsp, stopped, until,
};
use pinch64_hybrid_machine::{
    Access, IncompleteCapture, PendingDraw, RDP_TMEM_BYTES, RdpCompletion, RdpCompletionError,
    RdpHiddenWrite, RdpOutput, RdpWrite,
};

const FB: u32 = 0x20_0000;
const OLD: u32 = 0x1234_1235;
const COLOR: u32 = 0x4321_5678;

// RGBA16, four pixels by two. FILL includes the lower right corner.
// As in the host's fill test, both hidden bits take each halfword's LSB.
const FILL: [[u32; 2]; 7] = [
    [0x3f10_0003, FB],
    [0x3e00_0000, 0x21_0000],
    [0x2d00_0000, (4 * 4) << 12 | (2 * 4)],
    [0x2f30_0000, 0],
    [0x3700_0000, COLOR],
    [0x3600_0000 | (3 * 4) << 12 | 4, 0],
    [0x2900_0000, 0],
];

fn setup(cpu: &mut Vec<u32>) {
    cpu.extend([0x3c0e_8010, 0x3c0f_8020]); // list, color image
    rsp::write(cpu, 15, 0, &[OLD; 4]);
}

fn send(cpu: &mut Vec<u32>, commands: &[[u32; 2]]) {
    rsp::write(cpu, 14, 0, commands.as_flattened());
    cpu.extend([
        0x3c0d_a410, // t5 = DPC (also scratch in the SP wait loop)
        0x3c0c_0010,
        0xadac_0000, // DPC_START = 0x10_0000
        0x258c_0000 | (8 * commands.len() as u32),
        0xadac_0004, // DPC_END
    ]);
}

fn submit(cpu: &mut Vec<u32>) {
    setup(cpu);
    send(cpu, &FILL);
}

fn guest(words: &[u32], defer: bool) -> CartridgeCpu {
    let mut m = boot(words);
    assert!(m.set_rdp_output(RdpOutput::Host));
    m.set_rdp_deferral(defer);
    assert_eq!(m.run(until(CODE)).exit, ExecutionExit::ReachedPc);
    let mut c = CartridgeCpu::request_with_rsp(m).unwrap();
    assert!(c.pending_draw().unwrap().is_none());
    c
}

fn pending(c: &mut CartridgeCpu) -> PendingDraw<'_> {
    c.pending_draw().unwrap().expect("stopped for the host")
}

fn draw_fill(c: &mut CartridgeCpu, input: u32, color: u32) {
    draw_at(c, FB, input, color);
}

fn draw_at(c: &mut CartridgeCpu, fb: u32, input: u32, color: u32) {
    let before = c.observe_cpu();
    let draw = pending(c);
    let list = draw.capture();
    let mut expected = FILL;
    expected[0][1] = fb;
    expected[4][1] = color;
    assert!(!list.incomplete);
    assert!(list.commands.iter().eq(expected));
    assert!(list.submission_boundaries.is_empty());
    let mut data = [0; 16];
    let mut hidden = [0; 8];
    assert!(draw.read_rdram(fb, &mut data));
    assert!(draw.read_hidden_rdram(fb, &mut hidden));
    let coverage = |word: u32| [word >> 16, word].map(|v| 3 * (v as u8 & 1)).repeat(4);
    assert_eq!(data.as_slice(), input.to_be_bytes().repeat(4));
    assert_eq!(hidden.as_slice(), coverage(input));
    draw.finish(RdpCompletion {
        writes: &[RdpWrite {
            address: fb,
            bytes: &color.to_be_bytes().repeat(4),
        }],
        hidden: &[RdpHiddenWrite {
            address: fb,
            values: &coverage(color),
        }],
        tmem: None,
    })
    .unwrap();
    assert_eq!(c.observe_cpu(), before);
    assert!(c.pending_draw().unwrap().is_none());
    assert_eq!(c.observe_word(PhysicalAddress(fb)), Some(color));
}

#[test]
fn without_a_renderer_the_end_store_is_still_refused() {
    let mut cpu = vec![];
    submit(&mut cpu);
    let end = cpu.len() as u64 - 1;
    cpu.extend([0x8df0_0000, STOP]);
    let mut m = boot(&cpu);
    assert_eq!(m.run(until(CODE)).exit, ExecutionExit::ReachedPc);
    let mut c = CartridgeCpu::request(m).unwrap();
    let run = c.run(budget(1000));
    assert_eq!(run.retired, end);
    assert_eq!(
        run.exit,
        ExecutionExit::UnsupportedAddress {
            address: VirtualAddress(0xffff_ffff_a410_0004),
            access: Access::Store,
        }
    );
    assert_eq!(c.observe_cpu().pc.0, CODE + 4 * end);
    let before = c.state_digest();
    assert!(c.pending_draw().unwrap().is_none());
    assert!(!c.publish_rdp_output());
    assert_eq!(c.observe_word(PhysicalAddress(FB)), Some(OLD));
    let retry = c.run(budget(1));
    assert_eq!((retry.exit, retry.retired), (run.exit, 0));
    assert_eq!(c.state_digest(), before);
}

#[test]
fn deferred_load_in_a_call_slot_resumes_once() {
    let mut cpu = vec![];
    submit(&mut cpu);
    let submitted = cpu.len() as u64;
    cpu.extend([
        0x2410_0000, // clear s0
        0x2411_0001, // s1 = 1
        0x8df2_1000, // an unrelated page
    ]);
    let call = cpu.len() as u64;
    cpu.extend([
        0x0c00_4000 + call as u32 + 3, // JAL past the poison
        0x8df0_0000,                   // LW s0, 0(t7) in the slot
        0x2411_dead,
        0x2631_0001,
        STOP,
    ]);
    let mut immediate = guest(&cpu, false);
    let mut deferred = guest(&cpu, true);
    for (c, expected) in [(&mut immediate, submitted), (&mut deferred, call + 1)] {
        let run = c.run(budget(1000));
        assert_eq!(
            (run.exit, run.retired),
            (ExecutionExit::RdpOutputPending, expected)
        );
        assert_eq!(c.observe_cpu().pc.0, CODE + 4 * expected);
        assert_eq!(c.stats().retired, expected - 2); // both DPC writes stepped
        assert_eq!(c.position(), super::position::at(expected, 0));
        if expected == call + 1 {
            let slot = c.observe_cpu().delay_slot.unwrap();
            assert_eq!(slot.branch_pc.0, CODE + 4 * call);
            assert_eq!(slot.resume_pc.0, CODE + 4 * (call + 3));
            assert_eq!(c.observe_cpu().register(16), Some(0));
            assert_eq!(c.observe_cpu().register(31), Some(CODE + 4 * (call + 2)));
        }
        draw_fill(c, OLD, COLOR);
        let after = c.run(budget(1000));
        assert_eq!(after, stopped(call + 3 - expected));
        assert_eq!(c.position(), super::position::at(call + 3, 0));
        assert_eq!(&c.observe_cpu().registers()[16..18], &[u64::from(COLOR), 2]);
    }
    assert_eq!(immediate.stats(), deferred.stats());
    assert_eq!(immediate.observe_cpu(), deferred.observe_cpu());
    assert_eq!(immediate.state_digest(), deferred.state_digest());
}

#[test]
fn a_blocked_reference_load_counts_once_after_the_draw() {
    let mut cpu = vec![];
    submit(&mut cpu);
    cpu.extend([
        0x2408_0002,
        0x4088_9000, // a read watch elsewhere forces reference steps
    ]);
    let before = cpu.len() as u64;
    cpu.extend([0x8df0_0000, STOP]); // LW s0, 0(t7)
    let mut c = guest(&cpu, true);
    for _ in 0..2 {
        assert_eq!(c.run(budget(1000)).exit, ExecutionExit::RdpOutputPending);
        assert_eq!(c.observe_cpu().pc.0, CODE + 4 * before);
        assert_eq!(c.position(), super::position::at(before, 0));
    }
    let stats = c.stats();
    draw_fill(&mut c, OLD, COLOR);
    assert_eq!(c.position(), super::position::at(before, 0));
    assert_eq!(c.run(budget(1000)), stopped(1));
    assert_eq!(c.observe_cpu().register(16), Some(u64::from(COLOR)));
    assert_eq!(c.stats(), stats);
    assert_eq!(c.position(), super::position::at(before + 1, 0));
}

#[test]
fn rejected_completion_preserves_the_capture_and_input() {
    let mut cpu = vec![];
    submit(&mut cpu);
    cpu.extend([0x8df0_0000, STOP]);
    let mut c = guest(&cpu, true);
    assert_eq!(c.run(budget(1000)).exit, ExecutionExit::RdpOutputPending);
    let before = c.state_digest();
    let counters = c.stats();
    let first = {
        let draw = pending(&mut c);
        assert!(!draw.read_hidden_rdram(FB + 1, &mut [0]));
        assert!(!draw.read_rdram(u32::MAX, &mut [0; 2]));
        draw.capture().clone() // abandon the first attempt
    };
    assert_eq!(c.state_digest(), before);
    assert!(c.rdp_state().is_none());
    let rejected = pending(&mut c).finish(RdpCompletion {
        writes: &[RdpWrite {
            address: FB,
            bytes: &COLOR.to_be_bytes(),
        }],
        hidden: &[RdpHiddenWrite {
            address: FB,
            values: &[3, 4],
        }],
        tmem: Some(&[0xa5; RDP_TMEM_BYTES]),
    });
    assert_eq!(
        rejected,
        Err(RdpCompletionError::InvalidHidden { address: FB + 2 })
    );
    let retry = c.run(budget(1000));
    assert_eq!(
        (retry.exit, retry.retired),
        (ExecutionExit::RdpOutputPending, 0)
    );
    assert_eq!(c.state_digest(), before);
    assert_eq!(c.stats(), counters);
    assert_eq!(pending(&mut c).capture(), &first);
    draw_fill(&mut c, OLD, COLOR);
    assert_eq!(c.rdp_state().unwrap().tmem, &[0; RDP_TMEM_BYTES]);
    assert_eq!(c.run(budget(1000)), stopped(1));
    assert_eq!(c.observe_cpu().register(16), Some(u64::from(COLOR)));
}

#[test]
fn rsp_dma_waits_for_the_draw_and_retries_in_place() {
    let mut cpu = rsp::setup(&[
        0x2401_0080,
        0x4081_0000, // DMEM + 128
        0x3c02_0020,
        0x4082_0800, // FB
        0x2403_0007,
        0x4083_1000, // MTC0 r3, SP_RD_LEN: one eight-byte beat
        0x8c04_0080,
        0x2484_0001,
        0xac04_0088,
        0x0000_000d,
    ]);
    submit(&mut cpu);
    rsp::start(&mut cpu, false);
    rsp::wait_for_halt(&mut cpu);
    cpu.extend([0x8d10_0080, 0x8d11_0084, 0x8d12_0088, STOP]);
    let mut immediate = guest(&cpu, false);
    let mut late = guest(&cpu, true);
    let run = |c: &mut CartridgeCpu, allowance, prior| {
        let mut retired = 0;
        let mut draws = 0;
        loop {
            let r = c.run(budget(allowance));
            retired += r.retired;
            assert!(retired < 1000);
            match r.exit {
                ExecutionExit::RdpOutputPending => {
                    draws += 1;
                    assert_eq!(draws, 1);
                    assert_eq!(c.rsp_retired(), Some(prior));
                    draw_fill(c, OLD, COLOR);
                }
                ExecutionExit::BudgetExhausted => assert!(r.retired > 0),
                _ => {
                    assert_eq!(r, stopped(r.retired));
                    break;
                }
            }
        }
        assert_eq!(draws, 1);
        assert_eq!(c.rsp_retired(), Some(6));
        let word = u64::from(COLOR);
        assert_eq!(
            &c.observe_cpu().registers()[16..=18],
            &[word, word, word + 1]
        );
        retired
    };
    assert_eq!(run(&mut immediate, 1000, 0), run(&mut late, 1, 3));
    assert_eq!(immediate.stats(), late.stats());
    assert_eq!(immediate.observe_cpu(), late.observe_cpu());
    assert_eq!(immediate.state_digest(), late.state_digest());
}

#[test]
fn an_rsp_draw_and_a_cpu_draw_get_distinct_captures() {
    let mut cpu = rsp::setup(&[
        0x3c01_0010,
        0x4081_4000, // DPC_START
        0x2421_0038,
        0x4081_4800, // DPC_END
        0x2401_0001,
        0xac01_0080,
        0x0000_000d,
    ]);
    setup(&mut cpu);
    rsp::write(&mut cpu, 14, 0, FILL.as_flattened());
    rsp::start(&mut cpu, false);
    rsp::wait_for_halt(&mut cpu);
    cpu.extend([0x8df0_0000, 0x8d11_0080]); // first color, SP progress
    let mut next = FILL;
    next[4][1] = OLD; // reverse the two colors and the hidden bits
    send(&mut cpu, &next);
    cpu.extend([0x8df2_0000, STOP]);
    let mut immediate = guest(&cpu, false);
    let mut late = guest(&cpu, true);
    for (c, prior) in [(&mut immediate, 2), (&mut late, 4)] {
        assert_eq!(c.run(budget(1000)).exit, ExecutionExit::RdpOutputPending);
        assert_eq!(c.rsp_retired(), Some(prior));
        checkpoint_fill(c);
        assert_eq!(c.run(budget(1000)).exit, ExecutionExit::RdpOutputPending);
        assert_eq!(c.rsp_retired(), Some(4));
        draw_fill(c, COLOR, OLD);
        assert_eq!(c.run(budget(1000)), stopped(1));
        assert_eq!(
            &c.observe_cpu().registers()[16..=18],
            &[u64::from(COLOR), 1, u64::from(OLD)]
        );
    }
    assert_eq!(immediate.stats(), late.stats());
    assert_eq!(immediate.state_digest(), late.state_digest());
}

// RGBA16, one 64-bit word from FB to the start of TMEM.
const LOAD: [[u32; 2]; 4] = [
    [0x3d10_0003, FB],
    [0x3510_0200, 0],
    [0x3300_0000, 3 << 12],
    [0x2900_0000, 0],
];

#[test]
fn a_texture_load_allows_a_read_but_blocks_an_overwrite() {
    let mut cpu = vec![];
    setup(&mut cpu);
    send(&mut cpu, &LOAD);
    let end = cpu.len() as u64;
    cpu.extend([0x8df0_0000, 0xade0_0000, 0x8df1_0000, STOP]); // LW, SW zero, LW
    let mut immediate = guest(&cpu, false);
    let mut late = guest(&cpu, true);
    for (c, expected) in [(&mut immediate, end), (&mut late, end + 1)] {
        let r = c.run(budget(1000));
        assert_eq!(
            (r.exit, r.retired),
            (ExecutionExit::RdpOutputPending, expected)
        );
        assert_eq!(c.observe_cpu().pc.0, CODE + 4 * expected);
        let draw = pending(c);
        assert!(draw.capture().commands.iter().eq(LOAD));
        let mut tmem = [0; RDP_TMEM_BYTES];
        assert!(draw.read_rdram(FB, &mut tmem[..8]));
        assert_eq!(&tmem[..8], OLD.to_be_bytes().repeat(2));
        draw.finish(RdpCompletion {
            tmem: Some(&tmem),
            ..RdpCompletion::default()
        })
        .unwrap();
        assert_eq!(c.run(budget(1000)), stopped(end + 3 - expected));
        assert_eq!(&c.observe_cpu().registers()[16..=17], &[u64::from(OLD), 0]);
        assert_eq!(c.observe_word(PhysicalAddress(FB)), Some(0));
        assert_eq!(c.rdp_state().unwrap().tmem, &tmem);
    }
    assert_eq!(immediate.stats(), late.stats());
    assert_eq!(immediate.state_digest(), late.state_digest());
}

// A host drawing writes pixels but cannot retire another CPU instruction.
// Check this also at the RSP submission above, which owes no CPU tick.
fn checkpoint_fill(c: &mut CartridgeCpu) {
    let before = c.replay_checkpoint().unwrap();
    draw_fill(c, OLD, COLOR);
    let changes = before.compare(&c.replay_checkpoint().unwrap()).unwrap_err();
    assert_eq!(changes.rdram_page_offsets, [FB]);
    assert_eq!(changes.expected_position, changes.observed_position);
    assert!(changes.registers.is_empty(), "{changes:?}");
}

#[test]
fn the_cpu_store_counts_once_on_both_sides_of_a_drawing() {
    let mut cpu = vec![];
    submit(&mut cpu);
    let end = cpu.len() as u64;
    cpu.extend([0x8df0_0000, STOP]);
    let mut now = guest(&cpu, false);
    let mut later = guest(&cpu, true);
    assert_eq!(now.run_to_field(1000).exit, ExecutionExit::RdpOutputPending);
    assert_eq!(later.run(budget(end)).exit, ExecutionExit::BudgetExhausted);
    assert_eq!(now.position(), super::position::at(end, 0));
    let state = now.state_digest();
    let before = now.replay_checkpoint().unwrap();
    assert_eq!(now.state_digest(), state);
    before.compare(&later.replay_checkpoint().unwrap()).unwrap();
    assert!(later.publish_rdp_output());
    before.compare(&later.replay_checkpoint().unwrap()).unwrap();
    checkpoint_fill(&mut now);
    checkpoint_fill(&mut later);
    let after = later.replay_checkpoint().unwrap();
    after.compare(&now.replay_checkpoint().unwrap()).unwrap();
    assert_eq!(now.run(budget(0)).retired, 0);
    after.compare(&now.replay_checkpoint().unwrap()).unwrap();
    for c in [&mut now, &mut later] {
        assert_eq!(c.run_to_field(10), stopped(1));
        assert_eq!(c.observe_cpu().register(16), Some(u64::from(COLOR)));
    }
    assert_eq!(now.state_digest(), later.state_digest());
}

#[test]
fn checkpoints_cannot_discard_a_deferred_or_pending_draw() {
    let mut cpu = vec![];
    submit(&mut cpu);
    let end = cpu.len() as u64;
    cpu.extend([0x8df0_0000, STOP]);
    let mut c = guest(&cpu, true);
    let before = c.snapshot_bytes().unwrap();
    assert_eq!(c.run(budget(end)).retired, end);
    assert!(c.pending_draw().unwrap().is_none());
    for deferred in [true, false] {
        let state = (c.state_digest(), c.stats());
        let mut fresh = boot(&cpu);
        assert!(fresh.set_rdp_output(RdpOutput::Host));
        assert!(c.snapshot_bytes().is_none());
        assert!(c.restore(&before).is_err());
        assert!(c.reset(fresh).is_err());
        assert_eq!((c.state_digest(), c.stats()), state);
        if deferred {
            assert!(c.publish_rdp_output());
            // Drain into the host and abandon the borrow.
            assert!(pending(&mut c).capture().commands.iter().eq(FILL));
        }
    }
    draw_fill(&mut c, OLD, COLOR);
    assert_eq!(c.run(budget(10)), stopped(1));
    assert_eq!(c.observe_cpu().register(16), Some(u64::from(COLOR)));
}

#[test]
fn a_completed_draw_restores_tmem_and_the_remaining_tick() {
    let mut cpu = vec![];
    setup(&mut cpu);
    send(&mut cpu, &LOAD);
    let first = cpu.len();
    // Clear the source, read it back and submit an independent fill.
    cpu.extend([
        0xade0_0000,
        0xade0_0004,
        0xade0_0008,
        0xade0_000c,
        0x8df0_0000,
    ]);
    send(&mut cpu, &FILL);
    let through_fill = (cpu.len() - first) as u64;
    cpu.extend([0x2411_0001, 0x8df2_0000, STOP]); // ADDIU s1, zero, 1 then LW s2, 0(t7)
    let mut writer = guest(&cpu, false);
    assert_eq!(
        writer.run(budget(100)).exit,
        ExecutionExit::RdpOutputPending
    );
    let draw = pending(&mut writer);
    assert!(draw.capture().commands.iter().eq(LOAD));
    let mut tmem = [0; RDP_TMEM_BYTES];
    assert!(draw.read_rdram(FB, &mut tmem[..8]));
    assert_eq!(&tmem[..8], OLD.to_be_bytes().repeat(2));
    draw.finish(RdpCompletion {
        tmem: Some(&tmem),
        ..RdpCompletion::default()
    })
    .unwrap();
    // The completion landed. No CPU request has paid the tick tail yet.
    let bytes = writer.snapshot_bytes().unwrap();
    let mut reader = guest(&cpu, true);
    reader.restore(&bytes).unwrap();
    assert_eq!(reader.rdp_state(), writer.rdp_state());
    assert_eq!(reader.rdp_state().unwrap().tmem, &tmem);
    // Only the reader defers the second submission past the ADDIU.
    // Both must publish before the load that needs its result.
    for (c, ahead) in [(&mut writer, 0), (&mut reader, 1)] {
        assert!(c.pending_draw().unwrap().is_none());
        let r = c.run(budget(100));
        assert_eq!(
            (r.exit, r.retired),
            (ExecutionExit::RdpOutputPending, through_fill + ahead)
        );
        draw_fill(c, 0, COLOR);
        assert_eq!(c.run(budget(10)), stopped(2 - ahead));
        assert_eq!(
            &c.observe_cpu().registers()[16..=18],
            &[0, 1, u64::from(COLOR)]
        );
        assert_eq!(c.rdp_state().unwrap().tmem, &tmem);
    }
    assert_eq!(reader.state_digest(), writer.state_digest());
}

#[test]
fn an_incomplete_capture_cannot_be_completed_or_drained_away() {
    let mut cpu = vec![0x3c0d_a410, 0x3c0b_0030, 0x3c0c_0031]; // DPC, 3 MiB, 3 MiB + 64 KiB
    // Fill the capture's 2^20 doubleword budget with NOPs from zeroed
    // RDRAM. The first draw then reaches the host without all its commands.
    for _ in 0..128 {
        cpu.extend([0xadab_0000, 0xadac_0004]);
    }
    submit(&mut cpu);
    let end = cpu.len() as u64;
    cpu.extend([0x8df0_0000, STOP]);
    let mut c = guest(&cpu, true);
    let r = c.run(budget(1000));
    assert_eq!((r.exit, r.retired), (ExecutionExit::RdpOutputPending, end));
    let before = c.state_digest();
    for _ in 0..2 {
        assert!(matches!(c.pending_draw(), Err(IncompleteCapture)));
        let retry = c.run(budget(1));
        assert_eq!(
            (retry.exit, retry.retired),
            (ExecutionExit::RdpOutputPending, 0)
        );
        assert_eq!(c.state_digest(), before);
    }
}

// Run the ordinary Rust fast engine with the host always drawing immediately.
fn ordinary_fills(
    cpu: &[u32],
    fills: [(&[[u32; 2]], u32); 2],
    hidden: &[u8],
) -> (exact::Machine, [u8; 32], u64) {
    let mut ordinary = exact::Machine::start_cartridge_ipl3(
        exact::CartridgeImage::from_bytes(cartridge(cpu)).unwrap(),
    )
    .unwrap();
    assert!(ordinary.set_rdp_output(exact::RdpOutput::Host));
    let request = exact::RunRequest {
        instruction_budget: 10_000_000,
        stop_at: Some(exact::VirtualAddress(CODE)),
        event_at: None,
    };
    assert_eq!(ordinary.run(request).exit, exact::ExecutionExit::ReachedPc);
    ordinary.set_engine(exact::Engine::Fast);
    let run = exact::RunRequest {
        instruction_budget: 100_000,
        stop_at: None,
        event_at: None,
    };
    for (commands, color) in fills {
        assert_eq!(
            ordinary.run(run).exit,
            exact::ExecutionExit::RdpOutputPending
        );
        let capture = ordinary.take_rdp_commands().unwrap();
        assert!(!capture.incomplete);
        assert!(capture.commands.iter().eq(commands));
        ordinary
            .finish_rdp_submission(exact::RdpCompletion {
                writes: &[exact::RdpWrite {
                    address: FB,
                    bytes: &color.to_be_bytes().repeat(hidden.len() / 2),
                }],
                hidden: &[exact::RdpHiddenWrite {
                    address: FB,
                    values: hidden,
                }],
                tmem: None,
            })
            .unwrap();
    }
    // One cold load beside the drawing, before the next device access.
    let cut = ordinary.run(exact::RunRequest {
        instruction_budget: 2,
        ..run
    });
    assert_eq!(cut.exit, exact::ExecutionExit::BudgetExhausted);
    assert_eq!(cut.retired, 2);
    let after_load = ordinary.state_digest();
    let control = ordinary.run(run);
    assert_eq!(
        control.exit,
        exact::ExecutionExit::UnsupportedInstruction { word: STOP }
    );

    (ordinary, after_load, control.retired)
}

// Two fills of the same area. Only the second ends with SYNC_FULL.
// Compare the ordinary fast engine publishing each with C publishing both
// by host request. Every pixel of the first fill is overwritten.
fn batched(height: u32) -> (u64, u64) {
    const WIDTH: u32 = 64;
    const SECOND: u32 = 0x2469_7234;
    let mut list = FILL;
    list[0][0] = 0x3f10_0000 | (WIDTH - 1);
    list[2][1] = (WIDTH * 4) << 12 | (height * 4);
    list[5][0] = 0x3600_0000 | ((WIDTH - 1) * 4) << 12 | ((height - 1) * 4);
    let first = &list[..6];
    let mut second = list;
    second[4][1] = SECOND;
    let mut cpu = vec![
        0x3c08_a430,
        0x2409_0800,
        0xad09_0000, // clear the DP interrupt
        0x2411_0000, // clear the poll count
    ];
    setup(&mut cpu);
    send(&mut cpu, first);
    send(&mut cpu, &second);
    let through_draws = cpu.len() as u64;
    cpu.extend([
        0x3c0b_8030,
        0x8d73_0000, // cold data line outside the drawing footprint
        0x8d74_0010, // next line, after the host pause
        0x8d09_0008,
        0x3129_0020, // DP in MI_INTR
        0x1120_fffd,
        0x2631_0001, // wait, counting laps
        0x8db2_0018, // DPC_PIPEBUSY counter
        0x8df0_0000, // last fill color
        STOP,
    ]);
    let pairs = (WIDTH * height / 2) as usize;
    let hidden = [3, 0].repeat(pairs);
    let (ordinary, after_load, remaining) =
        ordinary_fills(&cpu, [(first, COLOR), (&second, SECOND)], &hidden);

    let mut c = guest(&cpu, true);
    let r = c.run(budget(through_draws));
    assert_eq!(
        (r.exit, r.retired),
        (ExecutionExit::BudgetExhausted, through_draws)
    );
    let fills = c.stats().data_fills;
    let cut = c.run(budget(2));
    assert_eq!((cut.exit, cut.retired), (ExecutionExit::BudgetExhausted, 2));
    assert_eq!(c.stats().data_fills, fills + 1);
    assert!(c.pending_draw().unwrap().is_none());
    let before = c.observe_cpu();
    assert!(c.publish_rdp_output());
    assert!(!c.publish_rdp_output());
    let draw = pending(&mut c);
    assert_eq!(draw.capture().submission_boundaries, [first.len()]);
    assert!(
        draw.capture()
            .commands
            .iter()
            .eq(first.iter().chain(&second))
    );
    draw.finish(RdpCompletion {
        writes: &[RdpWrite {
            address: FB,
            bytes: &SECOND.to_be_bytes().repeat(pairs),
        }],
        hidden: &[RdpHiddenWrite {
            address: FB,
            values: &hidden,
        }],
        tmem: None,
    })
    .unwrap();
    assert_eq!(c.observe_cpu(), before);
    // The debt for the first fill belongs to the next device catch-up.
    // It is still in the fast engine's digest across this host publication.
    assert_eq!(c.state_digest(), after_load);
    let next = c.run(budget(1));
    assert_eq!(
        (next.exit, next.retired),
        (ExecutionExit::BudgetExhausted, 1)
    );
    assert_eq!(c.stats().data_fills, fills + 2);
    assert_eq!(c.run(budget(100_000)), stopped(remaining - 1));
    assert_eq!(c.observe_cpu().register(16), Some(u64::from(SECOND)));
    assert_eq!(
        c.observe_cpu().time.ticks(),
        ordinary.observe_cpu().time.ticks()
    );
    assert_eq!(
        c.observe_cpu().registers(),
        ordinary.observe_cpu().registers()
    );
    assert_eq!(c.state_digest(), ordinary.state_digest());
    (
        c.observe_cpu().register(17).unwrap(),
        c.observe_cpu().register(18).unwrap(),
    )
}

#[test]
fn a_host_flush_keeps_both_passes_and_the_guest_drawing_cost() {
    let small = batched(2);
    let large = batched(64);
    assert!(
        large.0 > small.0 && large.1 > small.1,
        "{small:?} {large:?}"
    );
}

#[test]
fn bus_records_a_retired_submission_and_a_retried_external_fetch_once() {
    use super::{bus, position::at};
    use pinch64_hybrid_machine::{BusEvent, SoftwareException};
    // Execute LW s0, 0(t7) from DMEM, then SYSCALL. The load cannot
    // retire before drawing. The syscall commits a fetch, but no word.
    let mut cpu = vec![0x3c08_a400];
    rsp::write(&mut cpu, 8, 0, &[0x8df0_0000, 0x0000_000c]);
    submit(&mut cpu);
    let end = cpu.len() as u64;
    cpu.extend([0x0100_0008, 0]); // JR t0 and slot
    let pc = 0xffff_ffff_a400_0000;
    for defer in [false, true] {
        let mut c = guest(&cpu, defer);
        let sink = bus::record(&mut c);
        let paused = if defer { end + 2 } else { end };
        assert_eq!(c.run(budget(1000)).exit, ExecutionExit::RdpOutputPending);
        assert_eq!(c.position(), at(paused, 0));
        assert!(c.checkpoint_bus_log());
        let rejected = pending(&mut c).finish(RdpCompletion {
            writes: &[RdpWrite {
                address: FB + 24,
                bytes: &[0xff; 4],
            }],
            hidden: &[RdpHiddenWrite {
                address: FB,
                values: &[4],
            }],
            tmem: None,
        });
        assert_eq!(
            rejected,
            Err(RdpCompletionError::InvalidHidden { address: FB })
        );
        assert_eq!(c.run(budget(1)).exit, ExecutionExit::RdpOutputPending);
        draw_fill(&mut c, OLD, COLOR);
        assert_eq!(
            c.run(budget(1000)).exit,
            ExecutionExit::SoftwareExceptionDelivered {
                exception: SoftwareException::Syscall
            }
        );
        assert_eq!(c.observe_cpu().register(16), Some(u64::from(COLOR)));
        let (id, _, trace) = bus::finish(&mut c, sink);
        assert_eq!(id.at, at(end + 3, 1));
        // Two DMEM stores, DPC_START, DPC_END, pixel write, two fetches.
        assert_eq!(trace.len(), 7);
        assert_eq!(
            trace[3..],
            [
                (
                    1,
                    at(end - 1, 0),
                    BusEvent::Store {
                        pc: CODE + 4 * (end - 1),
                        physical: 0x0410_0004,
                        width: 4,
                        bytes: 0x10_0038u32.to_be_bytes().to_vec(),
                    }
                ),
                (
                    1,
                    at(paused, 0),
                    BusEvent::Write {
                        offset: FB,
                        bytes: COLOR.to_be_bytes().repeat(4)
                    }
                ),
                (
                    1,
                    at(end + 2, 0),
                    BusEvent::Fetch {
                        pc,
                        physical: 0x0400_0000,
                        word: 0x8df0_0000
                    }
                ),
                (
                    1,
                    at(end + 3, 0),
                    BusEvent::Fetch {
                        pc: pc + 4,
                        physical: 0x0400_0004,
                        word: 0x0000_000c
                    }
                ),
            ]
        );
    }
}

#[test]
fn bus_distinguishes_a_latched_watch_from_the_completed_retry() {
    use super::{bus, position::at};
    use pinch64_hybrid_machine::BusEvent;
    let word = 0x8df0_0000; // LW s0, 0(t7) from DMEM
    let pc = 0xffff_ffff_a400_0000;
    let mut cpu = vec![0x3c08_a400];
    rsp::write(&mut cpu, 8, 0, &[word]);
    cpu.extend([
        0x3c0a_0020,
        0x354a_0002,
        0x408a_9000, // WatchLo, reads of the color image
        0x240b_0002,
        0x408b_6000, // EXL
    ]);
    submit(&mut cpu);
    cpu.extend([0x0100_0008, 0]);
    let mut c = guest(&cpu, true);
    assert_eq!(c.run(until(pc)).exit, ExecutionExit::ReachedPc);
    let position = c.position();
    let sink = bus::record(&mut c);
    assert_eq!(c.run(budget(1)).exit, ExecutionExit::RdpOutputPending);
    assert!(c.checkpoint_bus_log());
    assert_eq!(c.run(budget(1)).exit, ExecutionExit::RdpOutputPending);
    assert_eq!(c.position(), position);
    draw_fill(&mut c, OLD, COLOR);
    assert_eq!(c.run(budget(1)).retired, 1);
    assert_eq!(c.observe_cpu().register(16), Some(COLOR.into()));
    let (id, _, trace) = bus::finish(&mut c, sink);
    assert_eq!((id.checkpoints, id.at), (2, at(position.retired + 1, 0)));
    let fetch = BusEvent::Fetch {
        pc,
        physical: 0x0400_0000,
        word,
    };
    assert_eq!(
        trace,
        [
            (1, position, fetch.clone()),
            (
                1,
                position,
                BusEvent::WatchLatched {
                    pc,
                    address: 0xffff_ffff_8020_0000,
                    store: false
                }
            ),
            (
                1,
                position,
                BusEvent::Write {
                    offset: FB,
                    bytes: COLOR.to_be_bytes().repeat(4)
                }
            ),
            (1, position, fetch),
        ]
    );
}

#[test]
fn a_deferred_code_page_excludes_reference_coverage_until_publication() {
    use super::functions::{prepare, share};
    // The color image shares a 4 KiB page with the function, but no
    // instruction bytes. Only the actual load should force publication.
    let fb = 0x10fc0;
    let mut cpu = vec![0x3c0e_8010, 0x3c0f_8001, 0x35ef_0fc0];
    rsp::write(&mut cpu, 15, 0, &[OLD; 4]);
    let mut fill = FILL;
    fill[0][1] = fb;
    send(&mut cpu, &fill);
    let submitted = cpu.len() as u64;
    cpu.extend([
        0x2408_0002,
        0x4088_9000, // WatchLo forces steps from here until cleared
        0x8df0_0000, // LW s0, 0(t7)
        0x4080_9000,
        0x2411_002a,
        STOP,
    ]);
    let mut c = guest(&cpu, true);
    c.set_cpu_functions(Some(prepare(super::LOAD, &cpu)));
    for _ in 0..2 {
        assert_eq!(c.run(budget(1000)).exit, ExecutionExit::RdpOutputPending);
        // DPC_START and DPC_END are inside. MTC0 sees the read guard.
        share(&c, [submitted - 2, 1, 2, 1]);
    }
    draw_at(&mut c, fb, OLD, COLOR);
    assert_eq!(c.run(budget(1000)), stopped(3));
    assert_eq!(
        &c.observe_cpu().registers()[16..=17],
        &[u64::from(COLOR), 42]
    );
    share(&c, [submitted - 1, 1, 4, 1]);
}
