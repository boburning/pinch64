// SPDX-License-Identifier: GPL-3.0-or-later

//! Fill-cycle rectangle service in guest CPU clocks.

use super::texture::COMMAND_TICKS;

/// Time after issue for an ordinary RGBA FillRectangle in fill cycle.
/// Only the timing estimate uses this coverage. Rendering, readback and
/// dependency tracking still see the complete original command.
pub(super) fn extra_ticks(
    [far, near]: [u32; 2],
    color: [u32; 2],
    modes: [u32; 2],
    [start, end]: [u32; 2],
) -> u64 {
    // Skip other cycles, Z or image reads, interlacing and subpixels.
    if modes[0] >> 20 & 3 != 3
        || modes[1] & 0x70 != 0
        || end & (1 << 25) != 0
        || (far | near | start | end) & 0x3003 != 0
    {
        return 0;
    }
    // N64Research ac4def44 rdp_timing_005 cases 7 and 14, 1x240 fills.
    let (bytes, startup) = match color[0] >> 19 & 0x1f {
        2 => (2, 20),
        3 => (4, 22),
        _ => return 0,
    };
    // Fill includes the last pixel. The scissor's end is exclusive.
    let span = |shift: u32| {
        let pixel = |word: u32| u64::from((word >> shift) & 0x3ff);
        let first = pixel(near).max(pixel(start));
        let limit = (pixel(far) + 1).min(pixel(end));
        (first, limit.saturating_sub(first))
    };
    let (x, width) = span(14);
    let (y, height) = span(2);
    if width == 0 || height == 0 {
        return 0;
    }
    let stride = u64::from((color[0] & 0x3ff) + 1) * bytes;
    let base = u64::from(color[1]) & !(bytes - 1);
    let address = base + stride * y + x * bytes;
    service(address, stride, width * bytes, height, startup) - COMMAND_TICKS
}

/// A row's nominal service combines the fill unit's one doubleword per
/// RCP clock with a cost for each 64-byte block touched. The 2,400 blocks
/// in FEG1's 320x240 RGBA16 clear take 66,293 CPU clocks including issue
/// (see the MI and DPC notes). Keep the fractions until the last row.
fn service(address: u64, stride: u64, width: u64, height: u64, startup: u64) -> u64 {
    const BLOCKS: u64 = 320 * 240 * 2 / 64;
    const PAGE_BYTES: u64 = 2_048;
    const SCALE: u64 = BLOCKS * PAGE_BYTES;
    const WORD: u64 = 3 * SCALE / 2;
    const BLOCK: u64 = 66_293 * (SCALE / BLOCKS) - 8 * WORD;

    // FEG1's 64x64 stride contrast is about ten clocks per 2 KiB
    // skipped between lines. Charge at most one new page per gap.
    let gap = stride.saturating_sub(width).min(PAGE_BYTES) * 10 * (SCALE / PAGE_BYTES);

    // Only the address within a block matters. At most 32 distinct
    // offsets for RGBA16, 16 for RGBA32, usually just one.
    let period = 64 >> stride.trailing_zeros().min(6);
    let mut total = 0;
    for row in 0..height.min(period) {
        let offset = (address + stride * row) % 64;
        let words = (offset % 8 + width).div_ceil(8);
        let blocks = (offset + width).div_ceil(64);
        // Short writes have a setup floor. N64Research cases 3 and 7
        // give about 2.5 clocks per further doubleword in the first block.
        let first_words = words.min(8 - offset / 8);
        let first = startup * SCALE + (first_words - 1) * (5 * SCALE / 2);
        let stream = words * WORD + BLOCK;
        let cost = |skip| (blocks - 1) * BLOCK + first.max(stream + skip);
        let mut lines = (height - row).div_ceil(period);
        if row == 0 {
            total += cost(0);
            lines -= 1;
        }
        total += cost(gap) * lines;
    }
    (total + SCALE / 2) / SCALE
}

#[cfg(test)]
mod tests {
    use crate::dp::{Dpc, GuestTime, OutputStage, RdpOutput, Source, Submitter};

    const COLOR: u64 = 0xff10_013f_001f_4580;
    const SCISSOR: u64 = 0xed00_0000_0050_03c0;
    const FILL: u64 = 0xef30_0000_0000_0000;
    const PIPE: u64 = 0xe700_0000_0000_0000;
    const FULL: u64 = 0xe900_0000_0000_0000;

    fn submit(dp: &mut Dpc, tick: u64, list: &[u64]) {
        submit_beside(None, dp, tick, list);
    }

    fn submit_beside(vi: Option<&crate::vi::Vi>, dp: &mut Dpc, tick: u64, list: &[u64]) {
        let fetch = |at: u32, _| Some(list[at as usize / 8].to_be_bytes());
        let time = GuestTime::from_ticks(tick);
        assert!(dp.write(
            4,
            list.len() as u32 * 8,
            time,
            fetch,
            Source {
                submitter: Submitter::Cpu,
                vi
            },
            None
        ));
        // This tests the interface only. Complete the publication handshake.
        dp.stage = OutputStage::Idle;
    }

    fn start() -> Dpc {
        let mut dp = Dpc {
            output: RdpOutput::Host,
            ..Dpc::default()
        };
        assert!(dp.write(
            0,
            0,
            GuestTime::from_ticks(0),
            |_, _| None,
            Submitter::Cpu.into(),
            None
        ));
        dp
    }

    fn bracket(ticks: u64, low: u64, high: u64) {
        assert!(
            (low * 2..=high * 2).contains(&ticks),
            "{ticks} ticks outside {low}..={high} Count"
        );
    }

    fn fills(count: usize, height: u64, strips: bool) -> Vec<u64> {
        let mut list = vec![COLOR, SCISSOR, FILL, PIPE];
        for i in 0..count {
            let top = if strips { (i % 4) as u64 * height } else { 0 };
            let rectangle = 0xf64f_c000_0000_0000 | ((top + height - 1) << 34) | (top << 2);
            let ink = if i + 1 == count || strips && i >= 4 {
                0xbde7_bde7
            } else if strips || i % 2 == 0 {
                0x9c67_9c67
            } else {
                0x24a3_24a3
            };
            list.extend([0xf700_0000_0000_0000 | ink, rectangle, PIPE]);
        }
        list.push(FULL);
        list
    }

    #[test]
    fn rectangle_area_and_packet_count_delay_raw_dp_after_terminal_current() {
        // Accu64 3aba06e2, qualification/rdp-raster.md, #386. Measured
        // Count brackets from END, not the ROM's broader acceptance bands.
        let mut full_pair = 0;
        for (count, height, strips, cursor_lo, cursor_hi, low, high) in [
            (2, 60, false, 8, 51, 16_721, 16_875),
            (8, 60, false, 34, 77, 66_654, 67_324),
            (2, 240, false, 0, 67, 66_449, 67_010),
            (8, 240, false, 34, 77, 265_530, 267_796),
            (8, 60, true, 34, 117, 66_618, 67_228),
        ] {
            let list = fills(count, height, strips);
            let mut dp = start();
            submit(&mut dp, 0, &list);
            let terminal = (0..=2 * cursor_hi)
                .find(|&t| dp.read(8, GuestTime::from_ticks(t)) == Some(list.len() as u32 * 8))
                .unwrap();
            bracket(terminal, cursor_lo, cursor_hi);
            let edge = dp.next_due().unwrap();
            bracket(edge, low, high);
            dp.advance(GuestTime::from_ticks(edge - 1));
            assert!(dp.pipe_busy() && !dp.interrupt_pending());
            dp.advance(GuestTime::from_ticks(edge));
            assert!(!dp.pipe_busy() && dp.interrupt_pending());
            if count == 2 && height == 240 {
                full_pair = edge;
            }
            if strips {
                bracket(edge - full_pair, 148, 239);
            }
        }
    }

    #[test]
    fn exceeding_guest_time_leaves_the_whole_fill_list_unsubmitted() {
        let mut dp = start();
        let list = [COLOR, SCISSOR, FILL, FULL, 0xf64f_c3bc_0000_0000];
        // SyncFull fits. The later rectangle would cross the time limit.
        let now = GuestTime::from_ticks(u64::MAX - 200);
        assert!(!dp.write(
            4,
            list.len() as u32 * 8,
            now,
            |at, _| Some(list[at as usize / 8].to_be_bytes()),
            Submitter::Cpu.into(),
            None,
        ));
        assert!(dp.cursor.start_pending);
        assert_eq!(dp.cursor.current, 0);
        assert_eq!(dp.next_due(), None);
        assert!(!dp.pipe_busy() && !dp.output_pending());
        assert!(dp.take_capture().commands.is_empty());
        assert!(dp.state.is_power_on());
    }

    #[test]
    fn short_end_extensions_reach_current_while_fills_are_still_busy() {
        // FEP1, stopped VI. Same 29 doublewords either together or in four
        // offers 2,048 Count apart. The final offer has only seven words.
        let list = fills(8, 240, false);
        let mut single = start();
        submit(&mut single, 0, &list);
        let edge = single.next_due().unwrap();
        bracket(edge, 265_576, 265_604);

        let mut paced = start();
        for (i, end) in [10, 16, 22, 29].into_iter().enumerate() {
            let t = i as u64 * 4096;
            paced.advance(GuestTime::from_ticks(t));
            submit(&mut paced, t, &list[..end]);
            if end < list.len() {
                assert_eq!(paced.next_due(), None);
                let now = GuestTime::from_ticks(t + 1024);
                paced.advance(now);
                paced = paced.snapshot(now);
                assert!(paced.valid_completion(now.ticks()));
            }
        }
        let last = 3 * 4096;
        let terminal = (last..=edge)
            .find(|&t| paced.read(8, GuestTime::from_ticks(t)) == Some(232))
            .unwrap();
        bracket(terminal - last, 5, 46);
        // Paired first-END contrast on console: -9..+68 Count. All offers
        // reach the model before use, so there is no extra service.
        assert_eq!(paced.next_due(), Some(edge));
        assert!(paced.pipe_busy());
    }

    #[test]
    fn a_short_extension_can_only_use_the_space_left_in_its_group() {
        // Keep two fills in flight and extend the initial ten words to 31.
        // As in LBI1, the first 240 bytes may arrive before the work drains,
        // but the following word cannot use the same buffer.
        let mut list = fills(2, 240, false);
        list.pop();
        let mut dp = start();
        submit(&mut dp, 0, &list);
        list.resize(30, 0);
        list.push(FULL);
        let now = GuestTime::from_ticks(4096);
        dp.advance(now);
        let mut saved = dp.snapshot(now);
        submit(&mut saved, now.ticks(), &list);
        submit(&mut dp, now.ticks(), &list);
        assert_eq!(saved.next_due(), dp.next_due());
        let edge = dp.next_due().unwrap();
        for (tick, cursor) in [(4096 + 128, 240), (100_000, 240), (edge, 248)] {
            let t = GuestTime::from_ticks(tick);
            for state in [&mut dp, &mut saved] {
                state.advance(t);
                assert_eq!(state.read(8, t), Some(cursor));
                assert_eq!(state.interrupt_pending(), tick == edge);
            }
        }
    }

    #[test]
    fn fill_rates_use_the_color_depth_and_only_the_scissored_rows() {
        // N64Research cases 8 and 15 minus case 0, VI off. The setup is
        // outside the measured list. Both lists end in a single SyncFull.
        let cost = |image, scissor, modes, draw: Option<u64>| {
            let mut dp = start();
            let mut list = vec![image, scissor, modes, 0xf700_0000_ffff_ffff, FULL];
            submit(&mut dp, 0, &list);
            dp.advance(GuestTime::from_ticks(1024));
            dp.clear_interrupt();
            list.extend(draw);
            list.push(FULL);
            submit(&mut dp, 1024, &list);
            dp.next_due().unwrap()
        };
        let full = 0xf64f_c3bc_0000_0000;
        let inset = 0xf64f_c39c_0000_0020;
        let clip = 0xed00_0020_0050_03a0;
        let base = cost(COLOR, SCISSOR, FILL, None);
        let noop = cost(COLOR, SCISSOR, FILL, Some(0));
        let rgba16 = cost(COLOR, SCISSOR, FILL, Some(full)) - base;
        let rgba32 = cost(0xff18_013f_001f_4580, SCISSOR, FILL, Some(full)) - base;
        bracket(rgba16, 33_228 - 114, 33_264 - 81);
        bracket(rgba32, 66_366 - 114, 66_375 - 81);
        // FMS1's 224-row inset is unchanged under a matching scissor.
        for modes in [FILL, 0xefb8_2c3f_0f0a_4000] {
            let short = cost(COLOR, SCISSOR, modes, Some(inset));
            assert!(base < short && short < base + rgba16);
            assert_eq!(cost(COLOR, clip, modes, Some(inset)), short);
            assert_eq!(cost(COLOR, clip, modes, Some(full)), short);
        }
        // Remove all rows.
        assert_eq!(cost(COLOR, clip, FILL, Some(0xf64f_c01c_0000_0000)), noop);
        // Other cycle types have their own rates (see `raster`).
        let one_cycle = cost(COLOR, SCISSOR, 0xef00_0000_0000_0000, Some(full));
        assert!(one_cycle > base + rgba16);
    }

    #[test]
    fn shifting_the_image_or_the_clipped_origin_moves_the_same_rows() {
        // 32 pixels starting at x=0 fit one block. Starting at x=4
        // straddles two. With a 324-pixel stride every line shifts by
        // the same eight bytes, cycling several times in 65 lines.
        let duration = |image, clip, rect| {
            let mut dp = start();
            submit(&mut dp, 0, &[image, clip, FILL, rect, FULL]);
            dp.next_due().unwrap()
        };
        let point = |x: u64, y: u64| (x << 14) | (y << 2);
        let rect = |x, y| 0xf600_0000_0000_0000 | (point(x + 31, y + 64) << 32) | point(x, y);
        let aligned = rect(0, 0);
        let moved = rect(4, 0);
        let first = duration(COLOR, SCISSOR, aligned);
        let across = duration(COLOR, SCISSOR, moved);
        assert!(across > first);
        assert_eq!(duration(COLOR + 8, SCISSOR, aligned), across);
        let pitched = COLOR + (4 << 32);
        let shifted = duration(pitched, SCISSOR, moved);
        assert!(first < shifted && shifted < across);
        assert_eq!(duration(pitched + 8, SCISSOR, aligned), shifted);
        let clip = 0xed00_0000_0000_0000 | (point(4, 0) << 32) | point(36, 65);
        assert_eq!(duration(pitched, clip, 0xf64f_c3bc_0000_0000), shifted);
        // One row later instead of four columns over.
        assert_eq!(duration(pitched, SCISSOR, rect(0, 1)), shifted);
    }

    #[test]
    fn equal_area_fills_distinguish_the_stride_and_number_of_lines() {
        // Accu64 FEG1. Eight active draws, VI stopped, adjacent scanout
        // origin. The two boots bracket the contrasts with the same sign.
        let elapsed = |stride: u64, rectangle| {
            let mut list = fills(8, 240, false);
            list[0] = (COLOR & !(0x3ff << 32)) | ((stride - 1) << 32);
            for [_, draw, _] in list[4..28].as_chunks_mut::<3>().0 {
                *draw = rectangle;
            }
            let mut dp = start();
            submit(&mut dp, 0, &list);
            dp.next_due().unwrap()
        };
        let square = 0xf60f_c0fc_0000_0000; // 64x64
        let strip = 0xf63f_c03c_0000_0000; // 256x16
        let spread = elapsed(320, square);
        bracket(spread - elapsed(64, square), 584, 662);
        bracket(spread - elapsed(320, strip), 548, 626);
    }

    #[test]
    fn fills_slow_down_only_while_the_vi_reads_a_picture() {
        // Accu64 FEP1: eight 320x240 fills launched at line 96 of a picture
        // from the same megabyte, VI control 13016. Visible scanout adds
        // 45,300 Count to the 265,590 with the pixel type off.
        let vi = crate::vi::Vi::showing(0x1_3016, 0x1c_ed80, 18, true);
        let added = |line: u64, count| {
            let time = |vi| {
                let mut dp = start();
                // Lines take 3,094 video clocks, 5,958 ticks.
                submit_beside(vi, &mut dp, 5_958 * line, &fills(count, 240, false));
                dp.next_due().unwrap()
            };
            time(Some(&vi)) - time(None)
        };
        let console = 2 * 45_300;
        assert!(added(96, 8).abs_diff(console) * 100 < console * 12);
        // One fill in the picture's last lines, and one after them.
        assert_eq!(added(250, 1), added(96, 1));
        assert_eq!(added(256, 1), 0);
        // A list written in the blanking runs into the next picture.
        assert!((added(96, 8) / 2..added(96, 8)).contains(&added(260, 8)));
    }

    #[test]
    fn pipe_sync_without_draws_costs_time() {
        // SFR1, then FPS1 with its setup PipeSync present, VI stopped.
        let time = |list: &[u64]| {
            let mut dp = start();
            submit(&mut dp, 0, list);
            dp.next_due().unwrap()
        };
        bracket(time(&[0, 0, FULL]), 54, 76);
        bracket(time(&[PIPE, 0, FULL]), 92, 114);
        let mut list = fills(8, 240, false);
        for [ink, draw, _] in list[4..28].as_chunks_mut::<3>().0 {
            *ink = 0;
            *draw = 0;
        }
        let with_pipe = time(&list);
        for [_, _, sync] in list[4..28].as_chunks_mut::<3>().0 {
            *sync = 0;
        }
        bracket(with_pipe - time(&list), 272, 328);
    }
}
