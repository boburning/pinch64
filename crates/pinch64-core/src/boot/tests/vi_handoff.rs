// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::GuestTime;

#[test]
fn the_first_guest_reads_inherit_the_stopped_vi() {
    let image = include_bytes!("../../../tests/fixtures/libdragon-ipl3-compat.z64");
    for start in [Machine::start_ntsc_6102_ipl3, Machine::start_pal_7101_ipl3] {
        let mut machine = start(CartridgeImage::from_bytes(image.to_vec()).unwrap()).unwrap();
        let probe = [
            0x3c08_a440, // t0 = VI
            0x8d10_0000, // CTRL
            0x8d11_000c, // V_INTR
            0x8d12_0010, // V_CURRENT
            0x8d13_0014, // BURST
            0x8d14_0018, // V_SYNC
            0x8d15_001c, // H_SYNC
            0x8d16_0020, // H_SYNC_LEAP
            0x8d17_0024, // H_VIDEO
        ];
        write_dmem_probe(&mut machine, &probe);
        assert_eq!(run_probe(&mut machine, 9).retired, 9);
        // IPL1 sets V_INTR and clears H_VIDEO. The early NTSC console
        // samples in Accu64 also see BURST=1 and H_SYNC=0x7ff. PAL inferred.
        let expected = [0, 0x3ff, 0, 1, 0, 0x7ff, 0, 0];
        for (reg, value) in (16..).zip(expected) {
            assert_eq!(machine.cpu.register(reg), Some(value), "r{reg}");
        }
        assert!(!machine.vi.as_ref().unwrap().interrupt_pending());
    }
}

#[test]
fn enabling_video_before_programming_sync_uses_the_inherited_line_period() {
    // The VI has been off since reset, so enabling it starts a field at the
    // CTRL store (Accu64 #1233). The store retires at tick 90, video clock
    // floor(90 * 48681818 / 93750000) = 46. With V_SYNC still zero, each
    // active line wraps, and lines take the inherited H_SYNC 0x7ff + 1 =
    // 2048 clocks. Convert with ceil(clocks * 93750000 / 48681818).
    for (write, first_edge, second) in [(0, 4033, 7977)] {
        let mut machine = handoff_with_probe(&[
            0x3c08_a440, // t0 = VI
            write,       // nop or sw zero, H_SYNC
            0x3409_3202, // 16-bit output
            0xad09_0000, // sw t1, CTRL
            0x1000_ffff, // b .
            0,
        ]);
        let start = machine.snapshot();
        let at = GuestTime::from_ticks(second);
        let uninterrupted = machine.run(RunRequest {
            stop_at: None,
            instruction_budget: 512,
            event_at: Some(at),
        });
        assert_eq!(uninterrupted.exit, ExecutionExit::EventDue { at });
        let digest = machine.state_digest();

        machine.restore(&start);
        let first = machine.run_to_field(512).unwrap();
        assert_eq!(
            first.exit,
            ExecutionExit::EventDue {
                at: GuestTime::from_ticks(first_edge)
            }
        );
        assert_eq!(machine.video_registers().unwrap()[4], 1);
        assert_eq!(machine.cartridge_field_rate(), None);
        let saved = crate::Snapshot::from_bytes(&machine.snapshot_bytes(), &machine).unwrap();
        machine.restore(&saved);
        let next = machine.run_to_field(512).unwrap();
        assert_eq!(next.exit, ExecutionExit::EventDue { at });
        assert_eq!(machine.video_registers().unwrap()[4], 0);
        assert_eq!(first.retired + next.retired, uninterrupted.retired);
        assert_eq!(machine.state_digest(), digest);
    }
}
