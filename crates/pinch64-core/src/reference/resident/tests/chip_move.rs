// SPDX-License-Identifier: GPL-3.0-or-later

//! Uncached stores after the guest moves an RDRAM chip. Cached lines keep
//! their physical tags and still hit. Stores follow the new selection.

use super::*;

const STREAM_DATA: PhysicalAddress = PhysicalAddress(0x2ff0);
const STREAM_BASE: u64 = 0xffff_ffff_a000_2ff0;
const STREAM_VALUE: u64 = 0x89ab_cdef_0000_4567;

fn relocate_first_chip(machine: &mut Machine) {
    // Move the responder for the first 2 MiB from device ID 0 to ID 4.
    assert!(
        machine
            .ri
            .as_mut()
            .unwrap()
            .write_chip_word(PhysicalAddress(0x03f0_0004), 0x1000_0000)
    );
}

#[test]
fn posted_store_follows_the_live_chip_selection() {
    let mut guest = boot_payload_at(
        &[
            0,
            0,           // warm the instruction line and pay its wait
            0xad09_0000, // sw t1, 0(t0) to the new address
            0xad49_0004, // sw t1, 4(t2) to the old one
        ],
        VirtualAddress(LOOP_PC.0 - 32),
    );
    assert_eq!(guest.run(budget(2)).retired, 2);
    assert_eq!(guest.cpu_stall.unwrap().pending, 0);
    relocate_first_chip(&mut guest);
    guest.cpu.gpr[8] = STREAM_BASE + 0x40_0000;
    guest.cpu.gpr[9] = STREAM_VALUE;
    guest.cpu.gpr[10] = STREAM_BASE;
    assert!(guest.rdram_map().unanswered(STREAM_DATA, 4));
    let mut control = copy(&guest);
    let run = guest.run_resident(&budget(2), 0).unwrap();
    assert_eq!(run.retired, 1);
    assert_eq!(&guest.ram[0x2ff0..0x2ff4], &[0, 0, 0x45, 0x67]);
    assert_eq!(control.run_integer_ir(budget(1)).run.retired, 1);
    assert_eq!(guest.state_digest(), control.state_digest());
}

#[test]
fn a_loop_keeps_its_resident_load_and_stores_to_the_moved_chip() {
    let mut machine = boot_payload_at(
        &[
            0x3c08_8000, // lui t0, $8000
            0x3508_2000, // ori t0, t0, $2000
            0x3c0b_1234, // lui t3, $1234
            0xad0b_0000, // sw t3, 0(t0)
            0x2409_0008, // addiu t1, zero, 8
            0,
            0,
            0,
            0x8d0b_0000, // loop: lw t3, 0(t0)
            0x2529_ffff, // addiu t1, t1, -1
            0x254a_0004, // addiu t2, t2, 4
            0x1520_fffc, // bne t1, zero, loop
            0xad4b_fffc, // sw t3, -4(t2)
            0,
        ],
        LOOP_PC,
    );
    // One pass warms the loop through its backedge.
    machine.cpu.gpr[10] = STREAM_BASE;
    assert_eq!(machine.run(budget(5)).retired, 5);
    assert_eq!(machine.cpu.pc, LOOP_PC);
    assert_eq!(machine.observe_word(STREAM_DATA), Some(0x1234_0000));
    relocate_first_chip(&mut machine);
    assert!(machine.rdram_map().unanswered(PhysicalAddress(0x2000), 4));
    machine.cpu.gpr[10] = STREAM_BASE + 0x40_0000 + 0x100;
    let mut stepped = copy(&machine);
    let passes = budget(5 * 7);
    let report = machine.run(passes);
    assert_eq!(report.retired, 35);
    assert_eq!(stepped.run_integer_ir(passes).run, report);
    assert_eq!(machine.cpu.gpr[9], 0);
    assert_eq!(
        machine.ram[0x30f0..0x310c],
        [0x12, 0x34, 0, 0].repeat(7)[..]
    );
    assert_eq!(machine.observe_cpu(), stepped.observe_cpu());
    assert_eq!(machine.state_digest(), stepped.state_digest());
}

/// Seven passes of the batched `sh` loop, against stepping.
fn store_loop(prepare: impl Fn(&mut Machine)) -> Machine {
    let mut machine = boot_payload_at(
        &[
            0x3c08_8000, // lui t0, $8000
            0x3508_2000, // ori t0, t0, $2000
            0x3c0b_1234, // lui t3, $1234
            0xad0b_0000, // sw t3, 0(t0)
            0x2409_0008, // addiu t1, zero, 8
            0,
            0,
            0,
            0x8d0b_0000, // loop: lw t3, 0(t0)
            0x256c_4567, // addiu t4, t3, $4567
            0x2529_ffff, // addiu t1, t1, -1
            0x254a_0002, // addiu t2, t2, 2
            0x1520_fffb, // bne t1, zero, loop
            0xa54c_fffe, // sh t4, -2(t2)
            0,
        ],
        LOOP_PC,
    );
    machine.cpu.gpr[10] = STREAM_BASE;
    assert_eq!(machine.run(budget(6)).retired, 6);
    assert_eq!(machine.cpu.pc, LOOP_PC);
    machine.cpu.gpr[10] = STREAM_BASE + 0x100;
    prepare(&mut machine);
    let mut stepped = copy(&machine);
    let passes = budget(6 * 7);
    let report = machine.run(passes);
    assert_eq!(stepped.run_integer_ir(passes).run, report);
    assert_eq!(machine.observe_cpu(), stepped.observe_cpu());
    assert_eq!(machine.state_digest(), stepped.state_digest());
    machine
}

#[test]
fn batched_stores_update_the_hidden_bits() {
    let machine = store_loop(|_| {});
    assert_eq!(machine.ram[0x30f0..0x30fe], [0x45, 0x67].repeat(7)[..]);
}

#[test]
fn batched_stores_close_the_open_row() {
    // The first pass steps, so cross into the bank whose row is open.
    store_loop(|machine| {
        machine.cpu.gpr[10] = 0xffff_ffff_a01f_fffa;
        let ri = machine.ri.as_mut().unwrap();
        ri.read_fill(PhysicalAddress(0x20_0000), 0x20_0000);
    });
}

#[test]
fn batched_stores_follow_a_moved_chip() {
    let machine = store_loop(|machine| {
        relocate_first_chip(machine);
        machine.cpu.gpr[10] += 0x40_0000;
    });
    assert_eq!(machine.ram[0x30f0..0x30fe], [0x45, 0x67].repeat(7)[..]);
}

#[test]
fn batched_stores_to_the_old_address_go_unanswered() {
    let machine = store_loop(relocate_first_chip);
    assert_eq!(machine.ram[0x30f0..0x30fe], [0; 14]);
}

#[test]
fn batched_stores_stop_at_a_watched_address() {
    let machine = store_loop(|machine| machine.cop0.as_mut().unwrap().watch_lo = 0x30f8 | 1);
    assert_eq!(machine.ram[0x30f0..0x30f8], [0x45, 0x67].repeat(4)[..]);
    assert_eq!(machine.ram[0x30f8..0x3100], [0; 8]);
}
