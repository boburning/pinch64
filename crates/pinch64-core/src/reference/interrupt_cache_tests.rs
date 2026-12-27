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

    assert!(!machine.cached_rcp_interrupt_requested());
    machine.cpu.time = first_line;
    machine.advance_devices(first_line);
    assert!(machine.cached_rcp_interrupt_requested());
    let next_line = machine.device_deadlines.next;

    // Acknowledge in this request, without reaching the next line or restarting.
    machine
        .write_uncached_word(
            VirtualAddress(0xffff_ffff_a440_0010),
            PhysicalAddress(0x0440_0010),
            0,
        )
        .unwrap();
    assert!(!machine.cached_rcp_interrupt_requested());
    let next_tick = first_line.checked_next().unwrap();
    machine.cpu.time = next_tick;
    machine.advance_devices(next_tick);
    assert_eq!(machine.device_deadlines.next, next_line);
    assert!(!machine.cached_rcp_interrupt_requested());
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

    assert!(!machine.cached_rcp_interrupt_requested());
    let (rsp, mut dpc) = machine.rsp_with_dpc().unwrap();
    rsp.cpu_clock_tick(&mut dpc).unwrap();
    assert!(machine.cached_rcp_interrupt_requested());
}

#[test]
fn rsp_texture_sync_bounds_cached_work_even_when_a_video_read_is_due_first() {
    use crate::{RdpOutput, dp::Dpc, rsp::DpcPort, sp_memory::SpLocalMemory};

    // As in boot/tests/vi_reads.rs, line 1 starts at NTSC clock 2048.
    // Groups 2 and 3 fall at dots 140 and 172 (ticks 5023 and 5269).
    // The 64-texel 16-bit LoadBlock takes 112 ticks in the qualified
    // transfer case, each of the three commands 4 more, the RSP running beside
    // them during the picture 2, and the FullSync's drain 116. Put FullSync before, on and after
    // group 2.
    for (start, sync, following) in [(4572, 4814, 5023), (4781, 5023, 5269), (4872, 5114, 5269)] {
        let mut machine = Machine::new(VirtualAddress(0));
        let mut vi = Vi::cartridge(false);
        for (reg, value) in [
            (1, 0x1000),
            (2, 320),
            (6, 525),
            (7, 3093),
            (8, 3093),
            (9, 0x006c_02ec),
            (10, 0x0002_0008),
            (12, 0x200),
            (13, 0x400),
            (0, 2),
        ] {
            vi.write(reg, value);
        }
        vi.advance(3944, true);
        assert_eq!(vi.next_service_tick(), 5023);
        assert_eq!(vi.next_line_tick(), 9901);
        machine.vi = Some(vi);
        machine.rsp = Some(Rsp::default());
        machine.dp = Some(Dpc::default());
        assert!(machine.set_rdp_output(RdpOutput::Host));
        machine.cpu.time = GuestTime::from_ticks(start);
        machine.device_deadlines = machine.next_device_deadlines();
        assert_eq!(machine.device_deadlines.next, 5023);
        assert_eq!(machine.device_deadlines.idle, 9901);

        for (dst, command) in machine.ram.as_chunks_mut::<8>().0.iter_mut().zip([
            0x3d10_0000_0000_1000_u64,
            0x3300_0000_0703_f400,
            0x2900_0000_0000_0000,
        ]) {
            dst.copy_from_slice(&command.to_be_bytes());
        }
        let (_, mut port) = machine.rsp_with_dpc().unwrap();
        assert!(port.write(4, 24, &SpLocalMemory::default(), [None; 2]));
        assert_eq!(machine.take_rdp_commands().unwrap().commands.len(), 3);
        machine.complete_rdp(&[]).unwrap(); // No draw or RDRAM writes.
        assert_eq!(machine.device_deadlines.next, sync.min(5023));
        assert_eq!(machine.device_deadlines.idle, sync);

        machine.cpu.time = GuestTime::from_ticks(sync - 1);
        machine.finish_idle_video();
        assert!(!machine.dp.as_ref().unwrap().interrupt_pending());
        assert_eq!(machine.device_deadlines.next, sync);
        machine.cpu.time = GuestTime::from_ticks(sync);
        machine.advance_devices(machine.cpu.time);
        assert!(machine.dp.as_ref().unwrap().interrupt_pending());
        assert_eq!(machine.device_deadlines.next, following);
        assert_eq!(machine.device_deadlines.idle, 9901);
        machine.reschedule_devices();
        assert_eq!(machine.device_deadlines.next, 0);
        assert_eq!(machine.device_deadlines.idle, 0);
    }
}
