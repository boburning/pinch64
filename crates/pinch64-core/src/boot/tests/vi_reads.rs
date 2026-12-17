// SPDX-License-Identifier: GPL-3.0-or-later

use super::{CACHED_CODE, UNCACHED_CODE, run_probe, stall_probe};
use crate::ri::RowAccess;
use crate::{
    ExecutionExit, GuestTime, Machine, PhysicalAddress, RdpOutput, RunRequest, Snapshot,
    VirtualAddress,
};

fn video_probe(program: &[u32], origin: u32, horizontal: u32, vertical: u32) -> Machine {
    let mut m = stall_probe(CACHED_CODE, program);
    let vi = m.vi.as_mut().unwrap();
    for (reg, value) in [
        (1, origin),
        (2, 320),
        (6, 525),
        (7, 3093),
        (8, 3093),
        (9, horizontal),
        (10, vertical),
        (12, 0x200),
        (13, 0x400),
        (0, 2),
    ] {
        vi.write(reg, value);
    }
    m
}

#[test]
fn vertical_window_displaces_the_primed_page_only_once_with_horizontal_closed() {
    // Accu64 #1509. Keep both demands on one line, after the same
    // register-only delay. Use a second installed bank for the far origin.
    for (origin, vertical, first) in [
        (0x1a_4400, 0x0002_0008, 21..=22),
        (0x1a_4400, 0x03ff_0000, 17..=18),
        (0x2a_4400, 0x0002_0008, 17..=18),
        (0x2a_4400, 0x03ff_0000, 17..=18),
    ] {
        let mut m = video_probe(
            &[
                0xbe74_0020, // Fill I before the prime
                0x8c88_040c, // lw t0, 1036(a0)
                0x24a5_ffff, // addiu a1, a1, -1
                0x14a0_fffe, // bnez a1, -2
                0,
                0x4009_4800, // mfc0 t1, Count
                0x8c8a_0000, // lw t2, 0(a0)
                0x394b_5e37, // xori t3, t2, 0x5e37
                0x400c_4800, // mfc0 t4, Count
                0x8c8d_0000, // lw t5, 0(a0)
                0x39ae_5e37, // xori t6, t5, 0x5e37
                0x400f_4800, // mfc0 t7, Count
            ],
            origin,
            0,
            vertical,
        );
        m.cpu.gpr[19] = CACHED_CODE;
        m.cpu.gpr[4] = UNCACHED_CODE + 0x1a_2000;
        m.cpu.gpr[5] = 1800;
        m.ram[0x1a_240f] = 0x4b;
        m.ram[0x1a_2003] = 0x36;
        assert_eq!(run_probe(&mut m, 5409).retired, 5409);
        assert_eq!(m.video_registers().unwrap()[4], 2);
        let g = &m.cpu.gpr;
        assert_eq!((g[8], g[11], g[14]), (0x4b, 0x5e01, 0x5e01));
        assert!(first.contains(&(g[12] - g[9])));
        assert!((17..=18).contains(&(g[15] - g[12])));
    }
}

fn until(tick: u64) -> RunRequest {
    RunRequest {
        instruction_budget: 10_000,
        stop_at: None,
        event_at: Some(GuestTime::from_ticks(tick)),
    }
}

fn history(m: &Machine, address: u32) -> Option<RowAccess> {
    m.ri.as_ref()
        .unwrap()
        .clone()
        .read_fill(PhysicalAddress(address), address as usize)
}

// The first line starts at VI clock 2048. Two groups of 16 pixels
// at half scale put the third group at dot 108 + 64. NTSC CPU tick
// ceil((2048 + 4 * 172) * 93750000 / 48681818) = 5269.
const THIRD: u64 = 5269;

#[test]
fn a_zero_length_leap_has_no_read_interval_but_both_lines_advance_refresh() {
    // Line one would touch bank one. The 640-byte stride puts line
    // two in bank two if it is still inside the vertical window.
    for (leap, end, current, bank, first, second) in [
        (1, 4, 2, 0x007f_3634, true, false),
        (0, 4, 4, 0x007e_3634, false, false),
        (0, 6, 4, 0x007e_3634, false, true),
    ] {
        let mut m = video_probe(&[0x1000_ffff, 0], 0x1f_ffc0, 0, 0x0002_0000 | end);
        m.vi.as_mut().unwrap().write(8, leap);
        let refresh = PhysicalAddress(0x0470_0010);
        assert!(m.ri.as_mut().unwrap().write_word(refresh, 0x007e_3634));
        // 2,048 NTSC VI clocks. A one-clock leap ends at tick 3946.
        m.run(until(3944));
        assert_eq!(m.video_registers().unwrap()[4], current);
        assert_eq!(m.ri.as_ref().unwrap().read_word(refresh), Some(bank));
        assert_eq!(history(&m, 0x10_0000), first.then_some(RowAccess::Change));
        assert_eq!(history(&m, 0x20_1000), second.then_some(RowAccess::Change));
    }
}

#[test]
fn a_dma_on_the_group_tick_leaves_history_unknown_until_the_next_read() {
    let mut m = video_probe(&[0x1000_ffff, 0], 0x1f_ffc0, 0x006c_02ec, 0x0002_0008);
    // The single SP beat lands 25 ticks after RD_LEN.
    m.run(until(THIRD - 25));
    assert_eq!(history(&m, 0x10_0000), Some(RowAccess::Change));
    let sp = m.rsp.as_mut().unwrap();
    assert!(sp.write_reg(PhysicalAddress(0x0404_0000), 0x800));
    assert!(sp.write_reg(PhysicalAddress(0x0404_0004), 0x10_1000));
    assert!(sp.write_reg(PhysicalAddress(0x0404_0008), 7));
    m.run(until(THIRD));
    assert!(!m.rsp.as_ref().unwrap().dma_active());
    assert_eq!(history(&m, 0x10_0000), None);
    assert_eq!(history(&m, 0x20_1000), None);
    // Dot 204 is VI clock 2864.
    m.run(until(5515));
    assert_eq!(history(&m, 0x20_1000), None);
    m.run(until(5516));
    assert_eq!(history(&m, 0x20_1000), Some(RowAccess::Change));
}

#[cfg(feature = "native-cpu")]
#[test]
fn a_generated_loop_can_span_reads_only_without_a_competing_transfer() {
    for store in [false, true] {
        let program = if store {
            [0xac88_0000, 0x1485_fffe, 0x2484_0004] // SW, BNE, ADDIU
        } else {
            [0x2484_0004, 0x1485_fffe, 0] // ADDIU, BNE, NOP
        };
        let mut m = video_probe(&program, 0x1a_4400, 0x006c_02ec, 0x0002_0008);
        m.cpu.gpr[4] = UNCACHED_CODE + 0x10_0000;
        m.cpu.gpr[5] = UNCACHED_CODE + 0x11_0000;
        m.cpu.gpr[8] = 0x1020_3040;
        m.run_integer_ir(until(5023));
        assert_eq!(history(&m, 0x10_0000), Some(RowAccess::Change));
        let cut = if store {
            // Stop at the end of a batch. A trailing ordinary store
            // could otherwise hide a read committed after the batch.
            m.run_integer_ir(until(THIRD - 40));
            for _ in 0..3 {
                if m.cpu.pc == VirtualAddress(CACHED_CODE) {
                    break;
                }
                run_probe(&mut m, 1);
            }
            assert_eq!(m.cpu.pc, VirtualAddress(CACHED_CODE));
            RunRequest {
                instruction_budget: 33,
                stop_at: None,
                event_at: None,
            }
        } else {
            until(THIRD + 60)
        };
        let saved = m.snapshot();
        let report = m.run_integer_ir(cut).run;
        assert!((THIRD + 1..5516).contains(&m.cpu.time.ticks()));
        if let Some(at) = cut.event_at {
            assert_eq!(report.exit, ExecutionExit::EventDue { at });
        } else {
            assert_eq!(report.retired, cut.instruction_budget);
        }
        // A store after the third group displaces the VI page again.
        assert_eq!(
            history(&m, 0x10_0000),
            (!store).then_some(RowAccess::Change)
        );
        let expected = m.state_digest();
        m.restore_owned(saved);
        let mut engine = crate::NativeCpu::default();
        assert_eq!(m.run_native(cut, &mut engine), report);
        assert_eq!(m.state_digest(), expected);
        let stats = engine.stats();
        if store {
            assert!(stats.writes > 0);
        } else {
            // More than one VI group interval per generated entry.
            assert!(stats.retired > 247 * stats.entries);
        }
    }
}

#[test]
fn a_scanline_crosses_banks_without_advancing_refresh_or_moving_the_beam() {
    let mut m = video_probe(&[0x1000_ffff, 0], 0x1f_ffc0, 0x006c_02ec, 0x0002_0008);
    let refresh = PhysicalAddress(0x0470_0010);
    assert!(m.ri.as_mut().unwrap().write_word(refresh, 0x007e_3634));
    let before = until(THIRD - 1);
    assert_eq!(
        m.run(before).exit,
        ExecutionExit::EventDue {
            at: before.event_at.unwrap()
        }
    );
    assert_eq!(history(&m, 0x10_0000), Some(RowAccess::Change));
    assert_eq!(history(&m, 0x20_1000), None);
    // A mid-line origin change applies to the next line.
    m.vi.as_mut().unwrap().write(1, 0x30_0000);
    let saved = Snapshot::from_bytes(&m.snapshot_bytes(), &m).unwrap();
    let after = until(THIRD);
    let report = m.run(after);
    assert_eq!(
        report.exit,
        ExecutionExit::EventDue {
            at: after.event_at.unwrap()
        }
    );
    assert_eq!(history(&m, 0x20_1000), Some(RowAccess::Change));
    assert_eq!(history(&m, 0x20_0000), None); // no presumed fast CPU fill
    assert_eq!(history(&m, 0x30_1000), None);
    assert_eq!(m.video_registers().unwrap()[4], 2);
    assert_eq!(m.ri.as_ref().unwrap().read_word(refresh), Some(0x007f_3634));
    let expected = m.state_digest();
    m.restore(&saved);
    assert_eq!(m.run_integer_ir(after).run, report);
    assert_eq!(m.state_digest(), expected);
    #[cfg(feature = "native-cpu")]
    {
        m.restore_owned(saved);
        assert_eq!(
            m.run_native(after, &mut crate::NativeCpu::default()),
            report
        );
        assert_eq!(m.state_digest(), expected);
    }
    m.run(until(9901));
    assert_eq!(m.video_registers().unwrap()[4], 4);
    assert_eq!(history(&m, 0x30_1000), Some(RowAccess::Change));
    assert_eq!(m.ri.as_ref().unwrap().read_word(refresh), Some(0x007e_3634));
}

#[test]
fn a_cpu_submission_can_owe_a_video_read_on_the_same_tick_after_application() {
    let mut m = video_probe(
        &[
            0xac85_0000, // sw a1, DPC_START(a0)
            0x1000_ffff,
            0,
            0xac86_0004, // sw a2, DPC_END(a0)
        ],
        0x1f_ffc0,
        0x006c_02ec,
        0x0002_0008,
    );
    m.cpu.gpr[4..7].copy_from_slice(&[UNCACHED_CODE + 0x0410_0000, 0x2000, 0x2008]);
    m.ram[0x2000] = 0x34; // LoadTile, no RDRAM write
    assert!(m.set_rdp_output(RdpOutput::Host));
    m.run(until(THIRD - 1));
    assert_eq!(m.cpu.time.ticks(), THIRD - 1);
    // Put the warmed submitting store on the transfer tick.
    m.cpu.pc = VirtualAddress(CACHED_CODE + 12);
    m.cpu.delay_slot = None;
    let request = until(THIRD);
    assert_eq!(m.run(request).exit, ExecutionExit::RdpOutputPending);
    assert_eq!(m.cpu.time.ticks(), THIRD);
    assert_eq!(history(&m, 0x20_1000), None);
    m.complete_rdp(&[]).unwrap();
    let saved = Snapshot::from_bytes(&m.snapshot_bytes(), &m).unwrap();
    let report = m.run(request);
    assert_eq!(report.retired, 0);
    assert_eq!(
        report.exit,
        ExecutionExit::EventDue {
            at: request.event_at.unwrap()
        }
    );
    assert_eq!(history(&m, 0x20_1000), Some(RowAccess::Change));
    let expected = m.state_digest();
    m.restore_owned(saved);
    assert_eq!(m.run(request), report);
    assert_eq!(m.state_digest(), expected);
}

#[test]
fn a_cpu_submission_on_a_picture_line_takes_the_scanout_upload_contention() {
    // SetTextureImage, LoadSync, a 3,200-byte width-one RGBA16 LoadBlock
    // and FullSync, written on line 0 inside the vertical window. With
    // H_START open the upload takes 301 more ticks (dp/texture.rs),
    // which DPC_TMEM counts at 2:3, 200 or 201 by phase.
    let settled = |horizontal| {
        let mut m = video_probe(
            &[
                0xac85_0000, // sw a1, DPC_START(a0)
                0xac86_0004, // sw a2, DPC_END(a0)
                0x1000_ffff,
                0,
            ],
            0x1f_ffc0,
            horizontal,
            0x0000_0008,
        );
        assert_eq!(m.vi.as_ref().unwrap().picture_line(), horizontal != 0);
        m.cpu.gpr[4..7].copy_from_slice(&[UNCACHED_CODE + 0x0410_0000, 0x2000, 0x2020]);
        for (at, word) in [
            0x3d10_0000_0010_0000u64,
            0x2600_0000_0000_0000,
            0x3300_0000_0763_f103,
            0x2900_0000_0000_0000,
        ]
        .into_iter()
        .enumerate()
        {
            m.ram[0x2000 + 8 * at..][..8].copy_from_slice(&word.to_be_bytes());
        }
        assert!(m.set_rdp_output(RdpOutput::Host));
        while m.run(until(20_000)).exit == ExecutionExit::RdpOutputPending {
            m.complete_rdp(&[]).unwrap();
        }
        m.dp.as_ref().unwrap().read(0x1c, m.cpu.time).unwrap()
    };
    let added = settled(0x006c_02ec) - settled(0);
    assert!((200..=201).contains(&added), "{added}");
}

#[test]
fn an_rsp_submission_on_a_picture_line_takes_the_scanout_upload_contention() {
    // The list above, written through the RSP's COP0 DPC port instead.
    use crate::rsp::DpcPort;
    let settled = |horizontal| {
        let mut m = video_probe(&[0x1000_ffff, 0], 0x1f_ffc0, horizontal, 0x0000_0008);
        assert_eq!(m.vi.as_ref().unwrap().picture_line(), horizontal != 0);
        for (at, word) in [
            0x3d10_0000_0010_0000u64,
            0x2600_0000_0000_0000,
            0x3300_0000_0763_f103,
            0x2900_0000_0000_0000,
        ]
        .into_iter()
        .enumerate()
        {
            m.ram[0x2000 + 8 * at..][..8].copy_from_slice(&word.to_be_bytes());
        }
        assert!(m.set_rdp_output(RdpOutput::Host));
        let dmem = crate::sp_memory::SpLocalMemory::default();
        let (_, mut port) = m.rsp_with_dpc().unwrap();
        assert!(port.write(0, 0x2000, &dmem, [None; 2]));
        assert!(port.write(4, 0x2020, &dmem, [None; 2]));
        assert_eq!(m.take_rdp_commands().unwrap().commands.len(), 4);
        m.complete_rdp(&[]).unwrap();
        let later = GuestTime::from_ticks(m.cpu.time.ticks() + 20_000);
        m.dp.as_ref().unwrap().read(0x1c, later).unwrap()
    };
    let added = settled(0x006c_02ec) - settled(0);
    assert!((200..=201).contains(&added), "{added}");
}
