// SPDX-License-Identifier: GPL-3.0-or-later

//! Resident runs while the host defers an RDP draw's output. Accesses to
//! memory the draw writes wait for the output. Others proceed, and cache
//! fills delay the draw as stepping's do.

use super::*;

fn deferred_draw(program: &[u32]) -> Machine {
    use crate::RdpOutput;
    const START: VirtualAddress = VirtualAddress(0xffff_ffff_8000_1000);
    const COLOR: usize = 0x10_0000;
    let commands = [
        0x3f10_000fu32,
        COLOR as u32, // 16-bit color, width 16
        0x3e00_0000,
        0x20_0000, // depth
        0x2d00_0000,
        4 << 2, // scissor
        0x3605_0028,
        0, // fill rectangle
    ];
    let mut rom = vec![0; 0x1004];
    rom[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    let mut machine = Machine::load_cartridge_test_program(
        CartridgeImage::from_bytes(rom).unwrap(),
        VirtualAddress(0xffff_ffff_b000_1000),
    )
    .unwrap();
    machine.cpu.pc = START;
    machine.cop0.as_mut().unwrap().config |= 1;
    machine.cpu.gpr[8] = 0xffff_ffff_a410_0000;
    machine.cpu.gpr[10] = 0x2000;
    machine.cpu.gpr[11] = 0x2000 + 4 * commands.len() as u64;
    machine.cpu.gpr[14] = 6;
    for (address, words) in [(0x1000, program), (0x2000, commands.as_slice())] {
        for (bytes, word) in machine.ram[address..]
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(words)
        {
            *bytes = word.to_be_bytes();
        }
    }
    assert!(machine.set_rdp_output(RdpOutput::Host));
    machine.set_rdp_deferral(true);
    machine
}

#[test]
fn deferred_draw_allows_resident_updates_but_stops_before_backing_access() {
    use crate::RdpWrite;

    const COLOR: usize = 0x10_0000;
    let program = [
        0x8d89_0000, // lw t1, 0(t4) before the draw
        0xad0a_0000, // sw t2, DPC_START(t0)
        0xad0b_0004, // sw t3, DPC_END(t0)
        0x8d89_0000, // loop: lw t1, 0(t4)
        0x2529_0001, // addiu t1, t1, 1
        0xad89_0000, // sw t1, 0(t4)
        0x25ce_ffff, // addiu t6, t6, -1
        0x15c0_fffb, // bnez t6, loop
        0,
        0x8daf_0000, // lw t7, 0(t5) via the uncached alias
        0x8d90_0000, // lw s0, 0(t4) via the dirty line
    ];
    for warm in [false, true] {
        let make = || {
            let mut words = program;
            if !warm {
                words[0] = 0;
            }
            let mut machine = deferred_draw(&words);
            machine.cpu.gpr[12] = 0xffff_ffff_8010_0000;
            machine.cpu.gpr[13] = 0xffff_ffff_a010_0000;
            machine
        };
        let mut machine = make();
        let mut reference = make();
        let expected = RunReport {
            exit: ExecutionExit::RdpOutputPending,
            retired: if warm { 39 } else { 3 },
        };
        assert_eq!(reference.run_integer_ir(budget(50)).run, expected);
        assert_eq!(machine.run(budget(50)), expected);
        assert_eq!(machine.state_digest(), reference.state_digest());
        assert_eq!(machine.ram[COLOR..COLOR + 4], [0; 4]);
        for m in [&mut machine, &mut reference] {
            m.complete_rdp(&[RdpWrite {
                address: COLOR as u32,
                bytes: &[0, 0, 0, 10],
            }])
            .unwrap();
        }
        let rest = budget(41 - expected.retired);
        assert_eq!(machine.run(rest), reference.run_integer_ir(rest).run);
        assert_eq!(machine.cpu.gpr[15], 10);
        assert_eq!(machine.cpu.gpr[16], if warm { 6 } else { 16 });
        assert_eq!(machine.state_digest(), reference.state_digest());
    }
}

/// An RSP move that starts a transfer over sent output waits like a CPU store,
/// also for that output alone.
#[test]
fn an_rsp_access_to_sent_output_waits_for_it_alone() {
    const LATER: usize = 0x20_8000;
    let mtc0 = |rt: u32, rd: u32| 0x4080_0000 | rt << 16 | rd << 11;
    let color = 0x3c01_0010; // lui r1, 0x10
    let dma = [color, 0x3402_0007, mtc0(0, 0), mtc0(1, 1), mtc0(2, 2)];
    let fetch = [color, 0x3422_0008, mtc0(1, 8), mtc0(2, 9), 0];
    let cases = [
        // The DMA copies the drawn word to DMEM.
        ("DMA", dma, 0xffff_ffff_a400_0000, 0x2700_0000),
        // DPC_CURRENT passes the fetched command.
        ("command fetch", fetch, 0xffff_ffff_a410_0008, 0x10_0008),
    ];
    for (name, microcode, observed, expected) in cases {
        let mut program = vec![
            0xad0a_0000, // sw t2, DPC_START(t0)
            0xad0b_0004, // sw t3, DPC_END(t0)
            0xad0b_0000, // sw t3, DPC_START(t0)
            0xad0c_0004, // sw t4, DPC_END(t0)
            0xadae_0000, // sw t6, SP_STATUS(t5) releases the RSP
        ];
        program.extend([0; 300]);
        program.push(0x8def_0000); // lw t7, 0(t7)
        let mut machine = deferred_draw(&program);
        machine.cpu.gpr[12] = machine.cpu.gpr[11] + 16;
        machine.cpu.gpr[13] = 0xffff_ffff_a404_0010;
        machine.cpu.gpr[14] = 1;
        machine.cpu.gpr[15] = observed;
        let later = [0x3f10_000f, LATER as u32, 0x3605_0028, 0];
        for (i, word) in later.into_iter().enumerate() {
            machine.ram[0x2020 + 4 * i..][..4].copy_from_slice(&word.to_be_bytes());
        }
        let mut rsp = crate::rsp::Rsp::default();
        rsp.enable_cpu_clock();
        for (i, word) in microcode.into_iter().chain([0x0d]).enumerate() {
            assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000 + 4 * i as u32), word));
        }
        machine.rsp = Some(rsp);

        assert_eq!(machine.run(budget(2)).retired, 2);
        machine.send_rdp_output().unwrap();
        let rest = program.len() as u64 - 2;
        let report = machine.run(budget(rest));
        assert_eq!(report.exit, ExecutionExit::RdpOutputPending, "{name}");
        assert!(machine.rdp_output_sent(), "{name}");
        // A renderer that wrote a SyncPipe command.
        let drawn = crate::RdpWrite {
            address: 0x10_0000,
            bytes: &[0x27, 0, 0, 0],
        };
        machine.complete_rdp(&[drawn]).unwrap();
        assert!(machine.rdp_output_deferred(), "{name}");
        let report = machine.run(budget(rest - report.retired));
        assert_eq!(report.exit, ExecutionExit::BudgetExhausted, "{name}");
        assert!(machine.rdp_output_deferred(), "{name}");
        assert_eq!(machine.cpu.gpr[15], expected, "{name}");
    }
}

#[test]
fn a_repeat_that_wraps_into_deferred_output_waits_for_it() {
    // The accessed line is outside the draw. Its 64-byte repeat wraps to
    // the start of the 2 KiB row, where the draw writes.
    const COLOR: usize = 0x10_0000;
    for access in [
        0xadaf_0000u32, // sw t7, 0(t5), uncached
        0xb1af_0000,    // sdl t7, 0(t5)
        0xbd99_0000,    // cache Hit_Writeback_D, 0(t4)
        0xbd81_0000,    // cache Index_Writeback_Invalidate_D, 0(t4)
        0x8d90_2000,    // lw s0, $2000(t4) evicts the line
    ] {
        let make = || {
            let mut machine = deferred_draw(&[
                0xad8f_0000, // sw t7, 0(t4) dirties the line
                0xad8f_0008, // sw t7, 8(t4)
                0xad0a_0000, // sw t2, DPC_START(t0)
                0xad0b_0004, // sw t3, DPC_END(t0)
                0xae32_0000, // sw s2, MI_MODE arms Repeat
                access,
            ]);
            machine.cpu.gpr[12] = 0xffff_ffff_8010_07f0;
            machine.cpu.gpr[13] = 0xffff_ffff_a010_07f0;
            machine.cpu.gpr[15] = 0x89ab_cdef_89ab_cdef;
            machine.cpu.gpr[17] = 0xffff_ffff_a430_0000;
            machine.cpu.gpr[18] = 0x13f; // set Repeat with count 63
            machine
        };
        let mut guest = make();
        let mut control = make();
        let stop = RunReport {
            exit: ExecutionExit::RdpOutputPending,
            retired: 5,
        };
        assert_eq!(guest.run(budget(6)), stop);
        assert_eq!(control.run_integer_ir(budget(6)).run, stop);
        assert_eq!(guest.state_digest(), control.state_digest());
        assert_eq!(guest.ram[COLOR..COLOR + 4], [0; 4], "{access:08x}");
        for m in [&mut guest, &mut control] {
            m.complete_rdp(&[crate::RdpWrite {
                address: COLOR as u32,
                bytes: &[1; 4],
            }])
            .unwrap();
        }
        assert_eq!(guest.run(budget(1)).retired, 1);
        assert_eq!(control.run_integer_ir(budget(1)).run.retired, 1);
        assert_eq!(guest.state_digest(), control.state_digest());
        // The repeat lands after the draw, not under it.
        assert_eq!(guest.ram[COLOR..COLOR + 4], [0x89, 0xab, 0xcd, 0xef]);
    }
}

#[test]
fn count_refill_waits_for_a_draw_into_the_jump_target() {
    let make = || {
        let mut m = deferred_draw(&[
            0xad0a_0000, // sw t2, DPC_START(t0)
            0xad0b_0004, // sw t3, DPC_END(t0)
            0x0804_0000, // j 0x8010_0000 (color page)
            0x4009_4800, // mfc0 t1, Count
        ]);
        m.cpu_stall = Some(Default::default());
        m.cpu.gpr[9] = 0xaaaa;
        m
    };
    let mut guest = make();
    let mut control = make();
    let stop = RunReport {
        exit: ExecutionExit::RdpOutputPending,
        retired: 3,
    };
    assert_eq!(guest.run(budget(5)), stop);
    assert_eq!(control.run_integer_ir(budget(5)).run, stop);
    assert_eq!(guest.state_digest(), control.state_digest());
    let target = VirtualAddress(0xffff_ffff_8010_0000);
    assert_eq!(guest.cpu.delay_slot.unwrap().resume_pc, target);
    assert_eq!(guest.cached_kernel_instruction(target), None);
    assert_eq!(guest.cpu.gpr[9], 0xaaaa);
    assert_eq!(guest.cpu_stall.unwrap().pending, 0);
    let start = guest.cpu.time.ticks();
    for m in [&mut guest, &mut control] {
        m.complete_rdp(&[crate::RdpWrite {
            address: 0x10_0000,
            bytes: &0x240c_1234u32.to_be_bytes(), // addiu t4, zero, 0x1234
        }])
        .unwrap();
    }
    let resumed = guest.run(budget(2));
    assert_eq!(resumed, control.run_integer_ir(budget(2)).run);
    assert_eq!(resumed.retired, 2);
    assert_eq!(guest.cpu.gpr[9], (start + 44) / 2);
    assert_eq!(guest.cpu.gpr[12], 0x1234);
    assert_eq!(guest.cpu.time.ticks(), start + 46);
    assert_eq!(guest.state_digest(), control.state_digest());
}

#[test]
fn posted_store_waits_for_deferred_color_output() {
    use crate::RdpWrite;

    let make = || {
        let mut m = deferred_draw(&[
            0xad0a_0000, // sw t2, DPC_START(t0)
            0xad0b_0004, // sw t3, DPC_END(t0)
            0,
            0xa5ac_0002, // sh t4, 2(t5) in the color page
        ]);
        m.cpu_stall = Some(Default::default());
        m.cpu.gpr[12] = 0x1234;
        m.cpu.gpr[13] = 0xffff_ffff_a010_0000;
        m
    };
    let color = PhysicalAddress(0x10_0000);
    let mut guest = make();
    let mut control = make();
    assert_eq!(guest.run(budget(2)), control.run_integer_ir(budget(2)).run);
    assert!(guest.rdp_output_deferred());
    // Keep the NOP and SH together. Starting a fresh request on SH
    // would force an ordinary tick to establish device deadlines.
    let stop = RunReport {
        exit: ExecutionExit::RdpOutputPending,
        retired: 1,
    };
    assert_eq!(guest.run(budget(2)), stop);
    assert_eq!(control.run_integer_ir(budget(2)).run, stop);
    assert_eq!(guest.observe_word(color), Some(0));
    assert!(guest.store_buffer.idle(guest.cpu.time.ticks()));
    assert_eq!(guest.state_digest(), control.state_digest());
    for machine in [&mut guest, &mut control] {
        machine
            .complete_rdp(&[RdpWrite {
                address: color.0,
                bytes: &[0x56, 0x78, 0x9a, 0xbc],
            }])
            .unwrap();
    }
    assert_eq!(guest.run(budget(1)), control.run_integer_ir(budget(1)).run);
    assert_eq!(guest.observe_word(color), Some(0x5678_1234));
    assert_eq!(
        guest.store_buffer.remaining(guest.cpu.time.ticks()),
        [0, 0, 0, 31]
    );
    assert_eq!(guest.state_digest(), control.state_digest());
}

/// While RDP output is deferred, a D-cache fill proceeds when its line and
/// victim lie outside the deferred commands' footprint, as stepping's does,
/// and stops for the output only on a line the draw writes.
#[test]
fn fills_outside_deferred_rdp_output_proceed() {
    const LOOP: VirtualAddress = VirtualAddress(0xffff_ffff_8000_100c);
    const DATA: u64 = 0xffff_ffff_8004_0000;
    const COLOR: u64 = 0xffff_ffff_8010_0000;
    const PASSES: u64 = 2_000;
    // A copy would not keep the host's deferral, so build each machine.
    // Deferral needs timed execution. Each pass loads from the next
    // line, so every load misses.
    let make = || {
        let mut machine = deferred_draw(&[
            0xad0a_0000, // sw t2, DPC_START(t0)
            0xad0b_0004, // sw t3, DPC_END(t0)
            0,
            0x8daf_0000, // loop: lw t7, 0(t5)
            0,
            0x01f0_8021, // addu s0, t7, s0
            0x25ce_ffff, // addiu t6, t6, -1
            0x15c0_fffb, // bnez t6, loop
            0x25ad_0010, // addiu t5, t5, 16, in the next instruction line
            0,
        ]);
        machine.dp.as_mut().unwrap().outlast(1 << 40);
        machine.cpu_stall = Some(Default::default());
        machine.cpu.gpr[13] = DATA;
        machine.cpu.gpr[14] = PASSES;
        for (i, byte) in machine.ram[0x4_0000..0x5_0000].iter_mut().enumerate() {
            *byte = i as u8;
        }
        machine
    };
    let (mut machine, mut stepped) = (make(), make());
    let resident_fills = || DATA_FILLS.with(std::cell::Cell::get);
    let owed = |machine: &Machine| machine.dp.as_ref().unwrap().owed();
    let run = |machine: &mut Machine, stepped: &mut Machine, request| {
        let before = resident_fills();
        let report = machine.run(request);
        let fills = resident_fills() - before;
        assert_eq!(stepped.run_integer_ir(request).run, report);
        assert_eq!(stepped.observe_cpu(), machine.observe_cpu());
        assert_eq!(stepped.state_digest(), machine.state_digest());
        assert_eq!(owed(stepped), owed(machine));
        (report.exit, fills)
    };
    let (exit, fills) = run(&mut machine, &mut stepped, budget(3 + 6 * PASSES));
    assert_eq!(exit, ExecutionExit::BudgetExhausted);
    assert_eq!(machine.cpu.pc, VirtualAddress(LOOP.0 + 24));
    assert!(machine.rdp_output_deferred());
    assert!(fills > PASSES / 2, "{fills}");
    // Each load's fill and at least the loop's first line delay the draw.
    let lines = owed(&machine) - PASSES as u32 * crate::dp::contention::DATA_FILL;
    assert!(
        (crate::dp::contention::INSTRUCTION_FILL..=100).contains(&lines),
        "{lines}"
    );

    // The same loop run up to the draw's color page stops for the output
    // at its first load there.
    for machine in [&mut machine, &mut stepped] {
        machine.cpu.pc = LOOP;
        machine.cpu.gpr[13] = COLOR - 0x100;
        machine.cpu.gpr[14] = 100;
    }
    let (exit, fills) = run(&mut machine, &mut stepped, budget(600));
    assert_eq!(exit, ExecutionExit::RdpOutputPending);
    assert_eq!(machine.cpu.gpr[13], COLOR);
    assert!(fills > 0);
}

/// Work that ends between two cache fills owes the first alone, resident or
/// stepped and wherever the host cuts the run.
#[test]
fn fills_near_the_end_of_the_work_count_as_stepping_does() {
    let mut program = Vec::new();
    for line in 0..3 {
        // ALU words, then a load that misses, across instruction lines.
        program.extend([0x25ce_ffff; 6]); // addiu t6, t6, -1
        program.push(0x8daf_0000 | (16 * line)); // lw t7, 16 * line(t5)
        program.extend([0x25ce_ffff; 5]);
    }
    let words = program.len() as u64;
    let mut cold = deferred_draw(&program);
    cold.cpu_stall = Some(Default::default());
    cold.cpu.gpr[13] = 0xffff_ffff_8004_0000;
    let start = cold.cpu.time.ticks();
    let cold = cold.snapshot();
    let ending = |end: u64| {
        let mut machine = Machine::new(VirtualAddress(0));
        machine.restore(&cold);
        machine.dp.as_mut().unwrap().outlast(end);
        machine
    };
    let result = |m: &Machine| (m.dp.as_ref().unwrap().owed(), m.cpu.time.ticks());
    let mut stepped = ending(start);
    stepped.run_integer_ir(budget(words));
    let mut seen = std::collections::BTreeSet::new();
    for end in (start + 1..stepped.cpu.time.ticks() + 40).step_by(3) {
        let (mut stepped, mut whole) = (ending(end), ending(end));
        stepped.run_integer_ir(budget(words));
        whole.run(budget(words));
        assert_eq!(result(&whole), result(&stepped), "work ends at {end}");
        seen.insert(stepped.dp.as_ref().unwrap().owed());
        let (mut stepped, mut cut) = (ending(end), ending(end));
        for _ in 0..words / 4 {
            stepped.run_integer_ir(budget(4));
            cut.run(budget(4));
            assert_eq!(result(&cut), result(&stepped), "work ends at {end}");
        }
    }
    // Five instruction lines, the first always beside the work, and three
    // data lines end up in the debt one after another.
    assert_eq!(seen.len(), 5 + 3, "{seen:?}");
    // Beside the work each fill also takes 5 ticks longer. A load's own time
    // depends on its RCP clock phase, by a tick at most.
    let ticks = |end| {
        let mut machine = ending(end);
        machine.run(budget(words));
        machine.cpu.time.ticks()
    };
    let longer = ticks(1 << 40) - ticks(start);
    assert!((37..=43).contains(&longer), "{longer}");

    // The same where a plain triangle, which loses less, begins and ends.
    let last = stepped.cpu.time.ticks() + 40;
    let middle = (start + last) / 2;
    let mut seen = std::collections::BTreeSet::new();
    for edge in (start + 1..last).step_by(3) {
        for run in [start..edge, edge..last, edge..middle.max(edge + 1)] {
            let make = || {
                let mut machine = ending(1 << 40);
                machine.dp.as_mut().unwrap().draw_plain(run.clone());
                machine
            };
            let (mut stepped, mut whole) = (make(), make());
            stepped.run_integer_ir(budget(words));
            whole.run(budget(words));
            assert_eq!(result(&whole), result(&stepped), "plain in {run:?}");
            seen.insert(stepped.dp.as_ref().unwrap().owed());
        }
    }
    // From every fill beside the triangle to none.
    assert!(seen.len() > 5 + 3, "{seen:?}");
}

/// A store that waits for the output returns its line, so its fill delays
/// the draw only once the store runs.
#[test]
fn a_refused_store_takes_its_instruction_fill_back_from_the_rdp() {
    use crate::RdpWrite;

    let mut program = [0u32; 9];
    program[0] = 0xad0a_0000; // sw t2, DPC_START(t0)
    program[1] = 0xad0b_0004; // sw t3, DPC_END(t0)
    program[8] = 0xadac_0000; // sw t4, 0(t5), first in its line
    let make = || {
        let mut machine = deferred_draw(&program);
        machine.dp.as_mut().unwrap().outlast(1 << 40);
        machine.cpu_stall = Some(Default::default());
        machine.cpu.gpr[13] = 0xffff_ffff_a010_0000;
        machine
    };
    let owed = |machine: &Machine| machine.dp.as_ref().unwrap().owed();
    type Run<'a> = Box<dyn FnMut(&mut Machine, u64) -> RunReport + 'a>;
    let mut runs: [Run<'_>; 2] = [
        Box::new(|machine, words| machine.run(budget(words))),
        Box::new(|machine, words| machine.run_integer_ir(budget(words)).run),
    ];
    for run in &mut runs {
        let mut machine = make();
        assert_eq!(run(&mut machine, 8).exit, ExecutionExit::BudgetExhausted);
        let before = owed(&machine);
        for _ in 0..2 {
            assert_eq!(run(&mut machine, 1).exit, ExecutionExit::RdpOutputPending);
            assert_eq!(owed(&machine), before);
        }
        machine
            .complete_rdp(&[RdpWrite {
                address: 0x10_0000,
                bytes: &[0xaa; 4],
            }])
            .unwrap();
        assert_eq!(run(&mut machine, 1).exit, ExecutionExit::BudgetExhausted);
        let fill = crate::dp::contention::INSTRUCTION_FILL;
        assert_eq!(owed(&machine), before + fill);
    }
}

/// A fill whose dirty victim is a line the deferred draw writes stops for
/// the output.
#[test]
fn a_fill_stops_for_deferred_output_on_a_dirty_victim() {
    // Index 0, like the color line at 0x10_0000.
    const VICTIM_INDEX: u64 = 0xffff_ffff_8004_2000;
    let make = || {
        let mut machine = deferred_draw(&[
            0x8d89_0000, // lw t1, 0(t4)
            0xad8c_0000, // sw t4, 0(t4): dirty the color line
            0xad0a_0000, // sw t2, DPC_START(t0)
            0xad0b_0004, // sw t3, DPC_END(t0)
            0,
            0x8daf_0000, // loop: lw t7, 0(t5)
            0x01f0_8021, // addu s0, t7, s0
            0x25ce_ffff, // addiu t6, t6, -1
            0x15c0_fffc, // bnez t6, loop
            0x25ad_0010, // addiu t5, t5, 16
            0,
        ]);
        machine.cpu_stall = Some(Default::default());
        machine.cpu.gpr[12] = 0xffff_ffff_8010_0000;
        // Walk up to a line that evicts the color line.
        machine.cpu.gpr[13] = VICTIM_INDEX - 0x100;
        machine.cpu.gpr[14] = 100;
        machine
    };
    let (mut machine, mut stepped) = (make(), make());
    let before = DATA_FILLS.with(std::cell::Cell::get);
    let request = budget(5 + 5 * 100);
    let report = machine.run(request);
    assert_eq!(report.exit, ExecutionExit::RdpOutputPending);
    assert_eq!(machine.cpu.gpr[13], VICTIM_INDEX);
    // Lines below it filled in the resident path while output was deferred.
    let fills = DATA_FILLS.with(std::cell::Cell::get) - before;
    assert!(fills >= 10, "{fills}");
    assert_eq!(stepped.run_integer_ir(request).run, report);
    assert_eq!(stepped.observe_cpu(), machine.observe_cpu());
    assert_eq!(stepped.state_digest(), machine.state_digest());
    assert_eq!(machine.ram[0x10_0000..0x10_0004], [0; 4]);
}
