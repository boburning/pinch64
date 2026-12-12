// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::{GuestTime, rsp::Rsp, vi::Vi};

const MI_MASK: PhysicalAddress = PhysicalAddress(0x0430_000c);

#[test]
fn vi_acknowledgement_changes_the_line_without_moving_the_next_deadline() {
    let mut machine = Machine::new(VirtualAddress(0));
    let mut vi = Vi::cartridge(false);
    vi.write(0, 2); // Enable the VI.
    vi.write(3, 2); // Interrupt on line 1.
    vi.write(6, 0x20d); // Progressive NTSC field.
    let first_line = GuestTime::from_ticks(vi.next_line_tick());
    machine.vi = Some(vi);
    let mut mi = MipsInterface::default();
    assert!(mi.write_word(MI_MASK, 0x0080)); // Enable VI interrupts.
    machine.mi = Some(mi);

    assert!(!machine.reference_rcp_interrupt_requested());
    machine.cpu.time = first_line;
    machine.advance_devices(first_line);
    assert!(machine.reference_rcp_interrupt_requested());
    let next_line = machine.device_deadline;

    // Acknowledge in this request, without reaching the next line or restarting.
    machine
        .write_uncached_word(
            VirtualAddress(0xffff_ffff_a440_0010),
            PhysicalAddress(0x0440_0010),
            0,
        )
        .unwrap();
    assert!(!machine.reference_rcp_interrupt_requested());
    let next_tick = first_line.checked_next().unwrap();
    machine.cpu.time = next_tick;
    machine.advance_devices(next_tick);
    assert_eq!(machine.device_deadline, next_line);
    assert!(!machine.reference_rcp_interrupt_requested());
}

#[test]
fn rsp_break_asserts_the_interrupt_between_scheduled_device_events() {
    let mut machine = Machine::new(VirtualAddress(0));
    let mut mi = MipsInterface::default();
    assert!(mi.write_word(MI_MASK, 0x0002)); // Enable SP interrupts.
    machine.mi = Some(mi);
    let mut rsp = Rsp::default();
    rsp.enable_cpu_clock();
    assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000), 0x0000_000d)); // BREAK.
    assert!(rsp.write_reg(Rsp::SP_STATUS, 0x0101)); // Start with interrupt on BREAK.
    machine.rsp = Some(rsp);

    assert!(!machine.reference_rcp_interrupt_requested());
    let (rsp, mut dpc) = machine.rsp_with_dpc().unwrap();
    rsp.cpu_clock_tick(&mut dpc).unwrap();
    assert!(machine.reference_rcp_interrupt_requested());
}
